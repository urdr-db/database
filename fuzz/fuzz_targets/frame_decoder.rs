//! Fuzzes the Ratatoskr frame decoder (P1-22): whatever bytes a client
//! sends, decoding returns frames, "need more bytes" or an error, never a
//! panic. Every frame it accepts encodes again, and decoding and encoding
//! that encoding gives the same bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;
use urdr_protocol::Frame;

/// Small, so each run stays fast; large frames take the same code path.
const MAX_PAYLOAD: u32 = 1 << 20;

fn reencode(frame: &Frame) -> Vec<u8> {
    frame
        .to_bytes(MAX_PAYLOAD)
        .expect("a decoded frame encodes again")
}

fuzz_target!(|data: &[u8]| {
    // Read frames one after another, as the server reads a stream.
    let mut rest = data;
    while let Ok(Some((frame, used))) = Frame::decode(rest, MAX_PAYLOAD) {
        assert!(used > 0 && used <= rest.len());
        rest = &rest[used..];
        let bytes = reencode(&frame);
        let (again, again_used) = Frame::decode(&bytes, MAX_PAYLOAD)
            .expect("an encoded frame decodes")
            .expect("an encoded frame is whole");
        assert_eq!(again_used, bytes.len());
        assert_eq!(reencode(&again), bytes, "encoding is not stable");
    }
});
