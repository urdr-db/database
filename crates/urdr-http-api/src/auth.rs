//! Who is calling: HTTP Basic authentication or a bearer token
//! (decision 75, `docs/security/authentication.md`), with limits on
//! password checks and a refusal of cross-site requests.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::{HeaderName, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use urdr_engine::AccessControl;
use urdr_security::scram::verify_password;

use crate::Api;
use crate::error::ApiError;

/// How long a token stays valid.
pub const TOKEN_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// Most tokens the server keeps at once; beyond that, the oldest go.
const MAX_TOKENS: usize = 10_000;

/// Most tokens one user holds at once; beyond that, their oldest goes.
pub const MAX_TOKENS_PER_USER: usize = 20;

/// Most password checks running at once. Each takes milliseconds of CPU
/// on the blocking threads, which queries use too.
pub const CONCURRENT_CHECKS: usize = 4;

/// How long a request waits for a free password check before `429`.
const CHECK_WAIT: Duration = Duration::from_secs(2);

/// Failed logins from one address before it has to wait.
pub const FREE_FAILURES: u32 = 5;

/// The longest wait after failed logins.
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Failures older than this are forgotten.
const FAILURE_MEMORY: Duration = Duration::from_secs(15 * 60);

/// Most addresses whose failures are remembered at once.
const MAX_TRACKED: usize = 10_000;

/// The address a request came from. [`crate::HttpService::serve`] adds it
/// to every request; without it, failed logins are not counted per
/// address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer(pub IpAddr);

struct TokenEntry {
    user: String,
    /// The user's `StoredKey` when the token was made: a password change,
    /// or dropping and re-creating the user, ends the token.
    stored_key: [u8; 32],
    until: Instant,
}

/// Tokens handed out, by the SHA-256 of the token, so the map never holds
/// one that could be used as is. One store serves the HTTP API's bearer
/// tokens and Ratatoskr's `TOKEN` login (decision `login-tokens`).
#[derive(Default)]
pub struct Tokens {
    map: Mutex<HashMap<[u8; 32], TokenEntry>>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the hashes, only how many.
        f.debug_struct("Tokens")
            .field("held", &lock(&self.map).len())
            .finish()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every change is one insert or remove, so a panic elsewhere cannot
    // leave the map half-changed.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Tokens {
    /// A new token for `user`, whose credential's `StoredKey` is
    /// `stored_key`.
    ///
    /// # Errors
    /// When the system's random source fails.
    pub fn issue(&self, user: &str, stored_key: [u8; 32]) -> Result<String, getrandom::Error> {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw)?;
        let token = URL_SAFE_NO_PAD.encode(raw);
        let now = Instant::now();
        let mut map = lock(&self.map);
        map.retain(|_, e| e.until > now);
        let oldest = |map: &HashMap<[u8; 32], TokenEntry>, of: Option<&str>| {
            map.iter()
                .filter(|(_, e)| of.is_none_or(|u| e.user == u))
                .min_by_key(|(_, e)| e.until)
                .map(|(k, _)| *k)
        };
        let held = map.values().filter(|e| e.user == user).count();
        if held >= MAX_TOKENS_PER_USER {
            if let Some(k) = oldest(&map, Some(user)) {
                map.remove(&k);
            }
        }
        if map.len() >= MAX_TOKENS {
            if let Some(k) = oldest(&map, None) {
                map.remove(&k);
            }
        }
        map.insert(
            digest(&token),
            TokenEntry {
                user: user.to_owned(),
                stored_key,
                until: now + TOKEN_LIFETIME,
            },
        );
        Ok(token)
    }

    /// The user a token belongs to, while it is valid and the user's
    /// credential is still the one it was made with.
    /// `current` gives a user's `StoredKey` now.
    pub fn user(
        &self,
        token: &str,
        current: impl FnOnce(&str) -> Option<[u8; 32]>,
    ) -> Option<String> {
        let key = digest(token);
        let mut map = lock(&self.map);
        let entry = map.get(&key)?;
        if entry.until > Instant::now() && current(&entry.user) == Some(entry.stored_key) {
            return Some(entry.user.clone());
        }
        map.remove(&key);
        None
    }

    /// Ends a token; `false` if it was not valid.
    pub fn revoke(&self, token: &str) -> bool {
        lock(&self.map).remove(&digest(token)).is_some()
    }
}

fn digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

struct Failures {
    count: u32,
    last: Instant,
    blocked_until: Instant,
}

/// Limits on password checks: how many run at once, and a growing wait
/// for an address after repeated failures.
///
/// One `Logins` can serve the HTTP API and Ratatoskr's SCRAM logins
/// together ([`crate::Api::with_logins`]), so that failures on either
/// count for both (security report M3). IPv6 addresses count by their
/// `/64` network, which one host usually holds whole.
pub struct Logins {
    checks: Semaphore,
    failures: Mutex<HashMap<IpAddr, Failures>>,
}

