//! TLS 1.3 setup.

use std::path::Path;
use std::sync::Arc;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::ServerError;

/// ALPN protocol id of Ratatoskr 1.
pub const ALPN: &[u8] = b"ratatoskr/1";

/// ALPN protocol id of HTTP/1.1, which carries WebSocket. The server never
/// offers `h2`, where WebSocket needs a different handshake.
pub const ALPN_HTTP: &[u8] = b"http/1.1";

/// Generates a self-signed certificate for `names`; returns the
/// certificate and private key as PEM.
pub fn generate_self_signed(names: &[String]) -> Result<(String, String), ServerError> {
    let key = rcgen::generate_simple_self_signed(names.to_vec())
        .map_err(|e| ServerError::Config(format!("cannot generate certificate: {e}")))?;
    Ok((key.cert.pem(), key.signing_key.serialize_pem()))
}

/// A TLS 1.3-only server configuration from PEM files, offering the
/// Ratatoskr ALPN id and HTTP/1.1 for WebSocket.
pub fn server_config(cert: &Path, key: &Path) -> Result<Arc<rustls::ServerConfig>, ServerError> {
    let bad = |path: &Path, e: &dyn std::fmt::Display| {
        ServerError::Config(format!("{}: {e}", path.display()))
    };
    let certs = CertificateDer::pem_file_iter(cert)
        .and_then(|it| it.collect::<Result<Vec<_>, _>>())
        .map_err(|e| bad(cert, &e))?;
    if certs.is_empty() {
        return Err(bad(cert, &"no certificate found"));
    }
    let key_der = PrivateKeyDer::from_pem_file(key).map_err(|e| bad(key, &e))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| ServerError::Config(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(certs, key_der)
        .map_err(|e| ServerError::Config(format!("certificate and key: {e}")))?;
    config.alpn_protocols = vec![ALPN.to_vec(), ALPN_HTTP.to_vec()];
    Ok(Arc::new(config))
}
