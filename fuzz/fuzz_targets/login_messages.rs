//! Fuzzes what a client can send before it has logged in: the bodies of
//! `Hello`, `AuthStart` and `AuthResponse`, and the SCRAM client-first and
//! client-final messages they carry. Anyone who can reach the port reaches
//! this code, so whatever the bytes, it must return a value or an error,
//! never panic.
//!
//! The first input byte picks the mechanism, channel binding and whether
//! `-PLUS` was offered; the rest is the message body, and for SCRAM the
//! client-first message up to the first zero byte and the client-final
//! message after it.
#![no_main]

use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use urdr_protocol::Message;
use urdr_protocol::v1::FrameType;
use urdr_security::scram::{
    ChannelBinding, SCRAM_SHA_256, SCRAM_SHA_256_PLUS, ScramCredential, ScramServer,
};

fn credential() -> &'static ScramCredential {
    static CREDENTIAL: OnceLock<ScramCredential> = OnceLock::new();
    // The fewest iterations SCRAM allows, so each run stays fast.
    CREDENTIAL.get_or_init(|| ScramCredential::new("pencil", 4096).expect("a valid credential"))
}

fuzz_target!(|data: &[u8]| {
    let Some((&pick, body)) = data.split_first() else {
        return;
    };
    for ty in [FrameType::Hello, FrameType::AuthStart, FrameType::AuthResponse] {
        let _ = Message::decode_payload(ty as u8, body);
    }

    let (first, last) = match body.iter().position(|&b| b == 0) {
        Some(i) => (&body[..i], &body[i + 1..]),
        None => (body, &[][..]),
    };
    let mechanism = if pick & 1 == 0 {
        SCRAM_SHA_256
    } else {
        SCRAM_SHA_256_PLUS
    };
    let binding = if pick & 2 == 0 {
        ChannelBinding::None
    } else {
        ChannelBinding::TlsExporter(vec![7; 32])
    };
    let known_user = pick & 8 == 0;
    let started = ScramServer::start_with_nonce(
        mechanism,
        first,
        &binding,
        pick & 4 != 0,
        &[9; 32],
        "fuzzservernonce",
        |_| known_user.then(|| credential().clone()),
    );
    if let Ok((server, _server_first)) = started {
        let _ = server.finish(last);
    }
});
