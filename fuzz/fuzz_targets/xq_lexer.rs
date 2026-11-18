//! Fuzzes the XPath/XQuery lexer: it must never panic, stall, or return spans
//! outside the input, whatever the bytes and lexer modes.
#![no_main]

use libfuzzer_sys::fuzz_target;
use urdr_xq_syntax::{Language, Lexer, Mode, TokenKind, tokenize};

const MODES: [Mode; 8] = [
    Mode::Operand,
    Mode::Operator,
    Mode::Tag,
    Mode::ElementContent,
    Mode::AttrValue('"'),
    Mode::AttrValue('\''),
    Mode::StringConstructor,
    Mode::PragmaContents,
];

fuzz_target!(|data: &[u8]| {
    // The first byte picks lexer modes; the rest is the query.
    let Some((&seed, rest)) = data.split_first() else {
        return;
    };
    let Ok(src) = std::str::from_utf8(rest) else {
        return;
    };
    for language in [Language::XPath, Language::XQuery] {
        if let Ok(tokens) = tokenize(src, language) {
            let mut end = 0;
            for t in &tokens {
                assert!(t.span.start as usize >= end && t.span.end as usize <= src.len());
                assert!(src.is_char_boundary(t.span.start as usize));
                assert!(src.is_char_boundary(t.span.end as usize));
                end = t.span.end as usize;
            }
        }
        // Drive the lexer with arbitrary modes. Only pragma contents can be
        // empty, so the lexer must reach the end or an error in a bounded
        // number of tokens.
        let mut lexer = Lexer::new(src, language);
        let mut state = seed as usize;
        let limit = 2 * src.len() + 16;
        for step in 0.. {
            assert!(step <= limit, "lexer made no progress");
            let mode = MODES[state % MODES.len()];
            state = state.wrapping_mul(31).wrapping_add(7);
            match lexer.next_token(mode) {
                Ok(t) if t.kind == TokenKind::Eof => break,
                Ok(t) => assert!(t.span.end as usize <= src.len() && t.span.start <= t.span.end),
                Err(e) => {
                    assert!(e.span().end as usize <= src.len());
                    break;
                }
            }
        }
    }
});
