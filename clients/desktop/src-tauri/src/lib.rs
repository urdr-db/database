//! Urðr Studio as a desktop app (work package ST-15).
//!
//! A window that shows the desktop build of Studio (`vite build --mode
//! desktop` in `clients/studio`), plus the few things a web page cannot do
//! well, offered to it as commands:
//!
//! - [`socket`]: connections to servers opened here, which send no web
//!   origin, so servers need no `--allow-origin`;
//! - [`trust`]: self-signed certificates accepted once per server, after a
//!   system dialog shows their fingerprint;
//! - [`folders`]: projects kept in real folders, on every system;
//! - [`ssh`]: connections through an SSH host, with the system's `ssh`;
//! - [`download`]: schemas a document names on the web, which the window
//!   may not download itself.
//!
//! It also serves Studio's preview page on a scheme of its own,
//! `urdr-preview` (see `preview_page`).
//!
//! The app changes nothing on the server side and speaks the same protocol
//! as Studio in a browser.

pub mod download;
pub mod folders;
pub mod socket;
pub mod ssh;
pub mod trust;

use std::sync::Arc;

use serde::Serialize;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request, Response};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use folders::{Entry, FolderError, Folders, Stat};
use socket::{ConnectError, Route, SocketEvent, Sockets, Tls};
use ssh::{Asked, Question, Tunnels};

/// An open socket: its number and the subprotocol the server chose.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Opened {
    id: u32,
    protocol: String,
}

/// Asks the user a yes-or-no question in a system dialog, which the page
/// can neither draw nor answer.
async fn ask(app: &AppHandle, title: &str, text: String, yes: &str, warning: bool) -> bool {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .message(text)
        .title(title)
        .kind(if warning {
            MessageDialogKind::Warning
        } else {
            MessageDialogKind::Info
        })
        .buttons(MessageDialogButtons::OkCancelCustom(
            yes.into(),
            "Cancel".into(),
        ))
        .show(move |ok| {
            let _ = tx.send(ok);
        });
    rx.await.unwrap_or(false)
}

/// Asks the user about one of `ssh`'s questions in a system dialog, and
/// gives back the answer `ssh` expects.
async fn ask_ssh(app: &AppHandle, asked: &Asked) -> Option<String> {
    match &asked.question {
        Question::UnknownHost(prompt) => {
            // ssh's own words, without its closing question.
            let shown: Vec<&str> = prompt
                .lines()
                .filter(|l| !l.contains("continue connecting"))
                .collect();
            let text = format!(
                "This computer has not connected to the SSH host {} before.\n\n{}\n\n\
                 Trust it only if this fingerprint matches the server's own, which \
                 `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` shows on the server. \
                 Its key is then added to your known_hosts, as ssh in a terminal does.",
                asked.target,
                shown.join("\n")
            );
            ask(app, "Trust this SSH host?", text, "Trust", true)
                .await
                .then(|| "yes".to_string())
        }
        Question::Confirm(prompt) => ask(app, "SSH", prompt.clone(), "Allow", false)
            .await
            .then(String::new),
        Question::Notice(_) | Question::Secret(_) => None,
    }
}

/// The client schema downloads use, or why there is none.
struct Downloads(Result<ureq::Agent, String>);

/// Downloads the schema at the `https` address `url`, as text
/// ([`download`]).
#[tauri::command]
async fn schema_download(url: String, downloads: State<'_, Downloads>) -> Result<String, String> {
    let agent = downloads.0.clone()?;
    tauri::async_runtime::spawn_blocking(move || download::schema(&agent, &url))
        .await
        .map_err(|e| e.to_string())?
}

