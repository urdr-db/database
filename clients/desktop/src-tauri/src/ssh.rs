//! Connections to Urdr servers through SSH (decisions ST-D32 to ST-D34).
//!
//! The app runs the system's own `ssh` program with `-W host:port`, which
//! logs in to the SSH host and joins the program's standard input and
//! output to `host:port` as the SSH host sees it. The WebSocket's TLS then
//! runs over that pipe, so Urdr needs no port open to the internet, and no
//! port is opened on this computer either: one `ssh` per connection, ended
//! with it.
//!
//! `ssh` reads the user's own `~/.ssh/config`, keys, `ssh-agent` and
//! `known_hosts`, as it does in a terminal. The app adds no secret of its
//! own: keys must be usable without a typed passphrase (in the agent, or
//! unencrypted), and password logins are switched off (decision ST-D33).
//!
//! `ssh` has no terminal here, so it asks its questions through an
//! "askpass" program (`SSH_ASKPASS`). That program is this app itself,
//! started by `ssh` with `URDR_STUDIO_ASKPASS` set ([`askpass_main`]): it
//! passes the question to the running app over a loopback connection,
//! with a random token that only that one `ssh` knows, and prints the
//! answer. The app answers a question about an unknown host key with the
//! user's choice in a system dialog, and refuses every request for a
//! passphrase or password.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Notify, OnceCell, mpsc, oneshot};

/// The environment variable that starts the app as `ssh`'s askpass
/// program: the app's loopback address and the connection's token.
pub const ASKPASS_ENV: &str = "URDR_STUDIO_ASKPASS";

/// Longest question or answer passed through the askpass connection.
const MAX_PROMPT: u64 = 16 << 10;

/// How much of `ssh`'s error output is kept to explain a failure.
const MAX_STDERR: usize = 8 << 10;

/// Checks the SSH host as the user typed it: `user@host`, `host`, a
/// `Host` name from `~/.ssh/config`, or `ssh://user@host:port`.
///
/// # Errors
/// It is empty, starts with `-` (which `ssh` would read as an option), or
/// holds spaces or control characters.
pub fn check_target(target: &str) -> Result<(), String> {
    if target.is_empty() {
        return Err("name the SSH host, such as you@server".into());
    }
    if target.starts_with('-') {
        return Err(format!("{target} is not an SSH host: it starts with -"));
    }
    if target.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "{target:?} is not an SSH host: it holds spaces or control characters"
        ));
    }
    Ok(())
}

/// What `-W` asks the SSH host to reach: `host:port`, with an IPv6 host in
/// brackets.
pub fn forward_of(host: &str, port: u16) -> Result<String, String> {
    let ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'));
    if !ok || host.starts_with('-') {
        return Err(format!("{host} is not a host name"));
    }
    Ok(if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    })
}

/// The arguments the app gives `ssh` to reach `forward` through `target`.
///
/// Besides `-W`, they only take things away: no terminal, X11, agent
/// forwarding or other forwards from the user's config, no password or
/// keyboard-interactive login (decision ST-D33), and never becoming a
/// connection-sharing master (a master would outlive the connection). An
/// existing master the user opened is reused. Host-key checking is left as
/// the user's config has it, `ask` by default.
pub fn arguments(target: &str, forward: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-T", "-x", "-a", "-W", forward]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for option in [
        "ClearAllForwardings=yes",
        "ControlMaster=no",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "ConnectTimeout=20",
        "ServerAliveInterval=30",
    ] {
        args.push("-o".into());
        args.push(option.into());
    }
    args.push("--".into());
    args.push(target.into());
    args
}

/// A question `ssh` asks through the askpass program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// The host's key is not in `known_hosts`; the text shows its
    /// fingerprint and asks whether to go on.
    UnknownHost(String),
    /// Something to confirm, such as using a key the agent holds.
    Confirm(String),
    /// Only something to show, such as "touch your security key"; `ssh`
    /// does not wait for an answer.
    Notice(String),
    /// A passphrase, password or code, which the app never answers.
    Secret(String),
}

impl Question {
    /// Sorts a question by its text and `SSH_ASKPASS_PROMPT` (`confirm`,
    /// `none` or empty).
    pub fn of(kind: &str, text: &str) -> Self {
        let text = text.to_string();
        match kind {
            "none" => Question::Notice(text),
            "confirm" => Question::Confirm(text),
            _ if text.contains("continue connecting") => Question::UnknownHost(text),
            _ => Question::Secret(text),
        }
    }
}

/// A question with where to send the answer: `Some(text)` to answer,
/// `None` to refuse.
pub struct Asked {
    pub target: String,
    pub question: Question,
    pub answer: oneshot::Sender<Option<String>>,
}

