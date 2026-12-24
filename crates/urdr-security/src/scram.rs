//! SCRAM-SHA-256 and SCRAM-SHA-256-PLUS authentication (RFC 5802, RFC 7677).
//!
//! SCRAM is a challenge-response login: the password never crosses the
//! wire, and the server never stores it. The server keeps only a
//! [`ScramCredential`] (a salt, an iteration count and two keys derived
//! from the password). Each side proves to the other that it knows the
//! secret, so a client also detects a server that only pretends to be the
//! real one.
//!
//! The `-PLUS` variant adds *channel binding* (RFC 9266, `tls-exporter`):
//! both sides mix a value derived from the TLS session into the proof, so a
//! man in the middle that terminates TLS itself cannot relay the login.
//!
//! The exchange is three messages long:
//!
//! 1. client-first: `n,,n=user,r=<client nonce>`
//! 2. server-first: `r=<client nonce><server nonce>,s=<salt>,i=<iterations>`
//! 3. client-final: `c=<binding>,r=<nonce>,p=<proof>`, answered by
//!    server-final: `v=<server signature>`
//!
//! [`ScramServer`] runs the server side and [`ScramClient`] the client
//! side. Neither does any I/O; callers move the bytes.
//!
//! Passwords are used as their UTF-8 bytes. SASLprep normalization
//! (RFC 4013) is not applied yet, so a non-ASCII password must be typed in
//! the same Unicode normalization form every time.

use std::collections::BTreeSet;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use hmac::{KeyInit as _, Mac as _};
use sha2::{Digest as _, Sha256};

type HmacSha256 = hmac::Hmac<Sha256>;

/// Mechanism name without channel binding.
pub const SCRAM_SHA_256: &str = "SCRAM-SHA-256";
/// Mechanism name with `tls-exporter` channel binding.
pub const SCRAM_SHA_256_PLUS: &str = "SCRAM-SHA-256-PLUS";
/// The only channel binding type supported.
pub const TLS_EXPORTER: &str = "tls-exporter";
/// Label for the TLS exporter that produces channel binding data (RFC 9266).
pub const TLS_EXPORTER_LABEL: &[u8] = b"EXPORTER-Channel-Binding";
/// Length of the TLS exporter output used for channel binding.
pub const TLS_EXPORTER_LEN: usize = 32;

/// Default PBKDF2 iteration count for new credentials.
pub const DEFAULT_ITERATIONS: u32 = 4096;
/// Iteration counts outside this range are refused.
const ITERATIONS_RANGE: std::ops::RangeInclusive<u32> = 4096..=10_000_000;
/// Salt length for new credentials, in bytes.
const SALT_LEN: usize = 16;
/// Length of the random part of a nonce, in bytes before encoding.
const NONCE_LEN: usize = 18;

/// Why a SCRAM exchange failed.
///
/// [`ScramError::AuthenticationFailed`] is returned for both an unknown
/// user and a wrong password, so a caller cannot tell them apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScramError {
    /// A message did not follow the SCRAM grammar.
    Malformed(&'static str),
    /// The client asked for something this server does not support, such as
    /// an unknown channel binding type or a mandatory extension.
    Unsupported(&'static str),
    /// The channel binding in the exchange does not match the mechanism or
    /// the TLS session, which can mean a downgrade or relay attack.
    ChannelBinding,
    /// Unknown user or wrong password.
    AuthenticationFailed,
    /// The server's signature did not verify (client side): the server does
    /// not know the credential.
    ServerSignature,
    /// The server reported an error in its final message.
    ServerError(String),
    /// A stored credential string could not be parsed.
    BadCredential,
    /// The operating system's random number generator failed.
    Random,
}

impl fmt::Display for ScramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScramError::Malformed(what) => write!(f, "malformed SCRAM message: {what}"),
            ScramError::Unsupported(what) => write!(f, "unsupported SCRAM option: {what}"),
            ScramError::ChannelBinding => f.write_str("SCRAM channel binding mismatch"),
            ScramError::AuthenticationFailed => f.write_str("authentication failed"),
            ScramError::ServerSignature => f.write_str("server signature did not verify"),
            ScramError::ServerError(e) => write!(f, "server reported SCRAM error: {e}"),
            ScramError::BadCredential => f.write_str("stored SCRAM credential is malformed"),
            ScramError::Random => f.write_str("random number generator failed"),
        }
    }
}

impl std::error::Error for ScramError {}

