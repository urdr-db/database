//! `urdr:unescaped-text` (decision `disable-output-escaping`): text nodes
//! the serializer writes without escaping, which keep their mark when an
//! element constructor copies them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn serialized(q: &str) -> String {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())
        .unwrap_or_else(|e| panic!("{q}: {e}"));
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    serialize(&seq, &params).unwrap()
}

#[test]
fn makes_text_written_without_escaping() {
    assert_eq!(serialized("urdr:unescaped-text('<b/>')"), "<b/>");
    assert_eq!(serialized("urdr:unescaped-text(())"), "");
    assert_eq!(
        serialized("urdr:unescaped-text('x') instance of text()"),
        "true"
    );
    // Its string value is the text itself.
    assert_eq!(
        serialized("string-length(urdr:unescaped-text('&amp;lt;'))"),
        "4"
    );
}

#[test]
fn copies_keep_the_mark() {
    assert_eq!(
        serialized("<a>{'<', urdr:unescaped-text('<b/>'), '&amp;'}</a>"),
        "<a>&lt;<b/>&amp;</a>"
    );
    assert_eq!(
        serialized("document { <a>{urdr:unescaped-text('&amp;nbsp;')}</a> }"),
        "<a>&nbsp;</a>"
    );
}
