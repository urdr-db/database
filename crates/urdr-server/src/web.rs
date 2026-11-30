//! What browsers get from the server besides the protocol (work package
//! ST-05): the check of a WebSocket upgrade's `Origin`, and Urðr Studio's
//! static files under [`STUDIO_PATH`].
//!
//! A browser sends `Origin` with every WebSocket upgrade. The server
//! accepts an upgrade without one (other clients) or from its own origin,
//! `https://` and the request's `Host`, and from the origins in
//! [`Web::origins`]; any other is refused with `403` (spec/protocol §1
//! "WebSocket", decision `websocket-origin`).
//!
//! Studio's files are read from a folder once, when the server starts
//! (decision `studio-serving`), so a request can only reach a file that
//! was in that folder then.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use urdr_http_api::{Page, Pages};

use crate::ServerError;

/// The path Studio is served under.
pub const STUDIO_PATH: &str = "/studio/";

/// Most bytes of Studio files the server loads: far more than a built
/// Studio, so a folder named by mistake (such as `/`) is refused.
const MAX_STUDIO_BYTES: u64 = 64 << 20;

/// The policy Studio's pages run under. Studio's scripts and styles come
/// from its own files; CodeMirror sets styles inline, and the build
/// inlines small images and fonts as `data:` URLs. It connects to any
/// server over `wss:`, each of which checks the page's origin itself.
///
/// `'wasm-unsafe-eval'` lets Studio compile its own WebAssembly module
/// (urdr-validate-wasm, decision `offline-validation`), which checks,
/// transforms and evaluates XPath in the browser. It allows only
/// WebAssembly compilation: `eval`, `new Function` and string timers stay
/// blocked, and the module itself must still come from `'self'`.
const STUDIO_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
     style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; \
     connect-src 'self' wss:; object-src 'none'; base-uri 'none'; \
     form-action 'none'; frame-ancestors 'none'";

/// The page Studio shows a stylesheet's HTML output in (decision
/// `preview-page`). Studio frames it, sandboxed and without Studio's
/// origin, and sends it the output.
const PREVIEW_PAGE: &str = "preview.html";

/// The preview page's policy: the output's styles, images, fonts and media
/// load from the web, as in a browser, and only Studio may frame it. No
/// script file runs; the page's `<meta>` policy narrows inline scripts to
/// the page's own, by its hash, so none of the output's run, without the
/// server knowing that hash.
const PREVIEW_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; \
     style-src 'self' 'unsafe-inline' https: http:; img-src 'self' data: blob: https: http:; \
     font-src 'self' data: https: http:; media-src 'self' data: https: http:; \
     form-action 'none'; frame-ancestors 'self'";

/// The browser-facing settings of a server.
#[derive(Clone, Default)]
pub struct Web {
    /// Origins besides the server's own whose pages may open a WebSocket,
    /// each `scheme://host[:port]` in lower case (see [`parse_origin`]).
    pub origins: Vec<String>,
    /// Studio's files, if the server serves Studio.
    pub studio: Option<Arc<Studio>>,
}

impl fmt::Debug for Web {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Web")
            .field("origins", &self.origins)
            .field("studio", &self.studio.as_ref().map(|s| s.files.len()))
            .finish()
    }
}

impl Web {
    /// Whether a WebSocket upgrade whose `Origin` header holds `origin`
    /// and whose `Host` header holds `host` may go ahead.
    pub fn origin_allowed(&self, origin: &str, host: Option<&str>) -> bool {
        let own = host.is_some_and(|h| {
            origin.len() == "https://".len() + h.len()
                && origin
                    .get(..8)
                    .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
                && origin
                    .get(8..)
                    .is_some_and(|rest| rest.eq_ignore_ascii_case(h))
        });
        own || self.origins.iter().any(|o| o.eq_ignore_ascii_case(origin))
    }
}

/// Checks and normalises an origin from the configuration:
/// `scheme://host[:port]`, with scheme `http` or `https` and nothing after
/// the host and port. Returns it in lower case.
///
/// # Errors
/// The text is not such an origin.
pub fn parse_origin(text: &str) -> Result<String, String> {
    let bad = || {
        format!(
            "{text:?} is not an origin; write scheme://host[:port], such as https://studio.example.org"
        )
    };
    let lower = text.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or_else(bad)?;
    let (host, port) = match rest.rsplit_once(':') {
        // An IPv6 address without a port, such as `[::1]`.
        Some((h, p)) if !p.contains(']') => (h, Some(p)),
        _ => (rest, None),
    };
    let host_ok = !host.is_empty()
        && (host.starts_with('[') && host.ends_with(']') && host.len() > 2
            || host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'));
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n > 0));
    if host_ok && port_ok {
        Ok(lower)
    } else {
        Err(bad())
    }
}

/// One of Studio's files.
struct File {
    content_type: &'static str,
    body: Vec<u8>,
}