/// What a server keeps for one user: never the password itself.
///
/// The text form (see [`fmt::Display`] and [`ScramCredential::parse`]) is
/// `SCRAM-SHA-256$<iterations>:<salt>$<StoredKey>:<ServerKey>`, with
/// base64 fields, the same layout PostgreSQL uses.
#[derive(Clone, PartialEq, Eq)]
pub struct ScramCredential {
    iterations: u32,
    salt: Vec<u8>,
    stored_key: [u8; 32],
    server_key: [u8; 32],
}

impl fmt::Debug for ScramCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Keys are secret-equivalent for impersonating the server; keep
        // them out of logs.
        f.debug_struct("ScramCredential")
            .field("iterations", &self.iterations)
            .finish_non_exhaustive()
    }
}

impl ScramCredential {
    /// Derives a credential from a password with a fresh random salt.
    pub fn new(password: &str, iterations: u32) -> Result<Self, ScramError> {
        let mut salt = vec![0u8; SALT_LEN];
        getrandom::fill(&mut salt).map_err(|_| ScramError::Random)?;
        Self::derive(password, &salt, iterations)
    }

    /// Derives a credential from a password and a given salt.
    pub fn derive(password: &str, salt: &[u8], iterations: u32) -> Result<Self, ScramError> {
        if !ITERATIONS_RANGE.contains(&iterations) {
            return Err(ScramError::Unsupported("iteration count out of range"));
        }
        let salted = salted_password(password.as_bytes(), salt, iterations);
        let client_key = hmac(&salted, b"Client Key");
        Ok(Self {
            iterations,
            salt: salt.to_vec(),
            stored_key: sha256(&client_key),
            server_key: hmac(&salted, b"Server Key"),
        })
    }

    /// A credential a client derived itself (protocol `ScramCredential`,
    /// decision 50). Fails with [`ScramError::BadCredential`] unless the
    /// iteration count is in the accepted range (at least 4096), the salt
    /// has 16 to 1024 bytes and both keys have 32.
    pub fn from_parts(
        iterations: u32,
        salt: &[u8],
        stored_key: &[u8],
        server_key: &[u8],
    ) -> Result<Self, ScramError> {
        if !ITERATIONS_RANGE.contains(&iterations) || !(SALT_LEN..=1024).contains(&salt.len()) {
            return Err(ScramError::BadCredential);
        }
        let key = |k: &[u8]| <[u8; 32]>::try_from(k).map_err(|_| ScramError::BadCredential);
        Ok(Self {
            iterations,
            salt: salt.to_vec(),
            stored_key: key(stored_key)?,
            server_key: key(server_key)?,
        })
    }

    /// Parses the text form written by [`fmt::Display`].
    pub fn parse(text: &str) -> Result<Self, ScramError> {
        let rest = text
            .strip_prefix("SCRAM-SHA-256$")
            .ok_or(ScramError::BadCredential)?;
        let (params, keys) = rest.split_once('$').ok_or(ScramError::BadCredential)?;
        let (iterations, salt) = params.split_once(':').ok_or(ScramError::BadCredential)?;
        let (stored, server) = keys.split_once(':').ok_or(ScramError::BadCredential)?;
        let iterations: u32 = iterations.parse().map_err(|_| ScramError::BadCredential)?;
        if !ITERATIONS_RANGE.contains(&iterations) {
            return Err(ScramError::BadCredential);
        }
        let salt = B64.decode(salt).map_err(|_| ScramError::BadCredential)?;
        Ok(Self {
            iterations,
            salt,
            stored_key: decode_key(stored)?,
            server_key: decode_key(server)?,
        })
    }

    /// The PBKDF2 iteration count.
    pub fn iterations(&self) -> u32 {
        self.iterations
    }

    pub(crate) fn shape(&self) -> Shape {
        (self.iterations, self.salt.len())
    }

    /// The salt.
    pub fn salt(&self) -> &[u8] {
        &self.salt
    }

    /// `StoredKey`: verifies a client's proof.
    pub fn stored_key(&self) -> &[u8; 32] {
        &self.stored_key
    }

    /// `ServerKey`: signs the server's final message. Whoever holds it can
    /// pose as the server to this user, so keep it out of logs.
    pub fn server_key(&self) -> &[u8; 32] {
        &self.server_key
    }
}

impl fmt::Display for ScramCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "SCRAM-SHA-256${}:{}${}:{}",
            self.iterations,
            B64.encode(&self.salt),
            B64.encode(self.stored_key),
            B64.encode(self.server_key)
        )
    }
}

fn decode_key(text: &str) -> Result<[u8; 32], ScramError> {
    B64.decode(text)
        .ok()
        .and_then(|v| <[u8; 32]>::try_from(v).ok())
        .ok_or(ScramError::BadCredential)
}

