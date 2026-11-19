//! The server's data directory: administrator credential, login secret
//! and, optionally, a self-signed TLS certificate.
//!
//! ```text
//! <data-dir>/
//!   security/admin.scram               SCRAM credential of `admin`
//!   security/login-secret              keeps fake salts of unknown users stable
//!   security/initial-admin-password    only if the password was generated
//!   tls/server.crt, tls/server.key     only with `urdr init --self-signed`
//!   databases/<name>/                  one directory per database, managed by the engine
//! ```
//!
//! The files above `databases/` are configuration files, not database
//! files: database files are opened only through `urdr-io` (architecture
//! invariant 4).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use urdr_security::scram::ScramCredential;
use urdr_security::users::{UserDirectory, bootstrap_admin};

use crate::ServerError;
use crate::tls;

/// How to initialize a data directory.
#[derive(Debug, Default)]
pub struct InitOptions {
    /// The administrator password; `None` generates one.
    pub admin_password: Option<String>,
    /// Generate a self-signed TLS certificate for these host names.
    pub self_signed: Option<Vec<String>>,
}

/// What [`init`] created.
#[derive(Debug)]
pub struct InitReport {
    /// File holding the generated administrator password, if one was
    /// generated.
    pub password_file: Option<PathBuf>,
    /// The self-signed certificate, if one was generated.
    pub certificate: Option<PathBuf>,
}

/// What the server loads at start.
#[derive(Debug)]
pub struct Loaded {
    /// Accounts that can log in.
    pub users: UserDirectory,
    /// Secret for unknown users' fake SCRAM salts.
    pub login_secret: Vec<u8>,
}

fn admin_file(root: &Path) -> PathBuf {
    root.join("security").join("admin.scram")
}

fn secret_file(root: &Path) -> PathBuf {
    root.join("security").join("login-secret")
}

/// The directory holding the databases, one subdirectory each.
pub fn databases_dir(root: &Path) -> PathBuf {
    root.join("databases")
}

/// The default certificate path in a data directory.
pub fn certificate_file(root: &Path) -> PathBuf {
    root.join("tls").join("server.crt")
}

/// The default private key path in a data directory.
pub fn key_file(root: &Path) -> PathBuf {
    root.join("tls").join("server.key")
}

/// Whether `root` has been initialized.
pub fn is_initialized(root: &Path) -> bool {
    admin_file(root).exists()
}

/// Initializes a new data directory. Fails if it is already initialized.
pub fn init(root: &Path, options: &InitOptions) -> Result<InitReport, ServerError> {
    if is_initialized(root) {
        return Err(ServerError::Config(format!(
            "{} is already initialized",
            root.display()
        )));
    }
    let security = root.join("security");
    fs::create_dir_all(&security).map_err(|e| io_error(&security, e))?;

    let admin = bootstrap_admin(options.admin_password.as_deref())
        .map_err(|e| ServerError::Config(e.to_string()))?;
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret)
        .map_err(|_| ServerError::Config("random number generator failed".into()))?;
    write_private(&secret_file(root), &secret)?;

    let password_file = match &admin.generated_password {
        Some(p) => {
            let path = security.join("initial-admin-password");
            write_private(&path, format!("{p}\n").as_bytes())?;
            Some(path)
        }
        None => None,
    };

    let certificate = match &options.self_signed {
        Some(names) => {
            let (cert, key) = tls::generate_self_signed(names)?;
            let dir = root.join("tls");
            fs::create_dir_all(&dir).map_err(|e| io_error(&dir, e))?;
            write_private(&key_file(root), key.as_bytes())?;
            let cert_path = certificate_file(root);
            write_private(&cert_path, cert.as_bytes())?;
            Some(cert_path)
        }
        None => None,
    };

    // Written last: its presence marks the directory as initialized.
    write_private(&admin_file(root), admin.credential.to_string().as_bytes())?;
    Ok(InitReport {
        password_file,
        certificate,
    })
}

/// Loads an initialized data directory.
pub fn load(root: &Path) -> Result<Loaded, ServerError> {
    if !is_initialized(root) {
        return Err(ServerError::Config(format!(
            "{} is not initialized; run `urdr init --data-dir {}` first",
            root.display(),
            root.display()
        )));
    }
    let path = admin_file(root);
    let text = fs::read_to_string(&path).map_err(|e| io_error(&path, e))?;
    let credential = ScramCredential::parse(text.trim())
        .map_err(|e| ServerError::Config(format!("{}: {e}", path.display())))?;
    let path = secret_file(root);
    let login_secret = fs::read(&path).map_err(|e| io_error(&path, e))?;
    Ok(Loaded {
        users: UserDirectory::with_admin(credential),
        login_secret,
    })
}

fn io_error(path: &Path, e: std::io::Error) -> ServerError {
    ServerError::Io(format!("{}: {e}", path.display()))
}

/// Writes a new file readable only by its owner (on Unix; on Windows the
/// data directory's access control list applies).
fn write_private(path: &Path, data: &[u8]) -> Result<(), ServerError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|e| io_error(path, e))?;
    file.write_all(data).map_err(|e| io_error(path, e))?;
    file.sync_all().map_err(|e| io_error(path, e))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn init_then_load() {
        let dir = tempfile::tempdir().unwrap();
        let report = init(
            dir.path(),
            &InitOptions {
                admin_password: None,
                self_signed: Some(vec!["localhost".into()]),
            },
        )
        .unwrap();
        let pw = fs::read_to_string(report.password_file.unwrap()).unwrap();
        assert_eq!(pw.trim().len(), 24);
        assert!(report.certificate.unwrap().exists());
        let loaded = load(dir.path()).unwrap();
        assert!(loaded.users.credential("admin").is_some());
        assert_eq!(loaded.login_secret.len(), 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(admin_file(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(init(dir.path(), &InitOptions::default()).is_err());
    }

    #[test]
    fn load_needs_init() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).is_err());
    }
}
