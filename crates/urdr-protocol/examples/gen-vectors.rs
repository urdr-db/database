//! Fills in the `frame` field of every vector in
//! `spec/protocol/test-vectors/v1.json` from its `message`.
//!
//! Run after adding or changing a vector:
//! `cargo run -p urdr-protocol --example gen-vectors`.
//! The TypeScript client checks the same bytes independently.

#[path = "../tests/support/mod.rs"]
mod support;

use urdr_protocol::{DEFAULT_MAX_FRAME_SIZE, Frame};

fn main() {
    let mut doc = support::load();
    let vectors = doc["vectors"].as_array_mut().expect("vectors array");
    let count = vectors.len();
    for v in vectors.iter_mut() {
        let message = support::message_from_json(v["type"].as_str().expect("type"), &v["message"]);
        let request_id = u32::try_from(v["requestId"].as_u64().expect("requestId"))
            .expect("requestId fits in u32");
        let bytes = Frame::new(request_id, message)
            .to_bytes(DEFAULT_MAX_FRAME_SIZE)
            .expect("encodes");
        v["frame"] = support::to_hex(&bytes).into();
    }
    let mut text = serde_json::to_string_pretty(&doc).expect("serializes");
    text.push('\n');
    std::fs::write(support::vectors_path(), text).expect("write test vectors");
    println!("wrote {count} vectors");
}
