//! The server's data directory: administrator credential, login secret
//! and, optionally, a self-signed TLS certificate.
//!
//! ```text
//! <data-dir>/
//!   security/admin.scram               SCRAM credential of `admin`
//!   security/access.json               other users, roles and grants (decision 47)
//!   security/login-secret              keeps fake salts of unknown users stable
//!   security/initial-admin-password    only if the password was generated
//!   tls/server.crt, tls/server.key     only with `urdr init --self-signed`
//!   databases/<name>/                  one directory per database, managed by the engine
//! ```
//!
//! The files above `databases/` are configuration files, not database
//! files: database files are opened only through `urdr-io` (architecture
//! invariant 4).
//!
//! [`init`] creates the data directory and `security/` readable only by
//! their owner. On Unix, [`load`] refuses to start if `security/` or a
//! file in it can be read or written by anyone else, or if the data
//! directory can be written by anyone else: whoever can change these
//! files can make themselves administrator.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use urdr_security::access::AccessControl;
use urdr_security::scram::ScramCredential;
use urdr_security::users::bootstrap_admin;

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
    /// Users, roles and grants.
    pub users: Arc<AccessControl>,
    /// Secret for unknown users' fake SCRAM salts.
    pub login_secret: Vec<u8>,
}

fn admin_file(root: &Path) -> PathBuf {
    root.join("security").join("admin.scram")
}

fn access_file(root: &Path) -> PathBuf {
    root.join("security").join("access.json")
}

fn secret_file(root: &Path) -> PathBuf {
    root.join("security").join("login-secret")
}

/// The directory holding the databases, one subdirectory each.
pub fn databases_dir(root: &Path) -> PathBuf {
    root.join("databases")
}

/// The directory holding backups (decision `database-backup`), one
/// subdirectory per database.
pub fn backups_dir(root: &Path) -> PathBuf {
    root.join("backups")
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
    if !root.exists() {
        create_private_dir(root)?;
    }
    let security = root.join("security");
    if !security.exists() {
        create_private_dir(&security)?;
    }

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
            if !dir.exists() {
                create_private_dir(&dir)?;
            }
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
    check_permissions(root)?;
    let path = admin_file(root);
    let text = fs::read_to_string(&path).map_err(|e| io_error(&path, e))?;
    let credential = ScramCredential::parse(text.trim())
        .map_err(|e| ServerError::Config(format!("{}: {e}", path.display())))?;
    let path = secret_file(root);
    let login_secret = fs::read(&path).map_err(|e| io_error(&path, e))?;
    let path = access_file(root);
    let users =
        AccessControl::open(credential, &path).map_err(|e| ServerError::Config(e.to_string()))?;
    Ok(Loaded {
        users: Arc::new(users),
        login_secret,
    })
}

/// Creates a directory, and on Unix makes it readable only by its owner.
/// Missing parents are created with the default mode.
fn create_private_dir(path: &Path) -> Result<(), ServerError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|e| io_error(path, e))
}

/// Refuses a data directory others could tamper with (see the module
/// docs). Windows relies on the directory's access control list.
#[cfg(unix)]
fn check_permissions(root: &Path) -> Result<(), ServerError> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |path: &Path| -> Result<u32, ServerError> {
        Ok(fs::metadata(path)
            .map_err(|e| io_error(path, e))?
            .permissions()
            .mode()
            & 0o777)
    };
    let unsafe_mode = |path: &Path, mode: u32, why: &str| {
        ServerError::Config(format!(
            "{} has mode {mode:o}, so {why}; run `chmod go-rwx {}` and start again",
            path.display(),
            path.display()
        ))
    };
    let m = mode(root)?;
    if m & 0o022 != 0 {
        return Err(unsafe_mode(
            root,
            m,
            "other users could replace the security files",
        ));
    }
    let security = root.join("security");
    let m = mode(&security)?;
    if m & 0o077 != 0 {
        return Err(unsafe_mode(&security, m, "other users can reach it"));
    }
    for entry in fs::read_dir(&security).map_err(|e| io_error(&security, e))? {
        let path = entry.map_err(|e| io_error(&security, e))?.path();
        let m = mode(&path)?;
        if m & 0o077 != 0 {
            return Err(unsafe_mode(&path, m, "other users can read or change it"));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_permissions(_root: &Path) -> Result<(), ServerError> {
    Ok(())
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
        assert!(loaded.users.credential("ada").is_none());
        assert_eq!(loaded.login_secret.len(), 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(admin_file(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
            let mode = fs::metadata(dir.path().join("security"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        assert!(init(dir.path(), &InitOptions::default()).is_err());
    }

    #[test]
    fn users_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let options = InitOptions {
            admin_password: Some("correct horse".into()),
            self_signed: None,
        };
        init(&root, &options).unwrap();
        let ada = ScramCredential::new("ada's password", 4096).unwrap();
        load(&root).unwrap().users.create_user("ada", &ada).unwrap();
        assert!(load(&root).unwrap().users.credential("ada").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_files_others_can_reach() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        init(&root, &InitOptions::default()).unwrap();
        load(&root).unwrap();
        let set = |p: &Path, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();

        set(&admin_file(&root), 0o644);
        let e = load(&root).unwrap_err().to_string();
        assert!(e.contains("admin.scram"), "{e}");
        set(&admin_file(&root), 0o600);

        set(&root.join("security"), 0o750);
        assert!(load(&root).is_err());
        set(&root.join("security"), 0o700);

        set(&root, 0o777);
        assert!(load(&root).is_err());
        set(&root, 0o755);
        load(&root).unwrap();
    }

    #[test]
    fn load_needs_init() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).is_err());
    }
}