/// Opens a WebSocket to a server, straight or through the SSH host `ssh`
/// names. A certificate the system does not trust is shown to the user,
/// who may accept it for this server.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn socket_open(
    app: AppHandle,
    url: String,
    protocol: String,
    ssh: Option<String>,
    on_data: Channel<InvokeResponseBody>,
    on_event: Channel<SocketEvent>,
    tls: State<'_, Tls>,
    tunnels: State<'_, Tunnels>,
    sockets: State<'_, Arc<Sockets>>,
) -> Result<Opened, ConnectError> {
    let route = match ssh.as_deref().map(str::trim) {
        Some(target) if !target.is_empty() => Route::Ssh {
            tunnels: &tunnels,
            target,
        },
        _ => Route::Direct,
    };
    let (socket, chosen) = match socket::connect(&url, &protocol, &tls, route).await {
        Ok(open) => open,
        Err(ConnectError::Untrusted {
            server,
            fingerprint,
            changed,
            reason,
        }) => {
            let text = if changed {
                format!(
                    "The certificate of {server} has CHANGED since you accepted it.\n\n\
                     Someone may be intercepting the connection. Accept the new \
                     certificate only if you know the server's certificate was replaced, \
                     and its fingerprint matches:\n\n{fingerprint}"
                )
            } else {
                format!(
                    "Your system does not trust the certificate of {server} ({reason}).\n\n\
                     A server set up with `urdr init --self-signed` has a certificate of its \
                     own. Accept it only if this fingerprint matches the server's, which \
                     `openssl x509 -noout -fingerprint -sha256 -in tls/server.crt` shows in \
                     its data folder:\n\n{fingerprint}"
                )
            };
            let title = if changed {
                "Server certificate changed"
            } else {
                "Trust this server?"
            };
            if !ask(&app, title, text, "Trust", changed).await {
                return Err(ConnectError::Untrusted {
                    server,
                    fingerprint,
                    changed,
                    reason: "you did not accept the certificate".into(),
                });
            }
            tls.pins
                .set(&server, &fingerprint)
                .map_err(|e| ConnectError::Failed { message: e })?;
            socket::connect(&url, &protocol, &tls, route).await?
        }
        Err(e) => return Err(e),
    };
    let id = sockets.start(
        socket,
        move |bytes| {
            let _ = on_data.send(InvokeResponseBody::Raw(bytes));
        },
        move |event| {
            let _ = on_event.send(event);
        },
    );
    Ok(Opened {
        id,
        protocol: chosen,
    })
}

/// Sends one binary message: the request's body, to the socket its
/// `socket` header names.
#[tauri::command]
fn socket_send(request: Request<'_>, sockets: State<'_, Arc<Sockets>>) -> Result<(), String> {
    let id = request
        .headers()
        .get("socket")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or("no socket header")?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("the message must be bytes".into());
    };
    sockets.send(id, bytes.clone())
}

#[tauri::command]
fn socket_close(id: u32, sockets: State<'_, Arc<Sockets>>) {
    sockets.close(id);
}

/// A folder the user picked.
#[derive(Serialize)]
struct Picked {
    path: String,
    name: String,
}

/// Lets the user pick a folder in the system's dialog; Studio may then
/// read and write inside it.
#[tauri::command]
async fn folder_pick(
    app: AppHandle,
    folders: State<'_, Folders>,
) -> Result<Option<Picked>, FolderError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Open a folder as a project")
        .pick_folder(move |picked| {
            let _ = tx.send(picked.and_then(|p| p.into_path().ok()));
        });
    let Some(path) = rx.await.ok().flatten() else {
        return Ok(None);
    };
    let root = folders.add(&path)?;
    let name = root.file_name().map_or_else(
        || root.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    Ok(Some(Picked {
        path: root.to_string_lossy().into_owned(),
        name,
    }))
}

#[tauri::command]
fn folder_list(path: String, folders: State<'_, Folders>) -> Result<Vec<Entry>, FolderError> {
    folders.list(&path)
}

#[tauri::command]
fn folder_stat(path: String, folders: State<'_, Folders>) -> Result<Stat, FolderError> {
    folders.stat(&path)
}

#[tauri::command]
fn folder_read(path: String, folders: State<'_, Folders>) -> Result<Response, FolderError> {
    folders.read(&path).map(Response::new)
}

/// Writes the request's body to the file its `path` header names,
/// percent-encoded.
#[tauri::command]
fn folder_write(request: Request<'_>, folders: State<'_, Folders>) -> Result<(), FolderError> {
    let bad = |message: &str| FolderError {
        name: "TypeError",
        message: message.into(),
    };
    let path = request
        .headers()
        .get("path")
        .and_then(|v| v.to_str().ok())
        .and_then(percent_decode)
        .ok_or_else(|| bad("no path header"))?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(bad("the file must be bytes"));
    };
    folders.write(&path, bytes)
}

