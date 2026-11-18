//! Fuzzes the XML parser: whatever the bytes, it must return events or an
//! error without panicking, and a document it accepts must be accepted
//! again with namespace processing off.
#![no_main]

use libfuzzer_sys::fuzz_target;
use urdr_xml_parse::{Limits, ParseOptions, Parser};

fn run(data: &[u8], namespaces: bool) -> bool {
    let options = ParseOptions {
        namespaces,
        // Small limits keep each run fast.
        limits: Limits {
            max_depth: 256,
            max_entity_expansions: 1_000,
            max_expanded_bytes: 1 << 20,
            ..Limits::default()
        },
        ..ParseOptions::default()
    };
    let Ok(mut parser) = Parser::new(data, options) else {
        return false;
    };
    loop {
        match parser.next_event() {
            Ok(Some(_)) => {}
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if run(data, true) {
        assert!(run(data, false), "accepted with namespaces but not without");
    }
});