/// Channel binding of a connection, as one side of the login sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelBinding {
    /// No channel binding available (plaintext or WebSocket without access
    /// to TLS keying material).
    None,
    /// The 32-byte `tls-exporter` value of the connection's TLS session.
    TlsExporter(Vec<u8>),
    /// Only for a client: it could bind, but the server did not offer
    /// [`SCRAM_SHA_256_PLUS`]. It says so, and a server that did offer it
    /// then knows that somebody in between took it off the list.
    NotOffered,
}

/// Server side of one SCRAM exchange, waiting for the client-final message.
///
/// Start with [`ScramServer::start`], send the returned server-first
/// message, then pass the client-final message to [`ScramServer::finish`].
#[derive(Debug)]
pub struct ScramServer {
    user: String,
    credential: ScramCredential,
    known_user: bool,
    gs2_header: String,
    cbind_data: Vec<u8>,
    nonce: String,
    client_first_bare: String,
    server_first: String,
}

impl ScramServer {
    /// Handles the client-first message.
    ///
    /// `mechanism` is the one the client chose ([`SCRAM_SHA_256`] or
    /// [`SCRAM_SHA_256_PLUS`]); `binding` is what this connection can
    /// offer, and `plus_offered` says whether the server advertised the
    /// `-PLUS` mechanism (a client that could bind but believes the server
    /// cannot is then detected as a downgrade). `lookup` returns what to
    /// check the user against. For a user who does not exist that is a fake
    /// credential, so the exchange fails only at the end and the answer
    /// does not reveal whether the user exists.
    ///
    /// Returns the state and the server-first message to send.
    pub fn start(
        mechanism: &str,
        client_first: &[u8],
        binding: &ChannelBinding,
        plus_offered: bool,
        lookup: impl FnOnce(&str) -> LoginCredential,
    ) -> Result<(Self, Vec<u8>), ScramError> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| ScramError::Random)?;
        Self::start_with_nonce(
            mechanism,
            client_first,
            binding,
            plus_offered,
            &B64.encode(nonce),
            lookup,
        )
    }

    /// Like [`ScramServer::start`] with a chosen server nonce, for test
    /// vectors. The nonce must be printable ASCII without commas.
    pub fn start_with_nonce(
        mechanism: &str,
        client_first: &[u8],
        binding: &ChannelBinding,
        plus_offered: bool,
        server_nonce: &str,
        lookup: impl FnOnce(&str) -> LoginCredential,
    ) -> Result<(Self, Vec<u8>), ScramError> {
        let plus = match mechanism {
            SCRAM_SHA_256 => false,
            SCRAM_SHA_256_PLUS => true,
            _ => return Err(ScramError::Unsupported("mechanism")),
        };
        if !is_nonce(server_nonce) {
            return Err(ScramError::Malformed("server nonce"));
        }
        let text = std::str::from_utf8(client_first).map_err(|_| ScramError::Malformed("utf-8"))?;
        let (gs2_header, bare) = split_gs2_header(text)?;
        let cbind_flag = gs2_header.split(',').next().unwrap_or_default();

        let cbind_data = match (cbind_flag, plus, binding) {
            ("n", false, _) => Vec::new(),
            // The client could bind but thinks we cannot. If we offered
            // -PLUS, someone stripped it from the mechanism list.
            ("y", false, _) if plus_offered => return Err(ScramError::ChannelBinding),
            ("y", false, _) => Vec::new(),
            ("p=tls-exporter", true, ChannelBinding::TlsExporter(data)) => data.clone(),
            (flag, _, _) if flag.starts_with("p=") && flag != "p=tls-exporter" => {
                return Err(ScramError::Unsupported("channel binding type"));
            }
            _ => return Err(ScramError::ChannelBinding),
        };

        let mut attrs = bare.split(',');
        let user = match attrs.next() {
            Some(a) if a.starts_with("m=") => return Err(ScramError::Unsupported("extension m")),
            Some(a) => decode_saslname(a.strip_prefix("n=").ok_or(ScramError::Malformed("n="))?)?,
            None => return Err(ScramError::Malformed("empty")),
        };
        let client_nonce = attrs
            .next()
            .and_then(|a| a.strip_prefix("r="))
            .ok_or(ScramError::Malformed("r="))?;
        if !is_nonce(client_nonce) {
            return Err(ScramError::Malformed("client nonce"));
        }

        let LoginCredential { credential, known } = lookup(&user);
        let nonce = format!("{client_nonce}{server_nonce}");
        let server_first = format!(
            "r={nonce},s={},i={}",
            B64.encode(&credential.salt),
            credential.iterations
        );
        let state = Self {
            user,
            credential,
            known_user: known,
            gs2_header: gs2_header.to_owned(),
            cbind_data,
            nonce,
            client_first_bare: bare.to_owned(),
            server_first: server_first.clone(),
        };
        Ok((state, server_first.into_bytes()))
    }

    /// The user name the client asked to log in as.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// Handles the client-final message. On success returns the server-final
    /// message, which the server sends (in `Ready.final_data`).
    pub fn finish(self, client_final: &[u8]) -> Result<Vec<u8>, ScramError> {
        let text = std::str::from_utf8(client_final).map_err(|_| ScramError::Malformed("utf-8"))?;
        let (without_proof, proof) = text.rsplit_once(",p=").ok_or(ScramError::Malformed("p="))?;
        let mut attrs = without_proof.split(',');
        let binding = attrs
            .next()
            .and_then(|a| a.strip_prefix("c="))
            .ok_or(ScramError::Malformed("c="))?;
        let nonce = attrs
            .next()
            .and_then(|a| a.strip_prefix("r="))
            .ok_or(ScramError::Malformed("r="))?;

        let mut expected_binding = self.gs2_header.clone().into_bytes();
        expected_binding.extend_from_slice(&self.cbind_data);
        let binding = B64
            .decode(binding)
            .map_err(|_| ScramError::Malformed("c="))?;
        if !constant_time_eq(&binding, &expected_binding) {
            return Err(ScramError::ChannelBinding);
        }
        if nonce != self.nonce {
            return Err(ScramError::Malformed("nonce mismatch"));
        }
        let proof = B64.decode(proof).map_err(|_| ScramError::Malformed("p="))?;
        if proof.len() != 32 {
            return Err(ScramError::AuthenticationFailed);
        }

        let auth_message = format!(
            "{},{},{}",
            self.client_first_bare, self.server_first, without_proof
        );
        let client_signature = hmac(&self.credential.stored_key, auth_message.as_bytes());
        let mut client_key = [0u8; 32];
        for (k, (p, s)) in client_key
            .iter_mut()
            .zip(proof.iter().zip(client_signature.iter()))
        {
            *k = p ^ s;
        }
        let matches = constant_time_eq(&sha256(&client_key), &self.credential.stored_key);
        if !(matches && self.known_user) {
            return Err(ScramError::AuthenticationFailed);
        }
        let server_signature = hmac(&self.credential.server_key, auth_message.as_bytes());
        Ok(format!("v={}", B64.encode(server_signature)).into_bytes())
    }
}