/// What the app learned about one `ssh` while it ran.
#[derive(Default)]
struct Run {
    target: String,
    /// What `-W` asked the SSH host to reach.
    forward: String,
    /// `ssh` asked for a passphrase or password, which was refused.
    secret_asked: AtomicBool,
    /// The user refused an unknown host key.
    host_refused: AtomicBool,
    stderr: Mutex<String>,
    stderr_done: Notify,
    stderr_closed: AtomicBool,
}

/// The app's side of SSH connections: the loopback listener `ssh`'s askpass
/// program reaches, and the token of each `ssh` running.
pub struct Tunnels {
    program: String,
    /// The program `ssh` runs to ask its questions: this app.
    askpass: Option<std::path::PathBuf>,
    listener: OnceCell<SocketAddr>,
    runs: Arc<Mutex<HashMap<String, Arc<Run>>>>,
    questions: mpsc::UnboundedSender<Asked>,
}

impl Tunnels {
    /// Runs `program` (normally `ssh`) and sends its questions to
    /// `questions`. `askpass` is the program `ssh` starts to ask them,
    /// normally the app itself; with none, `ssh` cannot ask anything.
    pub fn new(
        program: impl Into<String>,
        askpass: Option<std::path::PathBuf>,
        questions: mpsc::UnboundedSender<Asked>,
    ) -> Self {
        Tunnels {
            program: program.into(),
            askpass,
            listener: OnceCell::new(),
            runs: Arc::default(),
            questions,
        }
    }

