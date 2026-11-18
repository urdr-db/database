//! Round-trips every message in the shared test vectors
//! (`spec/protocol/test-vectors/v1.json`). The TypeScript client runs the same
//! vectors, so both codecs must agree byte for byte.

mod support;

use urdr_protocol::{DEFAULT_MAX_FRAME_SIZE, Frame, v1};

#[test]
fn every_vector_round_trips() {
    let doc = support::load();
    let vectors = doc["vectors"].as_array().expect("vectors array");
    let mut seen = std::collections::BTreeSet::new();
    for v in vectors {
        let name = v["name"].as_str().expect("name");
        let type_name = v["type"].as_str().expect("type");
        let request_id = u32::try_from(v["requestId"].as_u64().expect("requestId"))
            .expect("requestId fits in u32");
        let expected = support::from_hex(v["frame"].as_str().expect("frame hex present"));
        let message = support::message_from_json(type_name, &v["message"]);
        seen.insert(type_name.to_owned());

        let frame = Frame::new(request_id, message);
        let encoded = frame.to_bytes(DEFAULT_MAX_FRAME_SIZE).expect("encodes");
        assert_eq!(
            support::to_hex(&encoded),
            support::to_hex(&expected),
            "{name}: encoding differs"
        );

        let (decoded, used) = Frame::decode(&expected, DEFAULT_MAX_FRAME_SIZE)
            .expect("decodes")
            .expect("whole frame");
        assert_eq!(used, expected.len(), "{name}: consumed length");
        assert_eq!(decoded, frame, "{name}: decoded frame differs");

        // The JSON mapping round-trips too.
        let json = match &decoded.message {
            urdr_protocol::Message::Execute(m) => serde_json::to_value(m),
            urdr_protocol::Message::Error(m) => serde_json::to_value(m),
            urdr_protocol::Message::ResultChunk(m) => serde_json::to_value(m),
            _ => continue,
        }
        .expect("serializes");
        assert_eq!(
            support::message_from_json(type_name, &json),
            decoded.message,
            "{name}: JSON round trip"
        );
    }

    // Every message type in the schema has at least one vector.
    for i in 1..=u8::MAX {
        if let Ok(ty) = v1::FrameType::try_from(i32::from(i)) {
            assert!(
                seen.contains(ty.as_str_name()),
                "no test vector for {}",
                ty.as_str_name()
            );
        }
    }
}