/// Client side of one SCRAM exchange.
///
/// Used by the server's tests and by Rust clients such as the shell.
#[derive(Debug)]
pub struct ScramClient {
    password: String,
    gs2_header: String,
    cbind_data: Vec<u8>,
    client_nonce: String,
    client_first_bare: String,
}

impl ScramClient {
    /// Starts an exchange; returns the state and the client-first message.
    ///
    /// With [`ChannelBinding::TlsExporter`] the client uses
    /// [`SCRAM_SHA_256_PLUS`]; with [`ChannelBinding::None`] it uses
    /// [`SCRAM_SHA_256`] and says it does not support binding, and with
    /// [`ChannelBinding::NotOffered`] that it does but was not offered it.
    pub fn start(
        user: &str,
        password: &str,
        binding: ChannelBinding,
    ) -> Result<(Self, Vec<u8>), ScramError> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| ScramError::Random)?;
        Ok(Self::start_with_nonce(
            user,
            password,
            binding,
            &B64.encode(nonce),
        ))
    }

    /// Like [`ScramClient::start`] with a chosen nonce, for test vectors.
    pub fn start_with_nonce(
        user: &str,
        password: &str,
        binding: ChannelBinding,
        nonce: &str,
    ) -> (Self, Vec<u8>) {
        let (gs2_header, cbind_data) = match binding {
            ChannelBinding::None => ("n,,".to_owned(), Vec::new()),
            ChannelBinding::NotOffered => ("y,,".to_owned(), Vec::new()),
            ChannelBinding::TlsExporter(data) => ("p=tls-exporter,,".to_owned(), data),
        };
        let bare = format!("n={},r={nonce}", encode_saslname(user));
        let first = format!("{gs2_header}{bare}").into_bytes();
        let state = Self {
            password: password.to_owned(),
            gs2_header,
            cbind_data,
            client_nonce: nonce.to_owned(),
            client_first_bare: bare,
        };
        (state, first)
    }

    /// The mechanism name this client uses.
    pub fn mechanism(&self) -> &'static str {
        if self.cbind_data.is_empty() {
            SCRAM_SHA_256
        } else {
            SCRAM_SHA_256_PLUS
        }
    }

    /// Handles server-first; returns the verifier for server-final and the
    /// client-final message to send.
    pub fn respond(self, server_first: &[u8]) -> Result<(ScramVerifier, Vec<u8>), ScramError> {
        let text = std::str::from_utf8(server_first).map_err(|_| ScramError::Malformed("utf-8"))?;
        let mut attrs = text.split(',');
        let nonce = attrs
            .next()
            .and_then(|a| a.strip_prefix("r="))
            .ok_or(ScramError::Malformed("r="))?;
        let salt = attrs
            .next()
            .and_then(|a| a.strip_prefix("s="))
            .ok_or(ScramError::Malformed("s="))?;
        let iterations: u32 = attrs
            .next()
            .and_then(|a| a.strip_prefix("i="))
            .and_then(|i| i.parse().ok())
            .ok_or(ScramError::Malformed("i="))?;
        if !nonce.starts_with(&self.client_nonce) || nonce.len() == self.client_nonce.len() {
            return Err(ScramError::Malformed("server nonce"));
        }
        if !ITERATIONS_RANGE.contains(&iterations) {
            return Err(ScramError::Unsupported("iteration count out of range"));
        }
        let salt = B64.decode(salt).map_err(|_| ScramError::Malformed("s="))?;

        let mut binding = self.gs2_header.into_bytes();
        binding.extend_from_slice(&self.cbind_data);
        let without_proof = format!("c={},r={nonce}", B64.encode(binding));
        let auth_message = format!("{},{text},{without_proof}", self.client_first_bare);

        let salted = salted_password(self.password.as_bytes(), &salt, iterations);
        let client_key = hmac(&salted, b"Client Key");
        let stored_key = sha256(&client_key);
        let client_signature = hmac(&stored_key, auth_message.as_bytes());
        let proof: Vec<u8> = client_key
            .iter()
            .zip(client_signature.iter())
            .map(|(k, s)| k ^ s)
            .collect();
        let server_key = hmac(&salted, b"Server Key");
        let verifier = ScramVerifier {
            expected: hmac(&server_key, auth_message.as_bytes()),
        };
        let final_message = format!("{without_proof},p={}", B64.encode(proof)).into_bytes();
        Ok((verifier, final_message))
    }
}