impl std::fmt::Debug for Logins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Logins")
            .field("tracked", &lock(&self.failures).len())
            .finish_non_exhaustive()
    }
}

/// The address failures are counted under: an IPv4 address as is (also
/// when written as an IPv6-mapped one), an IPv6 address by its `/64`.
#[must_use]
pub fn address_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let bits = u128::from(v6) & !((1u128 << 64) - 1);
            IpAddr::V6(std::net::Ipv6Addr::from(bits))
        }
        v4 => v4,
    }
}

impl Default for Logins {
    fn default() -> Self {
        Self {
            checks: Semaphore::new(CONCURRENT_CHECKS),
            failures: Mutex::default(),
        }
    }
}

impl Logins {
    /// How long `ip` must still wait before its next login.
    #[must_use]
    pub fn blocked(&self, ip: IpAddr) -> Option<Duration> {
        let ip = address_key(ip);
        let now = Instant::now();
        let map = lock(&self.failures);
        let f = map.get(&ip)?;
        (f.blocked_until > now).then(|| f.blocked_until - now)
    }

    /// Counts a failed login from `ip`. Returns the wait it now has before
    /// its next login, if any: none for the first [`FREE_FAILURES`] - 1
    /// failures within 15 minutes, then 1 s, doubling with each further
    /// failure up to a minute.
    pub fn failed(&self, ip: IpAddr) -> Option<Duration> {
        let ip = address_key(ip);
        let now = Instant::now();
        let mut map = lock(&self.failures);
        if map.len() >= MAX_TRACKED && !map.contains_key(&ip) {
            map.retain(|_, f| now.duration_since(f.last) < FAILURE_MEMORY);
            if map.len() >= MAX_TRACKED {
                let oldest = map.iter().min_by_key(|(_, f)| f.last).map(|(k, _)| *k);
                if let Some(k) = oldest {
                    map.remove(&k);
                }
            }
        }
        let f = map.entry(ip).or_insert(Failures {
            count: 0,
            last: now,
            blocked_until: now,
        });
        if now.duration_since(f.last) >= FAILURE_MEMORY {
            f.count = 0;
        }
        f.count = f.count.saturating_add(1);
        f.last = now;
        if f.count >= FREE_FAILURES {
            let doublings = (f.count - FREE_FAILURES).min(6);
            let wait = Duration::from_secs(1 << doublings).min(MAX_BACKOFF);
            f.blocked_until = now + wait;
            return Some(wait);
        }
        None
    }

    /// Forgets the failures of `ip` after a successful login.
    pub fn succeeded(&self, ip: IpAddr) {
        lock(&self.failures).remove(&address_key(ip));
    }
}

/// The authenticated caller of a request.
#[derive(Debug, Clone)]
pub struct Caller {
    /// The user name.
    pub user: String,
    /// The bearer token the request used, if any.
    pub token: Option<String>,
    /// Where the request log's record of the request is noted, if it is
    /// recorded.
    pub(crate) note: Option<crate::log::Note>,
}

impl Caller {
    /// Notes, for the request log, the database and path the request
    /// named, where its URL does not say them.
    pub(crate) fn note(&self) -> Option<&crate::log::Note> {
        self.note.as_ref()
    }
}

const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");

impl FromRequestParts<Arc<Api>> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, api: &Arc<Api>) -> Result<Self, ApiError> {
        let note = crate::log::Note::of(&parts.extensions).cloned();
        // A browser that has cached Basic credentials sends them on
        // requests other sites make too (cross-site request forgery).
        // Browsers mark such requests; nothing else needs to send them.
        if parts
            .headers
            .get(SEC_FETCH_SITE)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"cross-site"))
        {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "urdr:HTTP0005",
                "cross-site requests are refused",
            ));
        }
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
                .user(value, |u| stored_key(&api.access, u))
                .ok_or_else(|| ApiError::unauthorized("the token is not valid or has expired"))?;
            if let Some(n) = &note {
                n.user(&user);
            }
            return Ok(Caller {
                user,
                token: Some(value.to_owned()),
                note,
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
        // The name given, also if the login fails, as a Ratatoskr login
        // is logged.
        if let Some(n) = &note {
            n.user(&user);
        }
        let peer = parts.extensions.get::<Peer>().map(|p| p.0);
        if let Some(wait) = peer.and_then(|ip| api.logins.blocked(ip)) {
            return Err(ApiError::too_many_requests(
                "urdr:HTTP0006",
                "too many failed logins from this address; try again later",
                wait,
            ));
        }
        let permit = tokio::time::timeout(CHECK_WAIT, api.logins.checks.acquire())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| {
                ApiError::too_many_requests(
                    "urdr:HTTP0007",
                    "too many logins at once; use a token for repeated requests",
                    Duration::from_secs(1),
                )
            })?;
        let access = Arc::clone(&api.access);
        let fake_key = Arc::clone(&api.fake_key);
        // PBKDF2 takes milliseconds of CPU: off the async threads.
        let checked = tokio::task::spawn_blocking(move || {
            check_password(&access, &fake_key, &user, &password).then_some(user)
        })
        .await
        .map_err(|_| ApiError::internal("password check failed"))?;
        drop(permit);
        match checked {
            Some(user) => {
                if let Some(ip) = peer {
                    api.logins.succeeded(ip);
                }
                Ok(Caller {
                    user,
                    token: None,
                    note,
                })
            }
            None => {
                if let Some(ip) = peer {
                    let _ = api.logins.failed(ip);
                }
                Err(ApiError::unauthorized("wrong user name or password"))
            }
        }
    }
}