/// Studio's files, loaded from a built Studio (a `urdr-studio-VERSION.zip` release, unpacked).
pub struct Studio {
    files: HashMap<String, File>,
}

impl fmt::Debug for Studio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Studio")
            .field("files", &self.files.len())
            .finish()
    }
}

impl Studio {
    /// Loads the files of `dir` and its sub-folders.
    ///
    /// # Errors
    /// The folder cannot be read, has no `index.html`, or holds more than
    /// 64 MiB.
    pub fn load(dir: &Path) -> Result<Self, ServerError> {
        let mut files = HashMap::new();
        let mut total = 0;
        read_dir(dir, "", &mut files, &mut total)?;
        if !files.contains_key("index.html") {
            return Err(ServerError::Config(format!(
                "studio: {} has no index.html; name the folder of a built Studio (an unpacked urdr-studio-VERSION.zip)",
                dir.display()
            )));
        }
        Ok(Self { files })
    }

    /// The answer to a `method` request for `path`, or `None` if `path`
    /// is not `/studio` or under [`STUDIO_PATH`]. `/studio` moves to
    /// `/studio/`; only `GET` and `HEAD` are allowed.
    pub(crate) fn page(&self, method: &str, path: &str) -> Option<Page> {
        if !is_studio_path(path.as_bytes()) {
            return None;
        }
        let page = |status, headers| Page {
            status,
            headers,
            body: Vec::new(),
            length: 0,
        };
        let head = match method {
            "GET" => false,
            "HEAD" => true,
            _ => return Some(page(405, vec![("Allow", "GET, HEAD".to_owned())])),
        };
        let Some(rest) = path.strip_prefix(STUDIO_PATH) else {
            return Some(page(301, vec![("Location", STUDIO_PATH.to_owned())]));
        };
        let name = if rest.is_empty() { "index.html" } else { rest };
        let Some(file) = self.files.get(name) else {
            return Some(page(404, Vec::new()));
        };
        // Vite puts a hash of the content in the names under `assets/`,
        // so those never change; anything else is checked every time.
        let cache = if name.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        // Studio's pages may not be framed; the preview page may, by Studio.
        let (policy, frames) = if name == PREVIEW_PAGE {
            (PREVIEW_CSP, "SAMEORIGIN")
        } else {
            (STUDIO_CSP, "DENY")
        };
        Some(Page {
            status: 200,
            headers: vec![
                ("Content-Type", file.content_type.to_owned()),
                ("Cache-Control", cache.to_owned()),
                ("Content-Security-Policy", policy.to_owned()),
                ("X-Content-Type-Options", "nosniff".to_owned()),
                ("X-Frame-Options", frames.to_owned()),
                ("Referrer-Policy", "no-referrer".to_owned()),
                ("Cross-Origin-Opener-Policy", "same-origin".to_owned()),
            ],
            body: if head { Vec::new() } else { file.body.clone() },
            length: file.body.len(),
        })
    }
}

/// Studio's pages, answered on connections the HTTP API serves too.
impl Pages for Studio {
    fn page(&self, method: &str, path: &str) -> Option<Page> {
        Studio::page(self, method, path)
    }
}

/// Whether `path` is `/studio` or under [`STUDIO_PATH`].
pub(crate) fn is_studio_path(path: &[u8]) -> bool {
    path.starts_with(STUDIO_PATH.as_bytes())
        || path == &STUDIO_PATH.as_bytes()[..STUDIO_PATH.len() - 1]
}

fn read_dir(
    dir: &Path,
    prefix: &str,
    files: &mut HashMap<String, File>,
    total: &mut u64,
) -> Result<(), ServerError> {
    let io = |e: std::io::Error| ServerError::Config(format!("studio: {}: {e}", dir.display()));
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path();
        let meta = std::fs::metadata(&path).map_err(io)?;
        let key = format!("{prefix}{name}");
        if meta.is_dir() {
            read_dir(&path, &format!("{key}/"), files, total)?;
        } else if meta.is_file() {
            *total += meta.len();
            if *total > MAX_STUDIO_BYTES {
                return Err(ServerError::Config(format!(
                    "studio: {} holds more than 64 MiB; name the folder of a built Studio (an unpacked urdr-studio-VERSION.zip)",
                    dir.display()
                )));
            }
            let body = std::fs::read(&path).map_err(io)?;
            let content_type = content_type(&name);
            files.insert(key, File { content_type, body });
        }
    }
    Ok(())
}

