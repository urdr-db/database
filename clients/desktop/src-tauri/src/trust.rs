//! Which server certificates the app trusts.
//!
//! A certificate that the system's certificate store vouches for is always
//! trusted. Any other, such as the self-signed certificate an Urdr server
//! makes for itself, is trusted only once the user has accepted its
//! fingerprint for that server ("trust on first use", as SSH does). The
//! accepted fingerprints are kept in a file in the app's settings folder,
//! one per `host:port`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};

/// A certificate's SHA-256 fingerprint, as colon-separated upper-case hex
/// pairs, the way browsers and `openssl x509 -fingerprint` show it.
pub fn fingerprint(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    let mut out = String::with_capacity(digest.len() * 3);
    for (i, b) in digest.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        out.push_str(&format!("{b:02X}"));
    }
    out
}

/// The fingerprints the user accepted, by `host:port`.
pub struct Pins {
    file: Option<PathBuf>,
    map: Mutex<BTreeMap<String, String>>,
}

impl Pins {
    /// Reads the pins from `file`; a missing or unreadable file holds none.
    /// With no file, pins last until the app closes.
    pub fn load(file: Option<PathBuf>) -> Self {
        let map = file
            .as_ref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Pins {
            file,
            map: Mutex::new(map),
        }
    }

    /// The fingerprint accepted for `server`, if any.
    pub fn get(&self, server: &str) -> Option<String> {
        self.lock().get(server).cloned()
    }

    /// Accepts `fingerprint` for `server`, replacing any earlier one.
    ///
    /// # Errors
    /// The pins file cannot be written.
    pub fn set(&self, server: &str, fingerprint: &str) -> Result<(), String> {
        let mut map = self.lock();
        map.insert(server.to_string(), fingerprint.to_string());
        self.save(&map)
    }

    /// Forgets the fingerprint accepted for `server`.
    ///
    /// # Errors
    /// The pins file cannot be written.
    pub fn forget(&self, server: &str) -> Result<(), String> {
        let mut map = self.lock();
        map.remove(server);
        self.save(&map)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, String>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, map: &BTreeMap<String, String>) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_vec_pretty(map).map_err(|e| e.to_string())?;
        std::fs::write(file, text).map_err(|e| e.to_string())
    }
}

/// The certificate a server presented that was not trusted, and why.
#[derive(Clone, Debug)]
pub struct Refused {
    pub fingerprint: String,
    pub reason: String,
}

/// The system's trusted certificate authorities, read once.
pub fn system_roots(provider: &Arc<CryptoProvider>) -> Option<Arc<WebPkiServerVerifier>> {
    let mut roots = RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    if roots.is_empty() {
        return None;
    }
    WebPkiServerVerifier::builder_with_provider(Arc::new(roots), Arc::clone(provider))
        .build()
        .ok()
}

/// Checks a server's certificate: trusted by the system, or the one the
/// user accepted for this server. Remembers a refused certificate so the
/// caller can show it to the user.
#[derive(Debug)]
pub struct Verifier {
    roots: Option<Arc<WebPkiServerVerifier>>,
    pinned: Option<String>,
    provider: Arc<CryptoProvider>,
    refused: Arc<Mutex<Option<Refused>>>,
}

impl Verifier {
    pub fn new(
        roots: Option<Arc<WebPkiServerVerifier>>,
        pinned: Option<String>,
        provider: Arc<CryptoProvider>,
    ) -> Self {
        Verifier {
            roots,
            pinned,
            provider,
            refused: Arc::default(),
        }
    }

    /// Where the refused certificate, if any, is kept.
    pub fn refused(&self) -> Arc<Mutex<Option<Refused>>> {
        Arc::clone(&self.refused)
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let error = match &self.roots {
            Some(roots) => match roots.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            ) {
                Ok(ok) => return Ok(ok),
                Err(e) => e,
            },
            None => rustls::Error::General("this system trusts no certificate authority".into()),
        };
        let fp = fingerprint(end_entity);
        if self.pinned.as_deref() == Some(fp.as_str()) {
            return Ok(ServerCertVerified::assertion());
        }
        *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(Refused {
            fingerprint: fp,
            reason: error.to_string(),
        });
        Err(error)
    }

    // The handshake's signatures are always checked, pinned or not.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_are_colon_separated_hex() {
        let fp = fingerprint(b"");
        assert_eq!(fp.len(), 32 * 3 - 1);
        assert!(fp.starts_with("E3:B0:C4:42"));
    }

    #[test]
    fn pins_persist() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("pins.json");
        let pins = Pins::load(Some(file.clone()));
        assert_eq!(pins.get("db:7878"), None);
        pins.set("db:7878", "AA:BB").unwrap();
        let again = Pins::load(Some(file.clone()));
        assert_eq!(again.get("db:7878").as_deref(), Some("AA:BB"));
        again.forget("db:7878").unwrap();
        assert_eq!(Pins::load(Some(file)).get("db:7878"), None);
    }
}
