//! User accounts. For now there is one: the built-in administrator.
//!
//! A new database gets its administrator password from the
//! `URDR_ADMIN_PASSWORD` environment variable when the server initializes
//! it. Without the variable, [`bootstrap_admin`] generates a random
//! password, which the server writes once to an owner-only file so the
//! operator can read it (decision recorded in `docs/decisions.md`). Either
//! way only the SCRAM credential is kept afterwards, never the password.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::scram::{DEFAULT_ITERATIONS, ScramCredential, ScramError};

/// Name of the built-in administrator.
pub const ADMIN_USER: &str = "admin";

/// Environment variable that sets the administrator password at
/// initialization.
pub const ADMIN_PASSWORD_ENV: &str = "URDR_ADMIN_PASSWORD";

/// Shortest password accepted for the administrator.
pub const MIN_PASSWORD_LEN: usize = 8;

/// The result of setting up the administrator on a new database.
#[derive(Debug)]
pub struct AdminBootstrap {
    /// The credential to store.
    pub credential: ScramCredential,
    /// The generated password, when none was given. The caller shows it to
    /// the operator once and then forgets it.
    pub generated_password: Option<String>,
}

/// Why the administrator could not be set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootstrapError {
    /// The given password is shorter than [`MIN_PASSWORD_LEN`] characters.
    PasswordTooShort,
    /// Deriving the credential failed.
    Scram(ScramError),
}

impl std::fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BootstrapError::PasswordTooShort => write!(
                f,
                "{ADMIN_PASSWORD_ENV} must be at least {MIN_PASSWORD_LEN} characters"
            ),
            BootstrapError::Scram(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for BootstrapError {}

impl From<ScramError> for BootstrapError {
    fn from(e: ScramError) -> Self {
        BootstrapError::Scram(e)
    }
}

/// Creates the administrator credential from `password` (normally the
/// value of [`ADMIN_PASSWORD_ENV`]), or from a fresh random password.
pub fn bootstrap_admin(password: Option<&str>) -> Result<AdminBootstrap, BootstrapError> {
    match password {
        Some(p) if p.chars().count() < MIN_PASSWORD_LEN => Err(BootstrapError::PasswordTooShort),
        Some(p) => Ok(AdminBootstrap {
            credential: ScramCredential::new(p, DEFAULT_ITERATIONS)?,
            generated_password: None,
        }),
        None => {
            let p = generate_password()?;
            Ok(AdminBootstrap {
                credential: ScramCredential::new(&p, DEFAULT_ITERATIONS)?,
                generated_password: Some(p),
            })
        }
    }
}

/// A random password with 144 bits of entropy, in URL-safe base64.
pub fn generate_password() -> Result<String, ScramError> {
    let mut bytes = [0u8; 18];
    getrandom::fill(&mut bytes).map_err(|_| ScramError::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The accounts the server can authenticate.
#[derive(Clone, Debug)]
pub struct UserDirectory {
    admin: ScramCredential,
}

impl UserDirectory {
    /// A directory holding only the administrator.
    pub fn with_admin(admin: ScramCredential) -> Self {
        Self { admin }
    }

    /// The credential for `user`, or `None` if there is no such user.
    pub fn credential(&self, user: &str) -> Option<ScramCredential> {
        (user == ADMIN_USER).then(|| self.admin.clone())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::scram::{ChannelBinding, ScramClient, ScramServer};

    fn login(dir: &UserDirectory, user: &str, password: &str) -> bool {
        let (client, first) = ScramClient::start(user, password, ChannelBinding::None).unwrap();
        let (server, sf) = ScramServer::start(
            client.mechanism(),
            &first,
            &ChannelBinding::None,
            false,
            b"k",
            |u| dir.credential(u),
        )
        .unwrap();
        let (verifier, cf) = client.respond(&sf).unwrap();
        server
            .finish(&cf)
            .and_then(|sfinal| verifier.verify(&sfinal))
            .is_ok()
    }

    #[test]
    fn given_password_logs_in() {
        let b = bootstrap_admin(Some("correct horse")).unwrap();
        assert!(b.generated_password.is_none());
        let dir = UserDirectory::with_admin(b.credential);
        assert!(login(&dir, ADMIN_USER, "correct horse"));
        assert!(!login(&dir, ADMIN_USER, "wrong horse"));
        assert!(!login(&dir, "root", "correct horse"));
    }

    #[test]
    fn generated_password_logs_in() {
        let b = bootstrap_admin(None).unwrap();
        let p = b.generated_password.clone().unwrap();
        assert_eq!(p.len(), 24);
        let dir = UserDirectory::with_admin(b.credential);
        assert!(login(&dir, ADMIN_USER, &p));
    }

    #[test]
    fn short_password_is_refused() {
        assert_eq!(
            bootstrap_admin(Some("short")).err(),
            Some(BootstrapError::PasswordTooShort)
        );
    }
}
