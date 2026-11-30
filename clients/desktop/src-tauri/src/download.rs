//! Schemas downloaded by the app's native code, for Studio's checks in
//! the browser engine (decision `offline-validation`).
//!
//! Studio reads a schema a document names on the web, such as TEI's
//! `tei_all.xsd`, and checks the document against it. In a browser it
//! downloads the schema itself, which works when the site lets other sites
//! read its files (CORS). The app's window may contact nothing but the app
//! (its `connect-src` policy in `tauri.conf.json`), so it asks for the
//! download here instead, where neither the policy nor CORS applies.
//!
//! What a download may do is kept small, since any page in the window
//! could ask for one: `https` only, also after a redirect; a `GET` with no
//! cookies or credentials; through the proxy the
//! environment names (`HTTPS_PROXY`), if any; at most [`MAX_BYTES`], within [`TIMEOUT`]. TLS
//! is checked against the system's certificate authorities, with no
//! exceptions, unlike connections to Urdr servers ([`crate::trust`]).

use std::sync::Arc;
use std::time::Duration;

use rustls::crypto::CryptoProvider;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

/// The largest schema document downloaded. TEI's `tei_all.xsd` is a few
/// megabytes; a schema many times larger is more likely a wrong address.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// How long a download may take, from the request to the last byte.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// How many redirects a download follows.
const REDIRECTS: u32 = 5;

/// Refuses an address that is not a plain `https` URL: another scheme, or
/// a user name or password in it, which a schema address never needs.
pub fn check_url(url: &str) -> Result<ureq::http::Uri, String> {
    let parsed: ureq::http::Uri = url
        .parse()
        .map_err(|e| format!("{url} is not a web address: {e}"))?;
    if parsed.scheme_str() != Some("https") {
        return Err(format!("{url} is not an https address"));
    }
    let Some(authority) = parsed.authority() else {
        return Err(format!("{url} names no host"));
    };
    if authority.as_str().contains('@') {
        return Err(format!("{url} carries a user name or password"));
    }
    if authority.host().is_empty() {
        return Err(format!("{url} names no host"));
    }
    Ok(parsed)
}

/// Builds the HTTP client downloads use, which trusts this computer's
/// certificate authorities and nothing else.
pub fn client(provider: &Arc<CryptoProvider>) -> Result<ureq::Agent, String> {
    let roots: Vec<Certificate<'static>> = rustls_native_certs::load_native_certs()
        .certs
        .iter()
        .map(|c| Certificate::from_der(c.as_ref()).to_owned())
        .collect();
    if roots.is_empty() {
        return Err("this computer's trusted certificates could not be read".into());
    }
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::from(roots))
        .unversioned_rustls_crypto_provider(Arc::clone(provider))
        .build();
    Ok(ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(REDIRECTS)
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .user_agent(concat!("UrdrStudio/", env!("CARGO_PKG_VERSION")))
        .accept("application/xml, text/xml, */*")
        .build()
        .new_agent())
}

/// Downloads the schema at `url`, as text. It blocks, so callers run it
/// off the app's async threads. The error says why, in words Studio shows
/// after the address.
pub fn schema(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let parsed = check_url(url)?;
    let mut response = agent.get(parsed).call().map_err(|e| why(&e))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("answered {}", status.as_u16()));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BYTES)
        .read_to_vec()
        .map_err(|e| why(&e))?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// A download error in plain words.
fn why(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => format!("took longer than {} seconds", TIMEOUT.as_secs()),
        ureq::Error::HostNotFound => "names a host that was not found".into(),
        ureq::Error::ConnectionFailed => "could not be reached".into(),
        ureq::Error::TooManyRedirects => "was redirected too many times".into(),
        ureq::Error::RequireHttpsOnly(_) => "was redirected to an address that is not https".into(),
        ureq::Error::BodyExceedsLimit(_) => {
            format!("is larger than {} MB", MAX_BYTES / (1024 * 1024))
        }
        e => format!("could not be downloaded ({e})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_addresses() {
        assert!(
            check_url("https://tei-c.org/Vault/P5/current/xml/tei/custom/schema/xsd/tei_all.xsd")
                .is_ok()
        );
        assert!(check_url("http://tei-c.org/tei_all.xsd").is_err());
        assert!(check_url("file:///etc/passwd").is_err());
        assert!(check_url("ftp://example.org/a.xsd").is_err());
        assert!(check_url("https://user:secret@example.org/a.xsd").is_err());
        assert!(check_url("https://user@example.org/a.xsd").is_err());
        assert!(check_url("not a url").is_err());
    }

    #[test]
    fn refuses_before_connecting() {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let Ok(agent) = client(&provider) else {
            return; // A system with no certificate authorities.
        };
        let e = schema(&agent, "http://example.org/a.xsd").unwrap_err();
        assert!(e.contains("not an https address"), "{e}");
    }
}