/// Checks the server-final message on the client side.
#[derive(Debug)]
pub struct ScramVerifier {
    expected: [u8; 32],
}

impl ScramVerifier {
    /// Verifies server-final. The client must not trust the connection
    /// until this succeeds.
    pub fn verify(self, server_final: &[u8]) -> Result<(), ScramError> {
        let text = std::str::from_utf8(server_final).map_err(|_| ScramError::Malformed("utf-8"))?;
        if let Some(e) = text.strip_prefix("e=") {
            return Err(ScramError::ServerError(e.to_owned()));
        }
        let signature = text
            .strip_prefix("v=")
            .and_then(|v| B64.decode(v).ok())
            .ok_or(ScramError::Malformed("v="))?;
        if constant_time_eq(&signature, &self.expected) {
            Ok(())
        } else {
            Err(ScramError::ServerSignature)
        }
    }
}

/// Splits `gs2-header` (`cbind-flag "," [authzid] ","`) from the rest.
fn split_gs2_header(text: &str) -> Result<(&str, &str), ScramError> {
    let first = text.find(',').ok_or(ScramError::Malformed("gs2 header"))?;
    let flag = &text[..first];
    if !(flag == "n" || flag == "y" || flag.starts_with("p=")) {
        return Err(ScramError::Malformed("gs2 cbind flag"));
    }
    let rest = &text[first + 1..];
    let second = rest.find(',').ok_or(ScramError::Malformed("gs2 header"))?;
    if !rest[..second].is_empty() {
        // An authorization identity different from the login user is not
        // supported.
        return Err(ScramError::Unsupported("authzid"));
    }
    let split = first + 1 + second + 1;
    Ok((&text[..split], &text[split..]))
}

fn decode_saslname(name: &str) -> Result<String, ScramError> {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(pos) = rest.find('=') {
        out.push_str(&rest[..pos]);
        let code = rest.get(pos + 1..pos + 3);
        match code {
            Some("2C") => out.push(','),
            Some("3D") => out.push('='),
            _ => return Err(ScramError::Malformed("user name escape")),
        }
        rest = &rest[pos + 3..];
    }
    out.push_str(rest);
    if out.is_empty() {
        return Err(ScramError::Malformed("empty user name"));
    }
    Ok(out)
}

