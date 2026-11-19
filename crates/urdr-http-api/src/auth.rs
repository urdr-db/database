//! Who is calling: HTTP Basic authentication or a bearer token
//! (decision 75, `docs/security/authentication.md`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use urdr_engine::AccessControl;
use urdr_security::scram::verify_password;

use crate::Api;
use crate::error::ApiError;

/// How long a token stays valid.
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// Most tokens the server keeps at once; beyond that, the oldest go.
const MAX_TOKENS: usize = 10_000;

/// Tokens handed out, by the SHA-256 of the token, so the map never holds
/// one that could be used as is.
#[derive(Default)]
pub(crate) struct Tokens {
    map: Mutex<HashMap<[u8; 32], (String, Instant)>>,
}

impl Tokens {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 32], (String, Instant)>> {
        // Every change is one insert or remove, so a panic elsewhere
        // cannot leave the map half-changed.
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new token for `user`.
    pub(crate) fn issue(&self, user: &str) -> Result<String, ApiError> {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|_| ApiError::internal("no random token"))?;
        let token = URL_SAFE_NO_PAD.encode(raw);
        let now = Instant::now();
        let mut map = self.lock();
        map.retain(|_, (_, until)| *until > now);
        if map.len() >= MAX_TOKENS {
            let oldest = map
                .iter()
                .min_by_key(|(_, (_, until))| *until)
                .map(|(k, _)| *k);
            if let Some(k) = oldest {
                map.remove(&k);
            }
        }
        map.insert(digest(&token), (user.to_owned(), now + TOKEN_LIFETIME));
        Ok(token)
    }

    /// The user a token belongs to, while it is valid.
    fn user(&self, token: &str) -> Option<String> {
        let key = digest(token);
        let mut map = self.lock();
        match map.get(&key) {
            Some((user, until)) if *until > Instant::now() => Some(user.clone()),
            Some(_) => {
                map.remove(&key);
                None
            }
            None => None,
        }
    }

    /// Ends a token; `false` if it was not valid.
    pub(crate) fn revoke(&self, token: &str) -> bool {
        self.lock().remove(&digest(token)).is_some()
    }
}

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// The authenticated caller of a request.
#[derive(Debug, Clone)]
pub struct Caller {
    /// The user name.
    pub user: String,
    /// The bearer token the request used, if any.
    pub token: Option<String>,
}

impl FromRequestParts<Arc<Api>> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, api: &Arc<Api>) -> Result<Self, ApiError> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| ApiError::unauthorized("log in with HTTP Basic or a bearer token"))?;
        let (scheme, value) = header.split_once(' ').unwrap_or((header, ""));
        let value = value.trim();
        if scheme.eq_ignore_ascii_case("bearer") {
            let user = api
                .tokens
                .user(value)
                .ok_or_else(|| ApiError::unauthorized("the token is not valid or has expired"))?;
            return Ok(Caller {
                user,
                token: Some(value.to_owned()),
            });
        }
        if !scheme.eq_ignore_ascii_case("basic") {
            return Err(ApiError::unauthorized("use HTTP Basic or a bearer token"));
        }
        let decoded = STANDARD
            .decode(value)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(|| ApiError::unauthorized("malformed Basic credentials"))?;
        let (user, password) = decoded
            .split_once(':')
            .ok_or_else(|| ApiError::unauthorized("malformed Basic credentials"))?;
        let (user, password) = (user.to_owned(), password.to_owned());
        let access = Arc::clone(&api.access);
        let fake_key = Arc::clone(&api.fake_key);
        // PBKDF2 takes milliseconds of CPU: off the async threads.
        let checked = tokio::task::spawn_blocking(move || {
            check_password(&access, &fake_key, &user, &password).then_some(user)
        })
        .await
        .map_err(|_| ApiError::internal("password check failed"))?;
        let user = checked.ok_or_else(|| ApiError::unauthorized("wrong user name or password"))?;
        Ok(Caller { user, token: None })
    }
}

fn check_password(access: &AccessControl, fake_key: &[u8], user: &str, password: &str) -> bool {
    verify_password(access.credential(user).as_ref(), user, password, fake_key)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn tokens() {
        let t = Tokens::default();
        let a = t.issue("alice").unwrap();
        let b = t.issue("bob").unwrap();
        assert_ne!(a, b);
        assert_eq!(t.user(&a).as_deref(), Some("alice"));
        assert_eq!(t.user(&b).as_deref(), Some("bob"));
        assert_eq!(t.user("nonsense"), None);
        assert!(t.revoke(&a));
        assert!(!t.revoke(&a));
        assert_eq!(t.user(&a), None);
        // Expired tokens are refused and forgotten.
        t.lock().get_mut(&digest(&b)).unwrap().1 = Instant::now();
        assert_eq!(t.user(&b), None);
        assert!(t.lock().is_empty());
    }
}