/// The media type of a file of a built Studio, by its extension.
fn content_type(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn origins_from_the_configuration() {
        for (text, expected) in [
            ("https://studio.example.org", "https://studio.example.org"),
            ("http://localhost:5173", "http://localhost:5173"),
            ("HTTPS://Example.ORG:8443", "https://example.org:8443"),
            ("https://[::1]:7878", "https://[::1]:7878"),
            ("https://[::1]", "https://[::1]"),
        ] {
            assert_eq!(parse_origin(text).as_deref(), Ok(expected), "{text}");
        }
        for bad in [
            "",
            "example.org",
            "https://",
            "https://example.org/",
            "https://example.org/studio",
            "ftp://example.org",
            "https://example.org:0",
            "https://example.org:99999",
            "https://user@example.org",
            "*",
            "null",
        ] {
            assert!(parse_origin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_own_origin_and_listed_ones_are_allowed() {
        let web = Web {
            origins: vec!["http://localhost:5173".into()],
            studio: None,
        };
        let host = Some("localhost:7878");
        assert!(web.origin_allowed("https://localhost:7878", host));
        assert!(web.origin_allowed("HTTPS://LOCALHOST:7878", host));
        assert!(web.origin_allowed("http://localhost:5173", host));
        assert!(!web.origin_allowed("http://localhost:7878", host));
        assert!(!web.origin_allowed("https://localhost:7879", host));
        assert!(!web.origin_allowed("https://evil.example", host));
        assert!(!web.origin_allowed("https://localhost:7878.evil.example", host));
        assert!(!web.origin_allowed("null", host));
        assert!(!web.origin_allowed("https://localhost:7878", None));
    }

    #[test]
    fn studio_files() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Studio::load(dir.path()).is_err(), "no index.html");
        std::fs::write(dir.path().join("index.html"), "<!doctype html>").unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("assets/app-1.js"), "x()").unwrap();
        let studio = Studio::load(dir.path()).unwrap();
        let header = |page: &Page, name: &str| {
            page.headers
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.clone())
        };

        let index = studio.page("GET", "/studio/").unwrap();
        assert_eq!((index.status, index.reason()), (200, "OK"));
        assert_eq!(
            header(&index, "Content-Type").unwrap(),
            "text/html; charset=utf-8"
        );
        assert_eq!(header(&index, "Cache-Control").unwrap(), "no-cache");
        assert!(
            header(&index, "Content-Security-Policy")
                .unwrap()
                .contains("frame-ancestors 'none'")
        );
        assert_eq!(index.body, b"<!doctype html>");
        assert_eq!(index.length, 15);

        let script = studio.page("HEAD", "/studio/assets/app-1.js").unwrap();
        assert_eq!(
            header(&script, "Content-Type").unwrap(),
            "text/javascript; charset=utf-8"
        );
        assert!(
            header(&script, "Cache-Control")
                .unwrap()
                .contains("immutable")
        );
        assert!(script.body.is_empty(), "HEAD has no body");
        assert_eq!(script.length, 3);

        assert_eq!(header(&index, "X-Frame-Options").unwrap(), "DENY");

        // The preview page loads styles from the web and may be framed by
        // Studio; nothing else may be.
        std::fs::write(dir.path().join("preview.html"), "<!doctype html>").unwrap();
        let studio = Studio::load(dir.path()).unwrap();
        let preview = studio.page("GET", "/studio/preview.html").unwrap();
        assert_eq!(preview.status, 200);
        let policy = header(&preview, "Content-Security-Policy").unwrap();
        assert!(policy.contains("frame-ancestors 'self'"), "{policy}");
        assert!(
            policy.contains("style-src 'self' 'unsafe-inline' https:"),
            "{policy}"
        );
        assert!(policy.contains("script-src 'unsafe-inline';"), "{policy}");
        assert_eq!(header(&preview, "X-Frame-Options").unwrap(), "SAMEORIGIN");
        let script = studio.page("GET", "/studio/assets/app-1.js").unwrap();
        assert!(
            header(&script, "Content-Security-Policy")
                .unwrap()
                .contains("frame-ancestors 'none'")
        );

        // Studio's pages and its workers' scripts may compile its own
        // WebAssembly module, and nothing more: no `eval`, no inline script.
        for page in [&index, &script] {
            let policy = header(page, "Content-Security-Policy").unwrap();
            assert!(
                policy.contains("script-src 'self' 'wasm-unsafe-eval';"),
                "{policy}"
            );
            assert!(!policy.contains("'unsafe-eval'"), "{policy}");
            assert!(
                !policy.contains("script-src 'self' 'unsafe-inline'"),
                "{policy}"
            );
        }

        let moved = studio.page("GET", "/studio").unwrap();
        assert_eq!(moved.status, 301);
        assert_eq!(header(&moved, "Location").unwrap(), "/studio/");
        assert_eq!(studio.page("POST", "/studio/").unwrap().status, 405);
        for missing in ["nothing.js", "../index.html", "assets", "assets/"] {
            let page = studio.page("GET", &format!("/studio/{missing}")).unwrap();
            assert_eq!(page.status, 404, "{missing}");
        }
        for other in ["/", "/studiox", "/v1/databases", "/ratatoskr"] {
            assert!(studio.page("GET", other).is_none(), "{other}");
        }
    }
}