fn encode_saslname(name: &str) -> String {
    name.replace('=', "=3D").replace(',', "=2C")
}

fn is_nonce(nonce: &str) -> bool {
    !nonce.is_empty()
        && nonce
            .bytes()
            .all(|b| (0x21..=0x7e).contains(&b) && b != b',')
}

/// Checks a password sent in clear text, as with HTTP Basic
/// authentication over TLS (decision 75), against a user's stored
/// credential.
///
/// An unknown user is checked against the same fake credential a SCRAM
/// login would use, so the answer takes as long either way and does not
/// reveal whether the user exists. The password is prepared as at a SCRAM
/// login: its UTF-8 bytes, without SASLprep.
pub fn verify_password(login: &LoginCredential, password: &str) -> bool {
    let LoginCredential { credential, known } = login;
    let salted = salted_password(password.as_bytes(), &credential.salt, credential.iterations);
    let stored_key = sha256(&hmac(&salted, b"Client Key"));
    let matches = constant_time_eq(&stored_key, &credential.stored_key);
    matches && *known
}

/// What a login shows of a credential before the password is checked: its
/// iteration count and the length of its salt.
pub(crate) type Shape = (u32, usize);

/// What a login is checked against: a user's credential, or a fake one
/// that never matches, for a name that no user has.
#[derive(Clone, Debug)]
pub struct LoginCredential {
    credential: ScramCredential,
    known: bool,
}

impl LoginCredential {
    /// The credential of a user who exists.
    pub fn known(credential: ScramCredential) -> Self {
        Self {
            credential,
            known: true,
        }
    }

    /// A fake credential for `user`, who does not exist. `key` is a server
    /// secret that keeps it the same on every attempt. It looks like one of
    /// `shapes`, those of the users who exist, or like a new user's if
    /// there are none. Which one depends on the name and the key, and
    /// changes only when a better match comes or its own goes.
    pub(crate) fn unknown(key: &[u8], user: &str, shapes: &BTreeSet<Shape>) -> Self {
        let digest = hmac(key, user.as_bytes());
        let (iterations, salt_len) = shapes
            .iter()
            .copied()
            .max_by_key(|(i, len)| hmac(&digest, format!("shape {i} {len}").as_bytes()))
            .unwrap_or((DEFAULT_ITERATIONS, SALT_LEN));
        let salt = (0u32..)
            .flat_map(|block| hmac(&digest, format!("salt {block}").as_bytes()))
            .take(salt_len)
            .collect();
        Self {
            credential: ScramCredential {
                iterations,
                salt,
                stored_key: hmac(&digest, b"stored"),
                server_key: hmac(&digest, b"server"),
            },
            known: false,
        }
    }
}

