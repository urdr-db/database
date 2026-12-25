//! TLS for schema downloads (package SA-08, decision `schema-sources`).
//!
//! The engine opens the connection itself, to an address it checked, and
//! runs the HTTP; this wraps that connection in rustls, checking the
//! site's certificate for its name against the system's trusted roots
//! (and any the administrator adds). It lives here, not in the engine, so
//! the engine links no TLS library.

use std::net::TcpStream;
use std::sync::Arc;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use urdr_engine::{SchemaStream, SchemaTls};

use crate::ServerError;

/// rustls with the system's roots, plus any extra ones.
#[derive(Debug, Clone)]
pub struct RustlsSchemaTls {
    config: Arc<ClientConfig>,
}

impl RustlsSchemaTls {
    /// TLS that trusts the system's roots and the certificates in
    /// `extra_pem`, if given (for a site an organisation's own authority
    /// signed).
    ///
    /// # Errors
    /// `extra_pem` holds no certificate or a bad one, or no root at all is
    /// trusted.
    pub fn new(extra_pem: Option<&[u8]>) -> Result<Self, ServerError> {
        let bad = |e: &dyn std::fmt::Display| {
            ServerError::Config(format!("schema download certificates: {e}"))
        };
        let mut roots = RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            // A system certificate rustls cannot read is skipped, as
            // browsers do.
            let _ = roots.add(cert);
        }
        if let Some(pem) = extra_pem {
            let certs = CertificateDer::pem_slice_iter(pem)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| bad(&e))?;
            if certs.is_empty() {
                return Err(bad(&"no certificate in the PEM text"));
            }
            for cert in certs {
                roots.add(cert).map_err(|e| bad(&e))?;
            }
        }
        if roots.is_empty() {
            return Err(bad(&"the system has no trusted root certificates"));
        }
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| bad(&e))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            config: Arc::new(config),
        })
    }
}

impl SchemaTls for RustlsSchemaTls {
    fn wrap(&self, tcp: TcpStream, host: &str) -> std::io::Result<Box<dyn SchemaStream>> {
        let invalid = |e: &dyn std::fmt::Display| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, e.to_string())
        };
        let name = ServerName::try_from(host.to_owned()).map_err(|e| invalid(&e))?;
        let conn =
            ClientConnection::new(Arc::clone(&self.config), name).map_err(|e| invalid(&e))?;
        Ok(Box::new(StreamOwned::new(conn, tcp)))
    }
}
