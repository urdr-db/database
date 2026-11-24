//! FT-03: `ft:search`, `ft:score` and `ft:snippet` over nodes that no
//! index covers, searched directly.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// A small dictionary: Czech examples, one with a Latin quotation.
const DICT: &str = r#"let $d := document { <dict>
  <entry n="1"><lemma>nebe</lemma><example>Hvězdy na nebi září.</example></entry>
  <entry n="2"><lemma>země</lemma><example>Nebe a země se dotýkají na obzoru, kde nebe končí.</example></entry>
  <entry n="3"><lemma>ráj</lemma><example>Byl jako v nebi, v ráji na zemi.</example></entry>
  <entry n="4"><lemma>caelum</lemma><example xml:lang="la">Caelum et terra transibunt.</example></entry>
  <entry n="5"><lemma>pes</lemma><example>Pes štěká na <hi>ne</hi>be.</example></entry>
</dict> } return "#;

fn run(q: &str) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

fn value(q: &str) -> String {
    let q = format!("{DICT}{q}");
    run(&q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

/// The `n` of the entries whose examples `query` finds, best first.
fn found(query: &str) -> String {
    let literal = query.replace('\'', "''");
    value(&format!(
        "ft:search($d//example, '{literal}') ! string(../@n)"
    ))
}

fn error(q: &str) -> String {
    match run(&format!("{DICT}{q}")) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

#[test]
fn words_phrases_prefixes_and_operators() {
    // Accents and case are folded; a word in an inline element joins the
    // text around it.
    assert_eq!(found("NEBE"), "2 5");
    assert_eq!(found("nebi"), "1 3");
    assert_eq!(found("\"v nebi\""), "3");
    assert_eq!(found("\"nebi září\""), "1");
    assert_eq!(found("\"září nebi\""), "");
    assert_eq!(found("neb*"), "1 2 5 3");
    assert_eq!(found("nebe země"), "2");
    assert_eq!(found("nebe AND zeme"), "2");
    assert_eq!(found("nebe OR raji"), "3 2 5");
    assert_eq!(found("neb* NOT nebe"), "1 3");
    assert_eq!(found("(nebi OR nebe) NOT (pes OR obzoru)"), "1 3");
    // Latin text is read with the Latin rules: `celum` finds `Caelum`.
    assert_eq!(found("celum"), "4");
    assert_eq!(found("zadne"), "");
}

#[test]
fn hits_come_best_first_without_duplicates() {
    // Entry 2 says "nebe" twice in a longer example; entry 5 once.
    assert_eq!(found("nebe"), "2 5");
    assert_eq!(
        value("ft:search(($d//example)[5], 'nebe') ! string(../@n)"),
        "5"
    );
    assert_eq!(
        value("count(ft:search(($d//example, $d//example), 'neb*'))"),
        "4"
    );
    assert_eq!(
        value("ft:search($d//example, 'neb*', map { 'limit': 2 }) ! string(../@n)"),
        "1 2"
    );
    assert_eq!(value("ft:search((), 'nebe')"), "");
    // Units are the nodes given: whole entries find lemma and example.
    assert_eq!(value("ft:search($d//entry, 'nebe ráj') ! string(@n)"), "");
    assert_eq!(
        value("ft:search($d//entry, 'nebe OR ráj') ! string(@n)"),
        "3 2 1 5"
    );
    // Attributes are units too.
    assert_eq!(value("ft:search($d//@n, '3') ! string()"), "3");
}

#[test]
fn scores() {
    assert_eq!(
        value(
            "let $hits := ft:search($d//example, 'nebe') \
             return every $i in 1 to count($hits) - 1 satisfies \
             ft:score($hits[$i]) ge ft:score($hits[$i + 1])"
        ),
        "true"
    );
    assert_eq!(
        value("ft:search($d//example, 'nebe') ! (ft:score(.) gt 0)"),
        "true true"
    );
    assert_eq!(value("ft:score(($d//example)[1])"), "0");
    assert_eq!(value("ft:score(())"), "");
}

#[test]
fn snippets() {
    assert_eq!(
        value("ft:snippet(($d//example)[2], 'nebe')"),
        "<snippet><mark>Nebe</mark> a země se dotýkají na obzoru, kde <mark>nebe</mark> končí.</snippet>"
    );
    assert_eq!(
        value("ft:snippet(($d//example)[2], 'neb* zem*', map { 'width': 20 })"),
        "<snippet><mark>Nebe</mark> a <mark>země</mark> se…</snippet>"
    );
    assert_eq!(
        value("ft:snippet(($d//example)[2], 'obzoru', map { 'width': 30 })"),
        "<snippet>…dotýkají na <mark>obzoru</mark>, kde…</snippet>"
    );
    // No match: the start of the text.
    assert_eq!(
        value("ft:snippet(($d//example)[1], 'pes')"),
        "<snippet>Hvězdy na nebi září.</snippet>"
    );
    assert_eq!(value("ft:snippet((), 'pes')"), "");
}

#[test]
fn errors() {
    assert_eq!(error("ft:search($d//example, 'nebe AND')"), "urdr:FTQY0001");
    assert_eq!(error("ft:search($d//example, 'NOT nebe')"), "urdr:FTQY0001");
    assert_eq!(error("ft:search($d//example, '\"v nebi')"), "urdr:FTQY0001");
    assert_eq!(error("ft:search($d//example, '')"), "urdr:FTQY0001");
    assert_eq!(error("ft:search($d//example, ('a', 'b'))"), "err:XPTY0004");
    assert_eq!(error("ft:search((1, 2), 'a')"), "err:XPTY0004");
    assert_eq!(
        error("ft:search($d//example, 'a', map { 'limit': -1 })"),
        "err:FORG0001"
    );
    assert_eq!(
        error("ft:search($d//example, 'a', map { 'limit': 'x' })"),
        "err:XPTY0004"
    );
    assert_eq!(error("ft:snippet($d//example, 'a')"), "err:XPTY0004");
    assert_eq!(error("ft:score($d//example)"), "err:XPTY0004");
}

#[test]
fn the_prefix_is_predeclared_and_function_items_work() {
    assert_eq!(
        value("Q{urn:urdr:ft}search($d//example, 'celum') ! string(../@n)"),
        "4"
    );
    assert_eq!(
        value("ft:search#2($d//example, 'celum') ! string(../@n)"),
        "4"
    );
    assert_eq!(
        value("function-lookup(xs:QName('ft:search'), 2)($d//example, 'celum') ! string(../@n)"),
        "4"
    );
}

/// A folio of an edition: two pages, a column and numbered and counted
/// lines, a word broken across a line.
const FOLIO: &str = r#"let $e := document { <body>
  <pb n="47r"/>
  <p>Ite male<lb break="no"/>dicti in ignem<lb/>eternum qui paratus<lb n="9"/>est diabolo</p>
  <p>et angelis eius <cb n="b"/><lb/>Notandum quod <pb n="47v"/>homines diabolo</p>
</body> } return "#;

fn folio(q: &str) -> String {
    let q = format!("{FOLIO}{q}");
    run(&q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

#[test]
fn locations_give_page_column_and_line() {
    // FT-05: each matching word, in text order.
    assert_eq!(
        folio("ft:locate(($e//p)[1], 'maledicti OR eternum OR diabolo')"),
        concat!(
            r#"<location page="47r" word="2">maledicti</location>"#,
            // The `lb` inside "male-dicti" starts line 1.
            r#"<location page="47r" line="2" word="5">eternum</location>"#,
            r#"<location page="47r" line="9" word="9">diabolo</location>"#,
        )
    );
    // The second paragraph starts where the first left off; a column
    // restarts the line count and a page clears both.
    assert_eq!(
        folio("ft:locate(($e//p)[2], 'angelis notandum homines')"),
        concat!(
            r#"<location page="47r" line="9" word="2">angelis</location>"#,
            r#"<location page="47r" column="b" line="1" word="4">Notandum</location>"#,
            r#"<location page="47v" word="6">homines</location>"#,
        )
    );
    // A phrase locates each of its words; nothing found, nothing located.
    assert_eq!(folio("count(ft:locate(($e//p)[1], '\"in ignem\"'))"), "2");
    assert_eq!(folio("ft:locate(($e//p)[1], 'pes')"), "");
    assert_eq!(folio("ft:locate((), 'pes')"), "");
}

#[test]
fn snippets_say_where_their_first_match_is() {
    assert_eq!(
        folio("ft:snippet(($e//p)[2], 'homines', map { 'width': 20 })"),
        r#"<snippet page="47v">…Notandum quod <mark>homines</mark>…</snippet>"#
    );
    assert_eq!(
        folio("ft:snippet(($e//p)[1], 'diabolo')/@line/string()"),
        "9"
    );
    // Text without milestones gets no attributes.
    assert_eq!(
        value("ft:snippet(($d//example)[1], 'nebi')"),
        "<snippet>Hvězdy na <mark>nebi</mark> září.</snippet>"
    );
}