    /// Starts the askpass listener the first time it is needed.
    async fn listener(&self) -> Result<SocketAddr, String> {
        self.listener
            .get_or_try_init(|| async {
                let listener = TcpListener::bind("127.0.0.1:0")
                    .await
                    .map_err(|e| format!("cannot listen for ssh's questions: {e}"))?;
                let addr = listener.local_addr().map_err(|e| e.to_string())?;
                let runs = Arc::clone(&self.runs);
                let questions = self.questions.clone();
                tauri::async_runtime::spawn(async move {
                    while let Ok((tcp, _)) = listener.accept().await {
                        let runs = Arc::clone(&runs);
                        let questions = questions.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = answer(tcp, &runs, &questions).await;
                        });
                    }
                });
                Ok(addr)
            })
            .await
            .copied()
    }

    /// Starts `ssh` to reach `host:port` through `target` and returns its
    /// pipe.
    ///
    /// # Errors
    /// The host or target is not acceptable, or `ssh` cannot be started.
    pub async fn open(&self, target: &str, host: &str, port: u16) -> Result<SshStream, String> {
        check_target(target)?;
        let forward = forward_of(host, port)?;
        let token = token()?;
        let mut command = Command::new(&self.program);
        command
            .args(arguments(target, &forward))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(askpass) = &self.askpass {
            let addr = self.listener().await?;
            command
                .env("SSH_ASKPASS", askpass)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(ASKPASS_ENV, format!("{addr} {token}"));
        } else {
            command.env_remove("SSH_ASKPASS");
        }
        // Not ssh's own terminal prompts, even when the app was started
        // from a terminal.
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        let run = Arc::new(Run {
            target: target.to_string(),
            forward: forward.clone(),
            ..Run::default()
        });
        let mut child = command.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "the ssh program was not found; install OpenSSH (on Windows, the \
                 \"OpenSSH Client\" optional feature) and try again"
                    .to_string()
            } else {
                format!("cannot start ssh: {e}")
            }
        })?;
        self.lock().insert(token.clone(), Arc::clone(&run));
        let (Some(stdin), Some(stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            self.lock().remove(&token);
            return Err("cannot talk to ssh".into());
        };
        let errors = Arc::clone(&run);
        tauri::async_runtime::spawn(async move {
            let mut buf = [0u8; 1024];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut text = errors.stderr.lock().unwrap_or_else(|p| p.into_inner());
                if text.len() < MAX_STDERR {
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            }
            errors.stderr_closed.store(true, Ordering::Release);
            errors.stderr_done.notify_waiters();
        });
        Ok(SshStream {
            child,
            stdin,
            stdout,
            run,
            token,
            runs: Arc::clone(&self.runs),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Run>>> {
        self.runs.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Answers one askpass connection: the token's `ssh`, its question, the
/// app's answer.
async fn answer(
    mut tcp: TcpStream,
    runs: &Mutex<HashMap<String, Arc<Run>>>,
    questions: &mpsc::UnboundedSender<Asked>,
) -> std::io::Result<()> {
    let mut text = String::new();
    (&mut tcp)
        .take(MAX_PROMPT)
        .read_to_string(&mut text)
        .await?;
    let mut lines = text.splitn(3, '\n');
    let (Some(token), Some(kind), Some(prompt)) = (lines.next(), lines.next(), lines.next()) else {
        return Ok(());
    };
    // An unknown token gets no answer: only an ssh the app started asks.
    let Some(run) = runs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(token)
        .cloned()
    else {
        return Ok(());
    };
    let question = Question::of(kind, prompt.trim_end());
    let reply = match &question {
        Question::Notice(_) => Some(String::new()),
        Question::Secret(_) => {
            run.secret_asked.store(true, Ordering::Release);
            None
        }
        Question::UnknownHost(_) | Question::Confirm(_) => {
            let unknown = matches!(question, Question::UnknownHost(_));
            let (tx, rx) = oneshot::channel();
            let asked = Asked {
                target: run.target.clone(),
                question,
                answer: tx,
            };
            if questions.send(asked).is_err() {
                None
            } else {
                let reply = rx.await.ok().flatten();
                if unknown && reply.is_none() {
                    run.host_refused.store(true, Ordering::Release);
                }
                reply
            }
        }
    };
    match reply {
        Some(r) => {
            tcp.write_all(b"y").await?;
            tcp.write_all(r.as_bytes()).await?;
        }
        None => tcp.write_all(b"n").await?,
    }
    tcp.shutdown().await
}

/// A random token of 32 bytes from the system's secure random source, in
/// hex.
fn token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut bytes)
        .map_err(|_| "no secure random numbers".to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// One `ssh -W`: its standard output and input as one stream. Dropping it
/// ends the `ssh`.
pub struct SshStream {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    run: Arc<Run>,
    token: String,
    runs: Arc<Mutex<HashMap<String, Arc<Run>>>>,
}

/// What explains an SSH connection's failure, kept after its stream is
/// gone.
#[derive(Clone)]
pub struct Diagnosis(Arc<Run>);

impl SshStream {
    /// What will explain this connection's failure, if it fails.
    pub fn diagnosis(&self) -> Diagnosis {
        Diagnosis(Arc::clone(&self.run))
    }
}

impl Diagnosis {
    /// Why the SSH connection ended, in words for the user, from `ssh`'s
    /// error output and the questions it asked. Waits a moment for `ssh` to
    /// finish writing.
    pub async fn explain(&self) -> String {
        let run = &self.0;
        let done = run.stderr_done.notified();
        if !run.stderr_closed.load(Ordering::Acquire) {
            let _ = tokio::time::timeout(Duration::from_secs(3), done).await;
        }
        let stderr = run.stderr.lock().unwrap_or_else(|p| p.into_inner()).clone();
        explain(
            &run.target,
            &run.forward,
            &stderr,
            run.secret_asked.load(Ordering::Acquire),
            run.host_refused.load(Ordering::Acquire),
        )
    }
}

/// Words for an SSH failure.
pub fn explain(
    target: &str,
    forward: &str,
    stderr: &str,
    secret_asked: bool,
    host_refused: bool,
) -> String {
    let said = stderr
        .lines()
        .map(str::trim)
        .rfind(|l| {
            !l.is_empty() && !l.starts_with("@@@") && !l.starts_with("Warning: Permanently added")
        })
        .unwrap_or("")
        .to_string();
    if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        return format!(
            "The SSH host key of {target} has CHANGED since you last connected. Someone may \
             be intercepting the connection, so the app refused it. If you know the server's \
             key was replaced, remove the old one with \"ssh-keygen -R HOST\" and connect again."
        );
    }
    if host_refused {
        return format!("You did not trust the SSH host key of {target}.");
    }
    if stderr.contains("Permission denied") {
        let hint = if secret_asked {
            "Your SSH key needs its passphrase, which the app never asks for: add it to \
             ssh-agent with \"ssh-add\" (on macOS, \"ssh-add --apple-use-keychain\") and try again."
        } else {
            "The app logs in with SSH keys only, from ssh-agent or your ~/.ssh keys; \
             passwords are not used. Check that your key is on the server and loaded \
             (\"ssh-add -l\" lists them)."
        };
        return format!("SSH login to {target} was refused. {hint}");
    }
    if stderr.contains("Host key verification failed") {
        return format!(
            "The SSH host key of {target} could not be verified. Connect once with ssh in a \
             terminal to check it, then try again."
        );
    }
    if stderr.contains("open failed") || stderr.contains("stdio forwarding failed") {
        return format!(
            "Logged in to {target}, but nothing answers at {forward} there. Check that \
             Urdr runs on that server and listens on that address."
        );
    }
    if said.is_empty() {
        format!("The SSH connection to {target} ended")
    } else {
        format!("SSH to {target} failed: {said}")
    }
}

impl Drop for SshStream {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        self.runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.token);
    }
}

impl AsyncRead for SshStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for SshStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.stdin).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdin).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdin).poll_shutdown(cx)
    }
}