#[tauri::command]
fn folder_mkdir(path: String, folders: State<'_, Folders>) -> Result<(), FolderError> {
    folders.make_dir(&path)
}

#[tauri::command]
fn folder_remove(
    path: String,
    recursive: bool,
    folders: State<'_, Folders>,
) -> Result<(), FolderError> {
    folders.remove(&path, recursive)
}

/// Decodes `encodeURIComponent`'s output; `None` if it is not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Studio's preview page (decision `preview-page`), where a stylesheet's
/// HTML output is shown with its styles, images and fonts from the web.
/// The web view gives every page the app serves itself the app's policy,
/// which blocks them, so the page is served on its own scheme, under the
/// policy in its `<meta>`: no script runs but its own. Studio frames it
/// from `urdr-preview://localhost/preview.html`, or
/// `http://urdr-preview.localhost/preview.html` on Windows.
const PREVIEW_PAGE: &[u8] = include_bytes!("../../../studio/public/preview.html");

/// Answers a request on the `urdr-preview` scheme: the preview page, or
/// 404 for anything else.
fn preview_page(path: &str) -> tauri::http::Response<Vec<u8>> {
    let builder = tauri::http::Response::builder();
    let response = if path == "/preview.html" {
        builder
            .header("Content-Type", "text/html; charset=utf-8")
            .header("X-Content-Type-Options", "nosniff")
            .body(PREVIEW_PAGE.to_vec())
    } else {
        builder.status(404).body(Vec::new())
    };
    response.unwrap_or_default()
}

/// Runs the app as `ssh`'s askpass program, when `ssh` started it so
/// ([`ssh::askpass_main`]). Returns the exit code, or `None` for a normal
/// start.
pub fn askpass() -> Option<i32> {
    let env = std::env::var(ssh::ASKPASS_ENV).ok()?;
    let prompt = std::env::args().nth(1).unwrap_or_default();
    Some(ssh::askpass_main(&env, &prompt))
}

/// Starts the app.
///
/// # Panics
/// The window cannot be created, as when the system has no web view.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol("urdr-preview", |_, request| {
            preview_page(request.uri().path())
        })
        .setup(|app| {
            let config = app.path().app_config_dir().ok();
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            app.manage(Downloads(download::client(&provider)));
            app.manage(Tls {
                roots: trust::system_roots(&provider),
                provider,
                pins: trust::Pins::load(
                    config.as_ref().map(|d| d.join("trusted-certificates.json")),
                ),
            });
            app.manage(Folders::load(
                config.as_ref().map(|d| d.join("folders.json")),
            ));
            app.manage(Arc::new(Sockets::default()));
            let (questions, mut asked) = tokio::sync::mpsc::unbounded_channel::<Asked>();
            app.manage(Tunnels::new("ssh", std::env::current_exe().ok(), questions));
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Some(q) = asked.recv().await {
                    let answer = ask_ssh(&handle, &q).await;
                    let _ = q.answer.send(answer);
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            socket_open,
            socket_send,
            socket_close,
            folder_pick,
            folder_list,
            folder_stat,
            folder_read,
            folder_write,
            folder_mkdir,
            folder_remove,
            schema_download,
        ])
        .run(tauri::generate_context!())
        .expect("cannot start Urðr Studio");
}

#[cfg(test)]
mod tests {
    #[test]
    fn preview_page() {
        let page = super::preview_page("/preview.html");
        assert_eq!(page.status(), 200);
        let kind = page
            .headers()
            .get("Content-Type")
            .and_then(|v| v.to_str().ok());
        assert_eq!(kind, Some("text/html; charset=utf-8"));
        let text = String::from_utf8(page.into_body()).unwrap();
        assert!(text.contains("Content-Security-Policy"), "its own policy");
        assert_eq!(super::preview_page("/other.html").status(), 404);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(
            super::percent_decode("/a%20b/%C3%B0.xq").as_deref(),
            Some("/a b/ð.xq")
        );
        assert_eq!(super::percent_decode("%zz"), None);
        assert_eq!(super::percent_decode("%C3"), None);
    }
}
