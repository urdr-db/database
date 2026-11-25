//! Built-in functions on nodes, tokens and the dynamic context:
//! `fn:innermost`, `fn:outermost`, `fn:path`, `fn:generate-id`,
//! `fn:lang`, `fn:contains-token`, `fn:trace` and the context accessors.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::{Item, NodeHandle};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn eval_in(q: &str, context: Option<Item>) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let dc = DynamicContext {
        context_item: context,
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc)?;
    Ok(seq
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => urdr_xsd_types::to_string(a),
            Item::Node(n) => format!(
                "<{}>",
                n.name()
                    .map(|n| n.local_name().to_owned())
                    .unwrap_or_default()
            ),
            _ => "?".into(),
        })
        .collect::<Vec<_>>()
        .join(" "))
}

/// The result's items as strings, joined by spaces.
fn eval(q: &str) -> String {
    eval_in(q, None).unwrap_or_else(|e| panic!("{q}: {e}"))
}

/// The error code a query raises.
fn error(q: &str) -> String {
    match eval_in(q, None) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

fn doc(xml: &str) -> Item {
    let root: NodeHandle = parse_tree(xml.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    Item::Node(root)
}

const XML: &str = r#"<a xml:lang="en-GB"><b><c/></b><b x="1"/><!--n-->t</a>"#;

#[test]
fn innermost_and_outermost() {
    let d = doc(XML);
    assert_eq!(
        eval_in("innermost(//node())", Some(d.clone())).unwrap(),
        "<c> <b> <> <>"
    );
    assert_eq!(
        eval_in("outermost((//b, //c))", Some(d)).unwrap(),
        "<b> <b>"
    );
}

#[test]
fn path_names_each_step() {
    let d = doc(XML);
    assert_eq!(
        eval_in("path(//b[2]/@x)", Some(d.clone())).unwrap(),
        "/Q{}a[1]/Q{}b[2]/@x"
    );
    assert_eq!(
        eval_in("path(/a/text())", Some(d.clone())).unwrap(),
        "/Q{}a[1]/text()[1]"
    );
    assert_eq!(eval_in("path(/)", Some(d)).unwrap(), "/");
    assert_eq!(
        eval("path(<e><f/></e>/f)"),
        "Q{http://www.w3.org/2005/xpath-functions}root()/Q{}f[1]"
    );
}

#[test]
fn generate_id_is_stable_per_node() {
    let d = doc(XML);
    assert_eq!(
        eval_in("generate-id(//b[1]) eq generate-id(/a/b[1]), generate-id(//b[1]) eq generate-id(//b[2]), generate-id(())", Some(d)).unwrap(),
        "true false "
    );
}

#[test]
fn lang_matches_sublanguages() {
    let d = doc(XML);
    assert_eq!(
        eval_in(
            "lang('en', //c), lang('EN-gb', //c), lang('fr', //c), lang('en-GB-x', //c)",
            Some(d)
        )
        .unwrap(),
        "true true false false"
    );
}

#[test]
fn contains_token() {
    assert_eq!(
        eval(
            "contains-token(('a b', ' c d '), ' c'), contains-token('ab', 'a'), contains-token('a', ' ')"
        ),
        "true false false"
    );
    assert_eq!(
        eval(
            "contains-token('Red Green', 'green', 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')"
        ),
        "true"
    );
}

#[test]
fn trace_and_context_accessors() {
    assert_eq!(eval("trace((1, 2), 'label')"), "1 2");
    assert_eq!(
        eval(
            "default-collation(), default-language(), empty(available-environment-variables()), empty(environment-variable('PATH'))"
        ),
        "http://www.w3.org/2005/xpath-functions/collation/codepoint en true true"
    );
    assert_eq!(error("environment-variable(())"), "err:XPTY0004");
}

const IDS: &str = r#"<!DOCTYPE r [
<!ATTLIST e id ID #IMPLIED ref IDREF #IMPLIED refs IDREFS #IMPLIED>
]><r><e id="a"/><e id="b" ref="a"/><e refs="a b"/><x xml:id="c"/><e id="a"/></r>"#;

#[test]
fn id_and_idref_read_the_dtd() {
    let d = doc(IDS);
    assert_eq!(
        eval_in(
            "count(id('a b c')), id('b')/@id/string(), id('c') ! name(), count(id('zz'))",
            Some(d.clone())
        )
        .unwrap(),
        "3 b x 0"
    );
    assert_eq!(
        eval_in("idref('a') ! name(), count(idref('b'))", Some(d.clone())).unwrap(),
        "ref refs 1"
    );
    // Each string given to `idref` is one ID: it is not split at
    // whitespace as the strings of `id` are.
    assert_eq!(
        eval_in(
            "count(idref('a b')), count(idref(('a', 'b')))",
            Some(d.clone())
        )
        .unwrap(),
        "0 2"
    );
    assert_eq!(
        eval_in("element-with-id('a') is id('a')", Some(d)).unwrap(),
        "true"
    );
    assert_eq!(error("id('a', <e id='a'/>)"), "err:FODC0001");
}

const UCA_PRIMARY: &str = "http://www.w3.org/2013/collation/UCA?lang=en;strength=primary";

#[test]
fn substrings_under_a_uca_collation() {
    let q = |f: &str| eval(&format!("{f}, '{UCA_PRIMARY}')"));
    assert_eq!(q("contains('Le Café', 'CAFE'"), "true");
    assert_eq!(q("starts-with('Éclair', 'ecl'"), "true");
    assert_eq!(q("ends-with('naïve', 'IVE'"), "true");
    assert_eq!(q("substring-before('xx Ab yy', 'ab'"), "xx ");
    assert_eq!(q("substring-after('xx Ab yy', 'ab'"), " yy");
    assert_eq!(q("substring-after('abc', 'zz'"), "");
}

#[test]
fn deep_equal_and_collation_keys_follow_the_collation() {
    assert_eq!(
        eval(&format!(
            "deep-equal(('A', <a>B</a>), ('a', <a>b</a>), '{UCA_PRIMARY}'), deep-equal('A', 'a')"
        )),
        "true false"
    );
    assert_eq!(
        eval(&format!(
            "collation-key('A', '{UCA_PRIMARY}') eq collation-key('a', '{UCA_PRIMARY}'), collation-key('A') eq collation-key('a')"
        )),
        "true false"
    );
}

#[test]
fn relative_collation_uris_resolve_against_the_base_uri() {
    assert_eq!(
        eval(
            "declare base-uri 'http://www.w3.org/2005/xpath-functions/'; \
             declare default collation 'collation/codepoint'; \
             default-collation(), compare('a', 'b', 'collation/codepoint')"
        ),
        "http://www.w3.org/2005/xpath-functions/collation/codepoint -1"
    );
}

#[test]
fn normalize_unicode() {
    assert_eq!(
        eval(
            "string-to-codepoints(normalize-unicode('A&#x30A;')), \
             string-to-codepoints(normalize-unicode('&#xC5;', ' nfd ')), \
             normalize-unicode('&#xFB01;', 'NFKC'), \
             normalize-unicode((), 'NFC') eq ''"
        ),
        "197 65 778 fi true"
    );
    assert_eq!(error("normalize-unicode('a', 'ZZZ')"), "err:FOCH0003");
}

#[test]
fn analyze_string_nests_groups() {
    assert_eq!(
        eval("serialize(analyze-string('2026-11-21', '(\\d+)-((\\d)\\d)'))"),
        "<analyze-string-result xmlns=\"http://www.w3.org/2005/xpath-functions\">\
         <match><group nr=\"1\">2026</group>-<group nr=\"2\"><group nr=\"3\">1</group>1</group></match>\
         <non-match>-21</non-match></analyze-string-result>"
    );
    assert_eq!(eval("count(analyze-string('', 'a')/*)"), "0");
    assert_eq!(error("analyze-string('abc', 'x*')"), "err:FORX0003");
}

#[test]
fn parse_xml_and_fragments() {
    assert_eq!(eval("parse-xml('<a><b/></a>')/a/b ! name()"), "b");
    assert_eq!(error("parse-xml('<a>')"), "err:FODC0006");
    assert_eq!(
        eval(
            "let $d := parse-xml-fragment('<?xml version=\"1.0\" encoding=\"utf-8\"?>x<a/>y') return (count($d/node()), string($d))"
        ),
        "3 xy"
    );
    assert_eq!(
        error("parse-xml-fragment('<?xml version=\"1.0\"?><a/>')"),
        "err:FODC0006"
    );
    // External entities are never loaded: the reference is skipped.
    assert_eq!(
        eval(
            "parse-xml('<!DOCTYPE a [<!ENTITY e SYSTEM \"/etc/passwd\">]><a>&amp;e;</a>')/a/string()"
        ),
        ""
    );
}

#[test]
fn random_number_generator_is_deterministic() {
    assert_eq!(
        eval(
            "let $r := random-number-generator(42) \
             return ($r?number eq random-number-generator(42)?number, \
                     $r?number ge 0 and $r?number lt 1, \
                     $r?next()?number ne $r?number, \
                     sort($r?permute(1 to 10)) = 1 to 10, \
                     count($r?permute(1 to 10)), \
                     random-number-generator()?number eq random-number-generator()?number)"
        ),
        "true true true true 10 true"
    );
}