/// The `StoredKey` of `user`'s current credential.
pub(crate) fn stored_key(access: &AccessControl, user: &str) -> Option<[u8; 32]> {
    access.credential(user).map(|c| *c.stored_key())
}

fn check_password(access: &AccessControl, fake_key: &[u8], user: &str, password: &str) -> bool {
    verify_password(access.credential(user).as_ref(), user, password, fake_key)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const KEY: [u8; 32] = [7; 32];

    #[test]
    fn tokens() {
        let t = Tokens::default();
        let a = t.issue("alice", KEY).unwrap();
        let b = t.issue("bob", KEY).unwrap();
        let same = |_: &str| Some(KEY);
        assert_ne!(a, b);
        assert_eq!(t.user(&a, same).as_deref(), Some("alice"));
        assert_eq!(t.user(&b, same).as_deref(), Some("bob"));
        assert_eq!(t.user("nonsense", same), None);
        assert!(t.revoke(&a));
        assert!(!t.revoke(&a));
        assert_eq!(t.user(&a, same), None);
        // Expired tokens are refused and forgotten.
        lock(&t.map).get_mut(&digest(&b)).unwrap().until = Instant::now();
        assert_eq!(t.user(&b, same), None);
        assert!(lock(&t.map).is_empty());
    }

    #[test]
    fn tokens_end_with_the_credential() {
        let t = Tokens::default();
        let a = t.issue("alice", KEY).unwrap();
        // A new password, or a dropped user, ends the token for good.
        assert_eq!(t.user(&a, |_| Some([8; 32])), None);
        assert_eq!(t.user(&a, |_| Some(KEY)), None);
        let b = t.issue("bob", KEY).unwrap();
        assert_eq!(t.user(&b, |_| None), None);
    }

    #[test]
    fn tokens_per_user_are_capped() {
        let t = Tokens::default();
        let bob = t.issue("bob", KEY).unwrap();
        let first = t.issue("alice", KEY).unwrap();
        let mut last = String::new();
        for _ in 0..MAX_TOKENS_PER_USER {
            last = t.issue("alice", KEY).unwrap();
        }
        let same = |_: &str| Some(KEY);
        assert_eq!(t.user(&first, same), None, "alice's oldest goes");
        assert_eq!(t.user(&last, same).as_deref(), Some("alice"));
        assert_eq!(t.user(&bob, same).as_deref(), Some("bob"));
        assert_eq!(lock(&t.map).len(), MAX_TOKENS_PER_USER + 1);
    }

    #[test]
    fn failures_back_off() {
        let l = Logins::default();
        let ip: IpAddr = "192.0.2.1".parse().unwrap();
        let other: IpAddr = "192.0.2.2".parse().unwrap();
        for _ in 1..FREE_FAILURES {
            let _ = l.failed(ip);
            assert_eq!(l.blocked(ip), None);
        }
        let _ = l.failed(ip);
        let wait = l.blocked(ip).unwrap();
        assert!(wait <= Duration::from_secs(1) && wait > Duration::ZERO);
        let _ = l.failed(ip);
        assert!(l.blocked(ip).unwrap() > Duration::from_secs(1));
        for _ in 0..20 {
            let _ = l.failed(ip);
        }
        assert!(l.blocked(ip).unwrap() <= MAX_BACKOFF);
        assert_eq!(l.blocked(other), None);
        l.succeeded(ip);
        assert_eq!(l.blocked(ip), None);
    }

    #[test]
    fn failures_report_the_wait() {
        let l = Logins::default();
        let ip: IpAddr = "192.0.2.1".parse().unwrap();
        for _ in 1..FREE_FAILURES {
            assert_eq!(l.failed(ip), None);
        }
        assert_eq!(l.failed(ip), Some(Duration::from_secs(1)));
        assert_eq!(l.failed(ip), Some(Duration::from_secs(2)));
    }

    #[test]
    fn ipv6_counts_by_network() {
        let l = Logins::default();
        let a: IpAddr = "2001:db8:1:2::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:ffff::9".parse().unwrap();
        let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        for _ in 0..FREE_FAILURES {
            let _ = l.failed(a);
        }
        assert!(l.blocked(b).is_some(), "same /64");
        assert_eq!(l.blocked(other), None, "another /64");
        let mapped: IpAddr = "::ffff:192.0.2.7".parse().unwrap();
        let v4: IpAddr = "192.0.2.7".parse().unwrap();
        assert_eq!(address_key(mapped), v4);
    }
}
