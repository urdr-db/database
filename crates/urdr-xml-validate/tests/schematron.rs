//! Schematron (SA-12): reading schemas, running them, and the SVRL report.
//!
//! The XPath engine lives in layer 5, so these tests run on a stand-in
//! compiler that knows only the expressions the schemas below use, each
//! written out by hand. Tests with real XPath run in the query engine,
//! which implements the trait.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, NodeHandle, NodeKind, QName, Sequence};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::rng::{NoResources, Resolver};
use urdr_xml_validate::schematron::{
    self, CheckKind, DiagnosticReference, Entry, Options, PropertyReference,
};
use urdr_xml_validate::xpath::{
    CompiledXPath, XPathCompiler, XPathError, XPathLanguage, XPathStaticContext,
};

type Vars<'a> = &'a [(QName, Sequence)];
type Body = dyn Fn(Option<&Item>, Vars<'_>) -> Result<Sequence, XPathError> + Send + Sync;

struct Expr {
    text: String,
    body: Arc<Body>,
}

impl fmt::Debug for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Expr({})", self.text)
    }
}

impl CompiledXPath for Expr {
    fn evaluate(&self, context: Option<&Item>, vars: Vars<'_>) -> Result<Sequence, XPathError> {
        (self.body)(context, vars)
    }

    fn evaluate_boolean(&self, context: Option<&Item>, vars: Vars<'_>) -> Result<bool, XPathError> {
        let v = self.evaluate(context, vars)?;
        Ok(match v.get(0) {
            None => false,
            Some(Item::Node(_)) => true,
            Some(Item::Atomic(a)) => match a.payload() {
                urdr_xdm::Payload::Boolean(b) => *b,
                _ => a.as_str().is_some_and(|s| !s.is_empty()),
            },
            Some(_) => true,
        })
    }
}

/// A compiler that knows a fixed list of expressions.
#[derive(Default)]
struct Fake {
    exprs: HashMap<&'static str, Arc<Body>>,
    /// The languages and variable lists it was asked to compile with.
    seen: std::sync::Mutex<Vec<(String, XPathLanguage, Vec<String>)>>,
}

impl fmt::Debug for Fake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Fake")
    }
}

impl XPathCompiler for Fake {
    fn compile(
        &self,
        expr: &str,
        language: XPathLanguage,
        ctx: &XPathStaticContext,
    ) -> Result<Arc<dyn CompiledXPath>, XPathError> {
        self.seen.lock().unwrap().push((
            expr.to_owned(),
            language,
            ctx.variables
                .iter()
                .map(|q| q.local_name().to_owned())
                .collect(),
        ));
        let body = self
            .exprs
            .get(expr)
            .ok_or_else(|| XPathError::new("XPST0003", format!("unknown expression {expr}")))?;
        Ok(Arc::new(Expr {
            text: expr.to_owned(),
            body: body.clone(),
        }))
    }
}