/// The app started as `ssh`'s askpass program: passes the question in
/// `prompt` to the running app and prints its answer. Returns the exit
/// code: 0 with an answer, 1 when refused.
pub fn askpass_main(env: &str, prompt: &str) -> i32 {
    let Some((addr, token)) = env.split_once(' ') else {
        return 1;
    };
    let Ok(addr) = addr.parse::<SocketAddr>() else {
        return 1;
    };
    // Only ever a loopback address: the question may show a host key and
    // the answer is the user's.
    if !addr.ip().is_loopback() {
        return 1;
    }
    let kind = std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default();
    let Ok(mut tcp) = std::net::TcpStream::connect(addr) else {
        return 1;
    };
    let message = format!("{token}\n{kind}\n{prompt}");
    if tcp.write_all(message.as_bytes()).is_err()
        || tcp.shutdown(std::net::Shutdown::Write).is_err()
    {
        return 1;
    }
    let mut reply = Vec::new();
    if (&mut tcp).take(MAX_PROMPT).read_to_end(&mut reply).is_err() {
        return 1;
    }
    match reply.split_first() {
        Some((b'y', answer)) => {
            let mut out = std::io::stdout();
            let _ = out.write_all(answer);
            let _ = out.write_all(b"\n");
            let _ = out.flush();
            0
        }
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_cannot_be_options() {
        assert!(check_target("you@server").is_ok());
        assert!(check_target("ssh://you@server:2222").is_ok());
        assert!(check_target("prod-db").is_ok());
        assert!(check_target("").is_err());
        assert!(check_target("-oProxyCommand=evil").is_err());
        assert!(check_target("you@server -oProxyCommand=evil").is_err());
        assert!(check_target("you@server\n").is_err());
    }

    #[test]
    fn forwards() {
        assert_eq!(forward_of("localhost", 7878).unwrap(), "localhost:7878");
        assert_eq!(forward_of("::1", 7878).unwrap(), "[::1]:7878");
        assert!(forward_of("-oX", 1).is_err());
        assert!(forward_of("a b", 1).is_err());
        assert!(forward_of("", 1).is_err());
    }

    #[test]
    fn arguments_end_options_before_the_host() {
        let args = arguments("you@server", "localhost:7878");
        let at = args.iter().position(|a| a == "--").unwrap();
        assert_eq!(&args[at + 1..], ["you@server"]);
        assert!(args.windows(2).any(|w| w == ["-W", "localhost:7878"]));
        assert!(args.iter().any(|a| a == "PasswordAuthentication=no"));
        assert!(args.iter().any(|a| a == "ControlMaster=no"));
    }

    #[test]
    fn questions() {
        let host = "The authenticity of host 'db (10.0.0.2)' can't be established.\n\
                    ED25519 key fingerprint is SHA256:abc.\n\
                    Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert!(matches!(Question::of("", host), Question::UnknownHost(_)));
        assert!(matches!(
            Question::of("", "Enter passphrase for key '/home/u/.ssh/id_ed25519': "),
            Question::Secret(_)
        ));
        assert!(matches!(
            Question::of("", "you@db's password: "),
            Question::Secret(_)
        ));
        assert!(matches!(
            Question::of("none", "Confirm user presence for key"),
            Question::Notice(_)
        ));
        assert!(matches!(
            Question::of("confirm", "Allow use of key?"),
            Question::Confirm(_)
        ));
    }

    #[test]
    fn tokens_differ() {
        let a = token().unwrap();
        assert_eq!(a.len(), 64);
        assert_ne!(a, token().unwrap());
    }

    #[test]
    fn failures_are_explained() {
        let changed = "@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n\
                       Host key verification failed.\n";
        assert!(explain("db", "localhost:7878", changed, false, false).contains("CHANGED"));
        let denied = "you@db: Permission denied (publickey).\n";
        assert!(explain("db", "localhost:7878", denied, true, false).contains("ssh-add"));
        assert!(
            explain("db", "localhost:7878", denied, false, false)
                .contains("passwords are not used")
        );
        assert!(
            explain(
                "db",
                "localhost:7878",
                "Host key verification failed.\n",
                false,
                true
            )
            .contains("did not trust")
        );
        let closed = "channel 0: open failed: connect failed: Connection refused\n\
                      stdio forwarding failed\n";
        assert!(
            explain("db", "localhost:7878", closed, false, false)
                .contains("nothing answers at localhost:7878")
        );
        assert!(explain("db", "localhost:7878", "", false, false).contains("ended"));
    }
}
