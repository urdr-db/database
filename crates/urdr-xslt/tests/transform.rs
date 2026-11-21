//! Running stylesheets: templates, modes and instructions on the shared
//! engine (work package X-02).
#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap.

use std::collections::HashMap;

use urdr_xdm::{Item, Sequence};
use urdr_xml_parse::ParseOptions;
use urdr_xslt::{
    CompileOptions, Entry, SpaceRules, TransformOptions, parse_source, read_stylesheet, transform,
};

const XSL: &str = r#"xmlns:xsl="http://www.w3.org/1999/XSL/Transform""#;

/// Runs `body` (the children of `xsl:stylesheet`) on `source` and
/// serializes the result, or returns the error code.
fn run_with(body: &str, source: &str, options: TransformOptions) -> Result<String, String> {
    let text =
        format!(r#"<xsl:stylesheet {XSL} version="3.0" expand-text="yes">{body}</xsl:stylesheet>"#);
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .map_err(|e| e.code().to_owned())?;
    let mut options = options;
    if !source.is_empty() {
        let tree = parse_source(
            source.as_bytes(),
            ParseOptions::default(),
            &SpaceRules::of(&s),
        )
        .unwrap();
        options.context_item = Some(Item::Node(tree.root_handle()));
    }
    options.max_call_depth = Some(10_000);
    let result = transform(&s, options)
        .map_err(|e| e.code().to_owned())?
        .principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    Ok(urdr_xml_serialize::serialize(&result, &params).unwrap())
}

fn run(body: &str, source: &str) -> String {
    run_with(body, source, TransformOptions::default()).unwrap()
}

fn error(body: &str, source: &str) -> String {
    run_with(body, source, TransformOptions::default()).expect_err("expected an error")
}

#[test]
fn built_in_rules_copy_text() {
    assert_eq!(run("", "<a>x<b>y</b>z</a>"), "xyz");
}

#[test]
fn template_rules_by_priority_and_precedence() {
    let body = r#"
        <xsl:template match="/"><out><xsl:apply-templates/></out></xsl:template>
        <xsl:template match="b">B</xsl:template>
        <xsl:template match="a/b[@k]">K</xsl:template>
        <xsl:template match="*" priority="-1">[<xsl:apply-templates/>]</xsl:template>
    "#;
    assert_eq!(
        run(body, "<a><b/><b k='1'/><c>t</c></a>"),
        "<out>[BK[t]]</out>"
    );
}

#[test]
fn named_templates_and_parameters() {
    let body = r#"
        <xsl:template name="xsl:initial-template">
          <xsl:call-template name="greet"><xsl:with-param name="who" select="'world'"/></xsl:call-template>
        </xsl:template>
        <xsl:template name="greet">
          <xsl:param name="who" as="xs:string" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>
          <xsl:param name="punct" select="'!'"/>
          <p>Hello, {$who}{$punct}</p>
        </xsl:template>
    "#;
    assert_eq!(run(body, ""), "<p>Hello, world!</p>");
}

#[test]
fn modes_next_match_and_tunnel_parameters() {
    let body = r#"
        <xsl:template match="/"><out><xsl:apply-templates mode="m"><xsl:with-param name="t" select="1" tunnel="yes"/></xsl:apply-templates></out></xsl:template>
        <xsl:template match="b" mode="m" priority="2">2<xsl:next-match/></xsl:template>
        <xsl:template match="b" mode="m" priority="1">1<xsl:call-template name="n"/></xsl:template>
        <xsl:template name="n"><xsl:param name="t" tunnel="yes"/>t{$t}<xsl:next-match/></xsl:template>
        <xsl:template match="b" mode="m">0</xsl:template>
    "#;
    // The named template continues the caller's current template rule.
    assert_eq!(run(body, "<a><b/></a>"), "<out>21t10</out>");
}

#[test]
fn instructions() {
    let body = r#"
        <xsl:template match="/">
          <out>
            <xsl:for-each select="//i"><xsl:sort select="." order="descending"/><xsl:value-of select="."/></xsl:for-each>
            <xsl:choose><xsl:when test="count(//i) gt 2">many</xsl:when><xsl:otherwise>few</xsl:otherwise></xsl:choose>
            <xsl:element name="e{1+1}"><xsl:attribute name="a" select="1, 2"/></xsl:element>
            <xsl:variable name="v" as="xs:integer*" select="1 to 3" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>
            <xsl:copy-of select="sum($v)"/>
          </out>
        </xsl:template>
    "#;
    assert_eq!(
        run(body, "<r><i>1</i><i>3</i><i>2</i></r>"),
        r#"<out>321many<e2 a="1 2"/>6</out>"#
    );
}

#[test]
fn strip_space() {
    let body = r#"
        <xsl:strip-space elements="*"/>
        <xsl:template match="/"><out><xsl:value-of select="count(//text())"/></out></xsl:template>
    "#;
    assert_eq!(run(body, "<a> <b> x </b> <c> </c></a>"), "<out>1</out>");
}

#[test]
fn stylesheet_parameters() {
    let body = r#"
        <xsl:param name="p" required="yes"/>
        <xsl:template name="xsl:initial-template"><xsl:value-of select="$p"/></xsl:template>
    "#;
    assert_eq!(error(body, ""), "XTDE0050");
    let options = TransformOptions {
        params: HashMap::from([(
            (String::new(), "p".to_owned()),
            Sequence::one(Item::Atomic(urdr_xdm::AtomicValue::string("v"))),
        )]),
        ..TransformOptions::default()
    };
    assert_eq!(run_with(body, "", options).unwrap(), "v");
}

#[test]
fn entry_points() {
    let body = r#"
        <xsl:template match="." mode="twice">{. * 2} </xsl:template>
    "#;
    let options = TransformOptions {
        entry: Some(Entry::Mode(Some((String::new(), "twice".to_owned())))),
        select: Some(
            (1..=3)
                .map(|i| Item::Atomic(urdr_xdm::AtomicValue::integer(i64::from(i))))
                .collect(),
        ),
        ..TransformOptions::default()
    };
    assert_eq!(run_with(body, "", options).unwrap(), "2 4 6 ");
}

#[test]
fn dynamic_errors() {
    // A type error in a variable.
    assert_eq!(
        error(
            r#"<xsl:template name="xsl:initial-template"><xsl:variable name="v" as="xs:integer" select="'a'" xmlns:xs="http://www.w3.org/2001/XMLSchema"/><xsl:value-of select="$v"/></xsl:template>"#,
            ""
        ),
        "XTTE0570"
    );
    // xsl:next-match outside a template rule.
    assert_eq!(
        error(
            r#"<xsl:template name="xsl:initial-template"><xsl:next-match/></xsl:template>"#,
            ""
        ),
        "XTDE0560"
    );
    // xsl:message with terminate="yes".
    assert_eq!(
        error(
            r#"<xsl:template name="xsl:initial-template"><xsl:message terminate="yes">stop</xsl:message></xsl:template>"#,
            ""
        ),
        "XTMM9000"
    );
}