impl Fake {
    fn with(
        mut self,
        expr: &'static str,
        body: impl Fn(Option<&Item>, Vars<'_>) -> Result<Sequence, XPathError> + Send + Sync + 'static,
    ) -> Self {
        self.exprs.insert(expr, Arc::new(body));
        self
    }
}

fn node(i: Option<&Item>) -> NodeHandle {
    match i {
        Some(Item::Node(n)) => n.clone(),
        _ => panic!("no context node"),
    }
}

fn local(n: &NodeHandle) -> String {
    n.name()
        .map(|q| q.local_name().to_owned())
        .unwrap_or_default()
}

/// Every element named `name` in the tree of `n`, in document order.
fn all_named(n: &NodeHandle, name: &str) -> Sequence {
    fn walk(n: &NodeHandle, name: &str, out: &mut Vec<Item>) {
        if n.kind() == NodeKind::Element && (name == "*" || local(n) == name) {
            out.push(Item::Node(n.clone()));
        }
        for c in n.children() {
            walk(&c, name, out);
        }
    }
    let mut out = Vec::new();
    walk(&n.root(), name, &mut out);
    Sequence::from(out)
}

fn children_named(n: &NodeHandle, name: &str) -> Sequence {
    n.children()
        .filter(|c| c.kind() == NodeKind::Element && local(c) == name)
        .map(Item::Node)
        .collect()
}

fn attribute(n: &NodeHandle, name: &str) -> Sequence {
    n.attributes()
        .filter(|a| local(a) == name)
        .map(Item::Node)
        .collect()
}

fn var(vars: Vars<'_>, name: &str) -> String {
    vars.iter()
        .rev()
        .find(|(q, _)| q.local_name() == name)
        .and_then(|(_, v)| match v.get(0) {
            Some(Item::Atomic(a)) => a.as_str().map(str::to_owned),
            Some(Item::Node(n)) => Some(n.string_value()),
            _ => None,
        })
        .unwrap()
}

fn boolean(b: bool) -> Result<Sequence, XPathError> {
    Ok(Sequence::one(AtomicValue::boolean(b)))
}

fn string(s: &str) -> Result<Sequence, XPathError> {
    Ok(Sequence::one(AtomicValue::string(s)))
}

/// The compiler for every schema in this file.
fn compiler() -> Fake {
    Fake::default()
        .with("//(chapter)", |c, _| Ok(all_named(&node(c), "chapter")))
        .with("//(book)", |c, _| Ok(all_named(&node(c), "book")))
        .with("//(*)", |c, _| Ok(all_named(&node(c), "*")))
        .with("//(@n)", |c, _| {
            let all = all_named(&node(c), "*");
            Ok(all
                .iter()
                .flat_map(|e| match e {
                    Item::Node(n) => attribute(n, "n").iter().cloned().collect::<Vec<_>>(),
                    _ => Vec::new(),
                })
                .collect())
        })
        .with("/book", |c, _| Ok(children_named(&node(c).root(), "book")))
        .with("title", |c, _| Ok(children_named(&node(c), "title")))
        .with("@n", |c, _| Ok(attribute(&node(c), "n")))
        .with("@n = 'x'", |c, _| {
            boolean(
                attribute(&node(c), "n").get(0).map(|a| match a {
                    Item::Node(n) => n.string_value(),
                    _ => String::new(),
                }) == Some("x".into()),
            )
        })
        .with(". castable as xs:integer", |c, _| {
            boolean(node(c).string_value().parse::<i64>().is_ok())
        })
        .with("'2'", |_, _| string("2"))
        .with("'9'", |_, _| string("9"))
        .with("$max", |_, v| string(&var(v, "max")))
        .with("count(chapter) <= $max", |c, v| {
            let max: usize = var(v, "max").parse().unwrap();
            boolean(children_named(&node(c), "chapter").len() <= max)
        })
        .with("true()", |_, _| boolean(true))
        .with("false()", |_, _| boolean(false))
        .with("..", |c, _| {
            Ok(node(c).parent().map(Item::Node).into_iter().collect())
        })
        .with(".", |c, _| Ok(c.cloned().into_iter().collect()))
        .with("name()", |c, _| string(&local(&node(c))))
        .with("error()", |_, _| {
            Err(XPathError::new("FOER0000", "error() was called"))
        })
}

fn doc(xml: &str, base: Option<&str>) -> NodeHandle {
    let options = ParseOptions {
        base_uri: base,
        ..ParseOptions::default()
    };
    parse_tree(xml.as_bytes(), options).unwrap().root_handle()
}

const BOOK: &str = r#"<book><chapter n="1"><title>A</title></chapter><chapter n="x"/><chapter n="3"><title>C</title></chapter></book>"#;

fn sch(body: &str) -> String {
    format!(
        r#"<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2">{body}</schema>"#
    )
}

fn run(schema: &str, phase: Option<&str>) -> schematron::Report {
    let c = compiler();
    let s = schematron::load(&doc(schema, None), &c, &NoResources).unwrap();
    schematron::validate(
        &s,
        &doc(BOOK, None),
        &Options {
            phase: phase.map(str::to_owned),
        },
    )
    .unwrap()
}

fn texts(r: &schematron::Report) -> Vec<String> {
    r.messages().map(|m| m.text.clone()).collect()
}

#[test]
fn failed_asserts_and_successful_reports_are_listed() {
    let r = run(
        &sch(r#"<title>Books</title>
            <pattern id="p">
              <rule context="chapter">
                <assert test="title">chapter <value-of select="@n"/> has no title</assert>
                <report test="@n = 'x'" role="warning" id="odd">chapter number is <emph>odd</emph></report>
              </rule>
            </pattern>"#),
        None,
    );
    assert_eq!(
        texts(&r),
        ["chapter x has no title", "chapter number is odd"]
    );
    let m: Vec<_> = r.messages().collect();
    assert_eq!(m[0].kind, CheckKind::Assert);
    assert_eq!(m[0].location, "/Q{}book[1]/Q{}chapter[2]");
    assert_eq!(m[1].kind, CheckKind::Report);
    assert_eq!(m[1].id.as_deref(), Some("odd"));
    assert_eq!(r.title.as_deref(), Some("Books"));
    assert_eq!(r.phase, "#ALL");
    // One failed assert without a role: not valid.
    assert!(!r.is_valid());
    let fired = r
        .entries
        .iter()
        .filter(|e| matches!(e, Entry::FiredRule { .. }))
        .count();
    assert_eq!(fired, 3);
}

#[test]
fn messages_with_an_advisory_role_do_not_make_a_document_invalid() {
    let r = run(
        &sch(r#"<pattern><rule context="chapter">
              <report test="@n = 'x'" role="Warning">odd number</report>
              <assert test="title" role="info">no title</assert>
              <assert test="title" role="nonfatal">TEI's advice</assert>
            </rule></pattern>"#),
        None,
    );
    assert_eq!(texts(&r), ["odd number", "no title", "TEI's advice"]);
    assert!(r.is_valid());
}

#[test]
fn only_the_first_matching_rule_of_a_pattern_applies() {
    let r = run(
        &sch(r#"<pattern>
              <rule context="chapter"><report test="true()">chapter</report></rule>
              <rule context="*"><report test="true()"><name/></report></rule>
            </pattern>"#),
        None,
    );
    assert_eq!(
        texts(&r),
        ["book", "chapter", "title", "chapter", "chapter", "title"]
    );
}

#[test]
fn absolute_contexts_and_attribute_contexts_match() {
    let r = run(
        &sch(r#"<pattern>
              <rule context="/book"><report test="true()">root</report></rule>
            </pattern>
            <pattern>
              <rule context="@n"><assert test=". castable as xs:integer"><name/> <name path="."/> is not a number</assert></rule>
            </pattern>"#),
        None,
    );
    assert_eq!(texts(&r), ["root", "n x is not a number"]);
    let bad = r.messages().nth(1).unwrap();
    assert_eq!(bad.location, "/Q{}book[1]/Q{}chapter[2]/@Q{}n");
}

#[test]
fn phases_choose_the_patterns() {
    let schema = sch(r#"
        <phase id="titles"><active pattern="t"/></phase>
        <phase id="numbers"><active pattern="n"/></phase>
        <pattern id="t"><rule context="chapter"><assert test="title">no title</assert></rule></pattern>
        <pattern id="n"><rule context="chapter"><report test="@n = 'x'">bad number</report></rule></pattern>"#);
    assert_eq!(texts(&run(&schema, Some("titles"))), ["no title"]);
    assert_eq!(texts(&run(&schema, Some("numbers"))), ["bad number"]);
    assert_eq!(texts(&run(&schema, None)), ["no title", "bad number"]);
    assert_eq!(
        texts(&run(&schema, Some("#ALL"))),
        ["no title", "bad number"]
    );

    let with_default = schema.replace(
        "queryBinding=\"xslt2\"",
        "queryBinding=\"xslt2\" defaultPhase=\"numbers\"",
    );
    let r = run(&with_default, None);
    assert_eq!(r.phase, "numbers");
    assert_eq!(texts(&r), ["bad number"]);

    let c = compiler();
    let s = schematron::load(&doc(&schema, None), &c, &NoResources).unwrap();
    assert_eq!(s.phases().collect::<Vec<_>>(), ["titles", "numbers"]);
    let e = schematron::validate(
        &s,
        &doc(BOOK, None),
        &Options {
            phase: Some("nope".into()),
        },
    )
    .unwrap_err();
    assert!(e.message.contains("no phase 'nope'"), "{e}");
}

#[test]
fn variables_are_visible_to_later_expressions() {
    let r = run(
        &sch(r#"<let name="max" value="'2'"/>
            <pattern><rule context="book">
              <assert test="count(chapter) &lt;= $max">at most <value-of select="$max"/> chapters</assert>
            </rule></pattern>"#),
        None,
    );
    assert_eq!(texts(&r), ["at most 2 chapters"]);
    let c = compiler();
    let s = sch(r#"<let name="max" value="'2'"/>
            <pattern><rule context="book"><assert test="count(chapter) &lt;= $max">x</assert></rule></pattern>"#);
    schematron::load(&doc(&s, None), &c, &NoResources).unwrap();
    let seen = c.seen.lock().unwrap();
    let (_, language, vars) = seen
        .iter()
        .find(|(e, _, _)| e == "count(chapter) <= $max")
        .unwrap();
    assert_eq!(*language, XPathLanguage::XPath31);
    assert_eq!(vars, &["max"]);
}

#[test]
fn abstract_patterns_and_rules_are_instantiated() {
    let r = run(
        &sch(r#"
            <pattern abstract="true" id="needs">
              <rule context="$what"><assert test="$part">no <value-of select="name()"/> part</assert></rule>
            </pattern>
            <pattern is-a="needs" id="chapters">
              <param name="what" value="chapter"/>
              <param name="part" value="title"/>
            </pattern>
            <pattern>
              <rule abstract="true" id="titled"><assert test="title">untitled</assert></rule>
              <rule context="chapter"><extends rule="titled"/><report test="false()">never</report></rule>
            </pattern>"#),
        None,
    );
    assert_eq!(texts(&r), ["no chapter part", "untitled"]);
}

#[test]
fn diagnostics_and_properties_are_attached() {
    let r = run(
        &sch(r#"
            <pattern><rule context="chapter">
              <assert test="title" diagnostics="d" properties="p">no title</assert>
            </rule></pattern>
            <diagnostics><diagnostic id="d" xml:lang="de">chapter <value-of select="@n"/></diagnostic></diagnostics>
            <properties><property id="p" role="severity" scheme="s">high</property></properties>"#),
        None,
    );
    let m = r.messages().next().unwrap();
    assert_eq!(
        m.diagnostics,
        [DiagnosticReference {
            id: "d".into(),
            lang: Some("de".into()),
            text: "chapter x".into()
        }]
    );
    assert_eq!(
        m.properties,
        [PropertyReference {
            id: "p".into(),
            role: Some("severity".into()),
            scheme: Some("s".into()),
            text: "high".into()
        }]
    );
    let svrl = r.to_svrl();
    assert!(
        svrl.contains(r#"<svrl:diagnostic-reference diagnostic="d"><svrl:text xml:lang="de">chapter x</svrl:text>"#),
        "{svrl}"
    );
}

struct Files(HashMap<&'static str, &'static str>);

impl Resolver for Files {
    fn resolve(&self, uri: &str) -> Result<Option<NodeHandle>, String> {
        Ok(self.0.get(uri).map(|x| doc(x, Some(uri))))
    }
}

#[test]
fn includes_are_read_through_the_resolver() {
    let files = Files(HashMap::from([(
        "http://example.org/titles.sch",
        r#"<pattern xmlns="http://purl.oclc.org/dsdl/schematron"><rule context="chapter"><assert test="title">no title</assert></rule></pattern>"#,
    )]));
    let c = compiler();
    let s = schematron::load(
        &doc(
            &sch(r#"<include href="titles.sch"/>"#),
            Some("http://example.org/main.sch"),
        ),
        &c,
        &files,
    )
    .unwrap();
    let r = schematron::validate(&s, &doc(BOOK, None), &Options::default()).unwrap();
    assert_eq!(texts(&r), ["no title"]);

    let e = schematron::load(
        &doc(
            &sch(r#"<include href="missing.sch"/>"#),
            Some("http://example.org/main.sch"),
        ),
        &c,
        &files,
    )
    .unwrap_err();
    assert!(e.message.contains("not found"), "{e}");
}

#[test]
fn schema_errors_are_reported() {
    let c = compiler();
    let load = |body: &str| {
        schematron::load(&doc(&sch(body), None), &c, &NoResources)
            .unwrap_err()
            .to_string()
    };
    assert!(load(r#"<pattern><rule context="nope"/></pattern>"#).contains("XPST0003"));
    assert!(
        load(r#"<xsl:key xmlns:xsl="http://www.w3.org/1999/XSL/Transform" name="k" match="a" use="b"/>"#)
            .contains("schematron-xslt-parts")
    );
    assert!(
        load(r#"<phase id="a"><active pattern="missing"/></phase>"#).contains("unknown pattern")
    );
    assert!(load(r#"<pattern is-a="missing"/>"#).contains("no abstract pattern"));
    let bad_binding = schematron::load(
        &doc(
            r#"<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="exslt"/>"#,
            None,
        ),
        &c,
        &NoResources,
    )
    .unwrap_err();
    assert!(bad_binding.message.contains("'exslt'"), "{bad_binding}");
    let not_sch = schematron::load(&doc("<schema/>", None), &c, &NoResources).unwrap_err();
    assert!(not_sch.message.contains("sch:schema"), "{not_sch}");
}

#[test]
fn dynamic_errors_name_the_test_and_the_node() {
    let c = compiler();
    let s = schematron::load(
        &doc(
            &sch(r#"<pattern><rule context="chapter"><assert test="error()">x</assert></rule></pattern>"#),
            None,
        ),
        &c,
        &NoResources,
    )
    .unwrap();
    let e = schematron::validate(&s, &doc(BOOK, None), &Options::default()).unwrap_err();
    assert!(e.message.contains("FOER0000"), "{e}");
    assert_eq!(e.location.as_deref(), Some("/Q{}book[1]/Q{}chapter[1]"));
}

#[test]
fn query_bindings_choose_the_xpath_version() {
    for (binding, language) in [
        ("xslt", XPathLanguage::XPath31),
        ("xpath2", XPathLanguage::XPath20),
        ("xslt3", XPathLanguage::XPath31),
        ("xpath3", XPathLanguage::XPath30),
        ("XPATH31", XPathLanguage::XPath31),
    ] {
        let c = compiler();
        let s = schematron::load(
            &doc(
                &format!(
                    r#"<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="{binding}"><pattern><rule context="book"><assert test="true()">x</assert></rule></pattern></schema>"#
                ),
                None,
            ),
            &c,
            &NoResources,
        )
        .unwrap();
        assert_eq!(s.query_binding(), binding.to_lowercase());
        assert!(
            c.seen
                .lock()
                .unwrap()
                .iter()
                .all(|(_, l, _)| *l == language)
        );
    }
}

#[test]
fn the_report_is_written_as_svrl() {
    let r = run(
        &sch(
            r#"<title>T &amp; U</title><ns prefix="tei" uri="http://www.tei-c.org/ns/1.0"/>
            <pattern id="p"><rule context="chapter" id="r">
              <assert test="title" role="error" see="http://example.org/">no &lt;title&gt;</assert>
            </rule></pattern>"#,
        ),
        None,
    );
    let svrl = r.to_svrl();
    let tree = doc(&svrl, None);
    let root = tree.children().next().unwrap();
    assert_eq!(
        root.name().unwrap().namespace(),
        Some(schematron::SVRL_NAMESPACE)
    );
    assert!(svrl.contains(r#"title="T &amp; U""#), "{svrl}");
    assert!(svrl.contains(
        r#"<svrl:ns-prefix-in-attribute-values prefix="tei" uri="http://www.tei-c.org/ns/1.0"/>"#
    ));
    assert!(svrl.contains(r#"<svrl:active-pattern id="p"/>"#), "{svrl}");
    assert!(
        svrl.contains(r#"<svrl:fired-rule context="chapter" id="r"/>"#),
        "{svrl}"
    );
    assert!(svrl.contains(
        r#"<svrl:failed-assert test="title" location="/Q{}book[1]/Q{}chapter[2]" role="error" see="http://example.org/"><svrl:text>no &lt;title&gt;</svrl:text></svrl:failed-assert>"#
    ), "{svrl}");
}

fn load_err(body: &str) -> String {
    let c = compiler();
    schematron::load(&doc(&sch(body), None), &c, &NoResources)
        .unwrap_err()
        .to_string()
}

#[test]
fn a_variable_name_is_defined_once() {
    let rule = r#"<rule context="book"><assert test="true()">x</assert></rule>"#;
    let e = load_err(
        r#"<pattern><rule context="book"><let name="max" value="'2'"/><let name="max" value="'2'"/><assert test="true()">x</assert></rule></pattern>"#,
    );
    assert!(e.contains("defined twice in one rule"), "{e}");
    let e = load_err(&format!(
        r#"<let name="max" value="'2'"/><let name="max" value="'2'"/><pattern>{rule}</pattern>"#
    ));
    assert!(e.contains("defined twice in the schema"), "{e}");
    let e = load_err(&format!(
        r#"<let name="max" value="'2'"/><pattern><let name="max" value="'2'"/>{rule}</pattern>"#
    ));
    assert!(e.contains("among the global variables"), "{e}");
    let e = load_err(&format!(
        r#"<pattern><let name="max" value="'2'"/>{rule}</pattern><pattern><let name="max" value="'2'"/>{rule}</pattern>"#
    ));
    assert!(e.contains("among the global variables"), "{e}");
    let e = load_err(&format!(
        r#"<phase id="a"><let name="max" value="'2'"/><let name="max" value="'2'"/><active pattern="p"/></phase><pattern id="p">{rule}</pattern>"#
    ));
    assert!(e.contains("defined twice in one phase"), "{e}");
}

#[test]
fn pattern_and_phase_variables_are_global() {
    // A pattern's variable is seen by the other patterns.
    let r = run(
        &sch(r#"<pattern><let name="max" value="'2'"/></pattern>
            <pattern><rule context="book"><assert test="count(chapter) &lt;= $max">too many</assert></rule></pattern>"#),
        None,
    );
    assert_eq!(texts(&r), ["too many"]);
    // A phase's variable replaces the schema's.
    let r = run(
        &sch(r#"<let name="max" value="'9'"/>
            <phase id="strict"><let name="max" value="'2'"/><active pattern="p"/></phase>
            <pattern id="p"><rule context="book"><assert test="count(chapter) &lt;= $max">too many</assert></rule></pattern>"#),
        Some("strict"),
    );
    assert_eq!(texts(&r), ["too many"]);
}

#[test]
fn a_let_without_value_holds_its_content() {
    let r = run(
        &sch(r#"<let name="max"><n>2</n></let>
            <pattern><rule context="book"><assert test="count(chapter) &lt;= $max">at most <value-of select="$max"/></assert></rule></pattern>"#),
        None,
    );
    assert_eq!(texts(&r), ["at most 2"]);
}

#[test]
fn abstract_rules_belong_to_their_pattern() {
    let e = load_err(
        r#"<pattern><rule abstract="true" id="titled"><assert test="title">untitled</assert></rule></pattern>
           <pattern><rule context="chapter"><extends rule="titled"/></rule></pattern>"#,
    );
    assert!(
        e.contains("no abstract rule 'titled' in this pattern"),
        "{e}"
    );
}

#[test]
fn includes_and_extends_are_followed_from_the_included_file() {
    let files = Files(HashMap::from([
        (
            "http://example.org/sub/rule.sch",
            r#"<rule xmlns="http://purl.oclc.org/dsdl/schematron" context="chapter"><include href="check.sch"/><extends href="more.sch"/></rule>"#,
        ),
        (
            "http://example.org/sub/check.sch",
            r#"<assert xmlns="http://purl.oclc.org/dsdl/schematron" test="title">no title</assert>"#,
        ),
        (
            "http://example.org/sub/more.sch",
            r#"<rule xmlns="http://purl.oclc.org/dsdl/schematron" context="x"><report test="@n = 'x'">bad number</report></rule>"#,
        ),
        (
            "http://example.org/sub/self.sch",
            r#"<rule xmlns="http://purl.oclc.org/dsdl/schematron" context="x"><extends href="self.sch"/></rule>"#,
        ),
    ]));
    let c = compiler();
    let s = schematron::load(
        &doc(
            &sch(r#"<pattern><include href="sub/rule.sch"/></pattern>"#),
            Some("http://example.org/main.sch"),
        ),
        &c,
        &files,
    )
    .unwrap();
    let r = schematron::validate(&s, &doc(BOOK, None), &Options::default()).unwrap();
    assert_eq!(texts(&r), ["no title", "bad number"]);

    let e = schematron::load(
        &doc(
            &sch(r#"<pattern><rule context="chapter"><extends href="sub/self.sch"/></rule></pattern>"#),
            Some("http://example.org/main.sch"),
        ),
        &c,
        &files,
    )
    .unwrap_err();
    assert!(e.message.contains("extends itself"), "{e}");
}

#[test]
fn patterns_can_run_on_other_documents() {
    let c = compiler().with("'other.xml'", |_, _| string("other.xml"));
    let s = schematron::load(
        &doc(
            &sch(r#"<pattern documents="'other.xml'"><rule context="chapter"><assert test="title">no title</assert></rule></pattern>"#),
            None,
        ),
        &c,
        &NoResources,
    )
    .unwrap();
    let files = Files(HashMap::from([(
        "http://example.org/other.xml",
        r#"<book><chapter/><chapter><title/></chapter></book>"#,
    )]));
    let r = schematron::validate_with(
        &s,
        &doc("<book/>", Some("http://example.org/main.xml")),
        &Options::default(),
        &files,
    )
    .unwrap();
    assert_eq!(texts(&r), ["no title"]);
    let e = schematron::validate(
        &s,
        &doc("<book/>", Some("http://example.org/main.xml")),
        &Options::default(),
    )
    .unwrap_err();
    assert!(e.message.contains("not found"), "{e}");
}
