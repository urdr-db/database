//! Property tests: the lexer never panics and its tokens tile the input in order.

use proptest::prelude::*;
use urdr_xq_syntax::{Language, Lexer, Mode, TokenKind, tokenize};

/// Strings built from XQuery-significant fragments, so that random inputs reach
/// deep into constructors, comments and string constructors.
fn query() -> impl Strategy<Value = String> {
    let fragment = prop_oneof![
        Just("<a"),
        Just("</a>"),
        Just(">"),
        Just("/>"),
        Just("{"),
        Just("}"),
        Just("{{"),
        Just("}}"),
        Just("\""),
        Just("'"),
        Just("(:"),
        Just(":)"),
        Just("(#"),
        Just("#)"),
        Just("``["),
        Just("]``"),
        Just("`{"),
        Just("}`"),
        Just("&lt;"),
        Just("&#x41;"),
        Just("&"),
        Just("<!--"),
        Just("-->"),
        Just("<?p "),
        Just("?>"),
        Just("<![CDATA["),
        Just("]]>"),
        Just("Q{u}"),
        Just("a:b"),
        Just("*"),
        Just(":"),
        Just("$x"),
        Just("1.5e"),
        Just(" "),
        Just("x"),
        Just("1"),
        Just("."),
        Just("é"),
        Just("\u{1}"),
    ];
    prop::collection::vec(fragment, 0..24).prop_map(|v| v.concat())
}

const MODES: [Mode; 7] = [
    Mode::Operand,
    Mode::Operator,
    Mode::Tag,
    Mode::ElementContent,
    Mode::AttrValue('"'),
    Mode::StringConstructor,
    Mode::PragmaContents,
];

proptest! {
    #[test]
    fn tokenize_never_panics_and_spans_are_ordered(src in query(), xquery in any::<bool>()) {
        let language = if xquery { Language::XQuery } else { Language::XPath };
        if let Ok(tokens) = tokenize(&src, language) {
            let mut end = 0u32;
            for t in &tokens {
                prop_assert!(t.span.start >= end && t.span.end as usize <= src.len());
                end = t.span.end;
            }
            prop_assert_eq!(tokens.last().map(|t| t.kind), Some(TokenKind::Eof));
        }
    }

    #[test]
    fn any_mode_sequence_terminates(src in query(), modes in prop::collection::vec(0usize..7, 1..64)) {
        let mut lexer = Lexer::new(&src, Language::XQuery);
        for i in 0..(4 * src.len() + 16) {
            let mode = MODES[modes[i % modes.len()]];
            match lexer.next_token(mode) {
                Ok(t) if t.kind == TokenKind::Eof => break,
                Ok(t) => prop_assert!(t.span.end as usize <= src.len()),
                Err(e) => {
                    prop_assert!(e.span().end as usize <= src.len());
                    break;
                }
            }
        }
    }
}
