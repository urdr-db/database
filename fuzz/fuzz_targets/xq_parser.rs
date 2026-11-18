//! Fuzzes the XPath/XQuery parser: it must never panic or overflow the stack,
//! and printing a parsed query and parsing it again must succeed.
#![no_main]

use libfuzzer_sys::fuzz_target;
use urdr_xq_syntax::{Language, ParseOptions, parse, print_module};

fuzz_target!(|data: &[u8]| {
    let Ok(src) = std::str::from_utf8(data) else {
        return;
    };
    for language in [Language::XPath, Language::XQuery] {
        let options = ParseOptions {
            language,
            ..ParseOptions::default()
        };
        if let Ok(module) = parse(src, options) {
            let printed = print_module(&module, language);
            if let Err(e) = parse(&printed, options) {
                panic!("printed query does not parse: {e}\n{printed}");
            }
        }
    }
});