fn salted_password(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password, salt, iterations, &mut out);
    out
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    // HMAC accepts keys of any length, so construction cannot fail.
    #[allow(clippy::expect_used)]
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn clear_text_passwords() {
        let c = ScramCredential::new("pencil and paper", 4096).unwrap();
        let login = LoginCredential::known(c.clone());
        assert!(verify_password(&login, "pencil and paper"));
        assert!(!verify_password(&login, "pencil and pape"));
        assert!(!verify_password(&login, ""));
        // A credential parsed back from its text form works the same.
        let parsed = ScramCredential::parse(&c.to_string()).unwrap();
        let parsed = LoginCredential::known(parsed);
        assert!(verify_password(&parsed, "pencil and paper"));
        // Unknown users never pass, whatever the password.
        let shapes = BTreeSet::from([c.shape()]);
        for key in [&b"k"[..], b""] {
            let unknown = LoginCredential::unknown(key, "user", &shapes);
            assert!(!verify_password(&unknown, "pencil and paper"));
            assert!(!verify_password(&unknown, ""));
        }
    }

    /// A fake credential must not stand out from the real ones, or it shows
    /// which names exist.
    #[test]
    fn unknown_users_look_like_real_ones() {
        let shape = |user: &str, shapes: &[Shape]| {
            let shapes = shapes.iter().copied().collect();
            LoginCredential::unknown(b"k", user, &shapes)
                .credential
                .shape()
        };
        let names: Vec<String> = (0..200).map(|i| format!("user{i}")).collect();
        assert_eq!(shape("user", &[]), (DEFAULT_ITERATIONS, SALT_LEN));
        let (a, b, c) = ((4096, 16), (600_000, 16), (600_000, 40));
        let mut seen = BTreeSet::new();
        for name in &names {
            // The same on every attempt, and one that real users have.
            let one = shape(name, &[a, b]);
            assert_eq!(one, shape(name, &[a, b]));
            assert_eq!(shape(name, &[c]), c);
            seen.insert(one);
            // Another user's credential changes it only to that one's.
            let more = shape(name, &[a, b, c]);
            assert!(more == one || more == c);
        }
        assert_eq!(seen, BTreeSet::from([a, b]));
        // Two names do not share a salt.
        let salt = |user| {
            let fake = LoginCredential::unknown(b"k", user, &BTreeSet::from([c]));
            fake.credential.salt
        };
        assert_ne!(salt("user1"), salt("user2"));
        assert_ne!(salt("user1")[..8], salt("user1")[32..]);
    }

    // RFC 7677 section 3.
    const CLIENT_FIRST: &str = "n,,n=user,r=rOprNGfwEbeRWgbNEkqO";
    const SERVER_NONCE: &str = "%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
    const SERVER_FIRST: &str =
        "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";
    const CLIENT_FINAL: &str = "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=";
    const SERVER_FINAL: &str = "v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=";

    fn lookup(user: &str) -> LoginCredential {
        if user == "user" {
            LoginCredential::known(rfc_credential())
        } else {
            LoginCredential::unknown(b"k", user, &BTreeSet::new())
        }
    }

    fn rfc_credential() -> ScramCredential {
        let salt = B64.decode("W22ZaJ0SNY7soEsUEjb6gQ==").unwrap();
        ScramCredential::derive("pencil", &salt, 4096).unwrap()
    }

    fn server(
        mechanism: &str,
        first: &[u8],
        binding: &ChannelBinding,
        plus_offered: bool,
    ) -> Result<(ScramServer, Vec<u8>), ScramError> {
        ScramServer::start_with_nonce(
            mechanism,
            first,
            binding,
            plus_offered,
            SERVER_NONCE,
            lookup,
        )
    }

    #[test]
    fn rfc7677_server_side() {
        let (state, first) = server(
            SCRAM_SHA_256,
            CLIENT_FIRST.as_bytes(),
            &ChannelBinding::None,
            false,
        )
        .unwrap();
        assert_eq!(std::str::from_utf8(&first).unwrap(), SERVER_FIRST);
        assert_eq!(state.user(), "user");
        let last = state.finish(CLIENT_FINAL.as_bytes()).unwrap();
        assert_eq!(std::str::from_utf8(&last).unwrap(), SERVER_FINAL);
    }

    #[test]
    fn rfc7677_client_side() {
        let (client, first) = ScramClient::start_with_nonce(
            "user",
            "pencil",
            ChannelBinding::None,
            "rOprNGfwEbeRWgbNEkqO",
        );
        assert_eq!(std::str::from_utf8(&first).unwrap(), CLIENT_FIRST);
        let (verifier, last) = client.respond(SERVER_FIRST.as_bytes()).unwrap();
        assert_eq!(std::str::from_utf8(&last).unwrap(), CLIENT_FINAL);
        verifier.verify(SERVER_FINAL.as_bytes()).unwrap();
    }

    #[test]
    fn credential_text_round_trips() {
        let c = rfc_credential();
        let text = c.to_string();
        assert!(text.starts_with("SCRAM-SHA-256$4096:W22ZaJ0SNY7soEsUEjb6gQ==$"));
        assert_eq!(ScramCredential::parse(&text).unwrap(), c);
        assert_eq!(
            ScramCredential::parse("SCRAM-SHA-256$1:AA==$AA==:AA=="),
            Err(ScramError::BadCredential)
        );
        assert!(!format!("{c:?}").contains("stored_key"));
    }

    #[test]
    fn credential_from_parts() {
        let c = rfc_credential();
        let parts = |i, salt: &[u8], k: &[u8]| ScramCredential::from_parts(i, salt, k, k);
        assert_eq!(
            ScramCredential::from_parts(4096, c.salt(), c.stored_key(), c.server_key()),
            Ok(c.clone())
        );
        let bad = Err(ScramError::BadCredential);
        assert_eq!(parts(4095, c.salt(), c.stored_key()), bad);
        assert_eq!(parts(4096, &[0; 15], c.stored_key()), bad);
        assert_eq!(parts(4096, &[0; 1025], c.stored_key()), bad);
        assert_eq!(parts(4096, c.salt(), &[0; 31]), bad);
    }

    fn run(
        user: &str,
        password: &str,
        client_binding: ChannelBinding,
        server_binding: &ChannelBinding,
        plus_offered: bool,
    ) -> Result<(), ScramError> {
        let (client, first) = ScramClient::start(user, password, client_binding)?;
        let (state, server_first) = ScramServer::start(
            client.mechanism(),
            &first,
            server_binding,
            plus_offered,
            lookup,
        )?;
        let (verifier, last) = client.respond(&server_first)?;
        let server_final = state.finish(&last)?;
        verifier.verify(&server_final)
    }

    #[test]
    fn plus_round_trip_with_matching_binding() {
        let cb = vec![7u8; TLS_EXPORTER_LEN];
        run(
            "user",
            "pencil",
            ChannelBinding::TlsExporter(cb.clone()),
            &ChannelBinding::TlsExporter(cb),
            true,
        )
        .unwrap();
    }

    #[test]
    fn plus_fails_when_tls_sessions_differ() {
        let err = run(
            "user",
            "pencil",
            ChannelBinding::TlsExporter(vec![1; 32]),
            &ChannelBinding::TlsExporter(vec![2; 32]),
            true,
        );
        assert_eq!(err, Err(ScramError::ChannelBinding));
    }

    #[test]
    fn wrong_password_and_unknown_user_look_the_same() {
        let wrong = run(
            "user",
            "pen",
            ChannelBinding::None,
            &ChannelBinding::None,
            false,
        );
        let unknown = run(
            "nobody",
            "pencil",
            ChannelBinding::None,
            &ChannelBinding::None,
            false,
        );
        assert_eq!(wrong, Err(ScramError::AuthenticationFailed));
        assert_eq!(unknown, Err(ScramError::AuthenticationFailed));
    }

    #[test]
    fn unknown_user_gets_a_stable_salt() {
        let first = |_: ()| {
            let (_, msg) = server(
                SCRAM_SHA_256,
                b"n,,n=nobody,r=abc",
                &ChannelBinding::None,
                false,
            )
            .unwrap();
            msg
        };
        assert_eq!(first(()), first(()));
    }

    #[test]
    fn downgrade_is_detected() {
        // Client supports binding ("y") but the server offered -PLUS.
        let err = server(
            SCRAM_SHA_256,
            b"y,,n=user,r=abc",
            &ChannelBinding::TlsExporter(vec![0; 32]),
            true,
        );
        assert_eq!(err.err(), Some(ScramError::ChannelBinding));
        // That is what our own client says when -PLUS was not on the list
        // it got, and only then.
        let tls = ChannelBinding::TlsExporter(vec![7; TLS_EXPORTER_LEN]);
        let no = ChannelBinding::None;
        let login = |client, server, offered| run("user", "pencil", client, server, offered);
        assert_eq!(
            login(ChannelBinding::NotOffered, &tls, true),
            Err(ScramError::ChannelBinding)
        );
        login(ChannelBinding::NotOffered, &no, false).unwrap();
        login(ChannelBinding::None, &tls, true).unwrap();
        // -PLUS without a binding flag.
        let err = server(
            SCRAM_SHA_256_PLUS,
            b"n,,n=user,r=abc",
            &ChannelBinding::TlsExporter(vec![0; 32]),
            true,
        );
        assert_eq!(err.err(), Some(ScramError::ChannelBinding));
        // Unknown binding type.
        let err = server(
            SCRAM_SHA_256_PLUS,
            b"p=tls-unique,,n=user,r=abc",
            &ChannelBinding::TlsExporter(vec![0; 32]),
            true,
        );
        assert_eq!(
            err.err(),
            Some(ScramError::Unsupported("channel binding type"))
        );
    }

    #[test]
    fn malformed_messages_are_errors_not_panics() {
        for msg in [
            &b""[..],
            b"n",
            b"n,",
            b"x,,n=user,r=a",
            b"n,a=admin,n=user,r=a",
            b"n,,m=ext,n=user,r=a",
            b"n,,n=,r=a",
            b"n,,n=us=ZZer,r=a",
            b"n,,n=user",
            b"n,,n=user,r=",
            b"\xff\xfe",
        ] {
            assert!(
                server(SCRAM_SHA_256, msg, &ChannelBinding::None, false).is_err(),
                "{msg:?}"
            );
        }
        let (state, _) = server(
            SCRAM_SHA_256,
            CLIENT_FIRST.as_bytes(),
            &ChannelBinding::None,
            false,
        )
        .unwrap();
        assert!(state.finish(b"c=biws,r=x,p=AAAA").is_err());
    }

    #[test]
    fn user_names_with_commas_and_equals_signs() {
        assert_eq!(encode_saslname("a,b=c"), "a=2Cb=3Dc");
        assert_eq!(decode_saslname("a=2Cb=3Dc").unwrap(), "a,b=c");
    }
}
