//! A stand-in for `ssh`, for the app's tests (`src/ssh.rs`): with `-W
//! host:port` it joins its standard input and output to `host:port`, as
//! `ssh -W` does once logged in. CI machines have no SSH server to log in
//! to, so the tests run this instead.
//!
//! The user part of the host says what else it does: `unknown-host@...`
//! first asks `SSH_ASKPASS` about an unknown host key, as `ssh` does, and
//! stops if the answer is not `yes`; `passphrase@...` asks for a key's
//! passphrase and then fails to log in. Started as the askpass program (`URDR_STUDIO_ASKPASS` set),
//! with no `-W`, it is the app's askpass program.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, exit};

fn ask(prompt: &str) -> Option<String> {
    let askpass = std::env::var("SSH_ASKPASS").ok()?;
    let out = Command::new(askpass).arg(prompt).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    // ssh passes its own environment on, so only arguments tell the two
    // apart: ssh's have -W.
    let askpass = std::env::var(urdr_studio_desktop::ssh::ASKPASS_ENV);
    if let (Ok(env), false) = (askpass, std::env::args().any(|a| a == "-W")) {
        let prompt = std::env::args().nth(1).unwrap_or_default();
        exit(urdr_studio_desktop::ssh::askpass_main(&env, &prompt));
    }
    let args: Vec<String> = std::env::args().collect();
    let target = args.last().cloned().unwrap_or_default();
    let Some(forward) = args.windows(2).find(|w| w[0] == "-W").map(|w| w[1].clone()) else {
        eprintln!("fake-ssh: no -W");
        exit(255);
    };
    if target.starts_with("unknown-host@") {
        let prompt = format!(
            "The authenticity of host '{target}' can't be established.\n\
             ED25519 key fingerprint is SHA256:fake.\n\
             Are you sure you want to continue connecting (yes/no/[fingerprint])? "
        );
        if ask(&prompt).as_deref() != Some("yes") {
            eprintln!("Host key verification failed.");
            exit(255);
        }
    }
    if target.starts_with("passphrase@") {
        let _ = ask("Enter passphrase for key '/home/you/.ssh/id_ed25519': ");
        eprintln!("{target}: Permission denied (publickey).");
        exit(255);
    }
    let Ok(tcp) = TcpStream::connect(forward.as_str()) else {
        eprintln!("channel 0: open failed: connect failed: Connection refused");
        eprintln!("stdio forwarding failed");
        exit(255);
    };
    let mut up = tcp.try_clone().unwrap();
    let mut down = tcp;
    let sender = std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 8192];
        while let Ok(n) = stdin.read(&mut buf) {
            if n == 0 || up.write_all(&buf[..n]).is_err() {
                break;
            }
        }
        let _ = up.shutdown(std::net::Shutdown::Write);
    });
    let mut stdout = std::io::stdout();
    let mut buf = [0u8; 8192];
    while let Ok(n) = down.read(&mut buf) {
        if n == 0 || stdout.write_all(&buf[..n]).is_err() || stdout.flush().is_err() {
            break;
        }
    }
    drop(sender);
}
