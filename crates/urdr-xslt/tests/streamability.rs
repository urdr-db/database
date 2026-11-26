//! The streamability analysis (section 19): declared-streamable constructs
//! that are not guaranteed streamable are `XTSE3430` when the analysis is
//! on, and run (without streaming) when it is off.

use urdr_xslt::{CompileOptions, read_stylesheet};

const XSL: &str = r#"xmlns:xsl="http://www.w3.org/1999/XSL/Transform""#;

/// Compiles `body` (top-level declarations) with the analysis on; the
/// error code, if any.
fn check(body: &str) -> Option<String> {
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0"
             xmlns:f="urn:f" xmlns:xs="http://www.w3.org/2001/XMLSchema"
             exclude-result-prefixes="f xs">{body}</xsl:stylesheet>"#
    );
    let options = CompileOptions {
        streamability: true,
        ..CompileOptions::default()
    };
    read_stylesheet(text.as_bytes(), "file:///s.xsl", &options)
        .err()
        .map(|e| e.code().to_owned())
}

/// A template rule in a streamable mode, with `select` written in it.
fn template(matching: &str, body: &str) -> Option<String> {
    check(&format!(
        r#"<xsl:mode streamable="yes"/>
           <xsl:template match="{matching}">{body}</xsl:template>"#
    ))
}

fn streamable(matching: &str, body: &str) {
    assert_eq!(template(matching, body), None, "{matching}: {body}");
}

fn not_streamable(matching: &str, body: &str) {
    assert_eq!(
        template(matching, body).as_deref(),
        Some("XTSE3430"),
        "{matching}: {body}"
    );
}

#[test]
fn template_rules_must_be_grounded_and_consume_once() {
    streamable("/", r#"<out><xsl:apply-templates/></out>"#);
    streamable(
        "*",
        r#"<xsl:copy><xsl:copy-of select="@*"/><xsl:apply-templates/></xsl:copy>"#,
    );
    streamable(
        "para",
        r#"<p class="{@class}"><xsl:value-of select="."/></p>"#,
    );
    streamable("item", r#"<xsl:value-of select="sum(price) + @tax"/>"#);
    streamable("/", r#"<xsl:value-of select="count(//section/head)"/>"#);
    streamable("a", r#"<xsl:if test="@x"><xsl:apply-templates/></xsl:if>"#);
    streamable(
        "a",
        r#"<xsl:choose><xsl:when test="@x"><xsl:apply-templates/></xsl:when><xsl:otherwise><xsl:value-of select="."/></xsl:otherwise></xsl:choose>"#,
    );
    streamable(
        "a",
        r#"<xsl:for-each select="b"><xsl:value-of select="."/></xsl:for-each>"#,
    );
    streamable(
        "a",
        r#"<xsl:sequence select="copy-of(.)/x/following-sibling::*"/>"#,
    );
    streamable(
        "a",
        r#"<xsl:value-of select="ancestor::*[@xml:lang][last()]/@xml:lang"/>"#,
    );
    // Two downward selections.
    not_streamable("a", r#"<xsl:value-of select="price - discount"/>"#);
    not_streamable("a", r#"<xsl:value-of select="."/><xsl:apply-templates/>"#);
    // Returning streamed nodes.
    not_streamable("a", r#"<xsl:sequence select="b"/>"#);
    // Free-ranging axes and positional predicates.
    not_streamable("a", r#"<xsl:value-of select="preceding-sibling::*[1]"/>"#);
    not_streamable("a", r#"<xsl:value-of select="b[c]"/>"#);
    not_streamable("a", r#"<xsl:apply-templates select="b[last()]"/>"#);
    // Crawling selections cannot be processed by templates.
    not_streamable("a", r#"<xsl:apply-templates select=".//b"/>"#);
    // A variable bound to streamed nodes.
    not_streamable(
        "a",
        r#"<xsl:variable name="v" select="b"/><xsl:value-of select="$v"/>"#,
    );
    // Sorting streamed nodes.
    not_streamable(
        "a",
        r#"<xsl:for-each select="b"><xsl:sort select="."/><xsl:value-of select="."/></xsl:for-each>"#,
    );
}

#[test]
fn match_patterns_must_be_motionless() {
    streamable("p[@status='red']", "");
    streamable("p[ancestor::*[@xml:lang]]", "");
    streamable("text()[starts-with(., '$')]", "");
    streamable("//p/text()[. = 'Introduction']", "");
    not_streamable("p[b]", "");
    not_streamable("p[1]", "");
    not_streamable("p[position() gt 2]", "");
    not_streamable("p[. = 'x']", "");
}

#[test]
fn templates_of_other_modes_are_not_checked() {
    assert_eq!(
        check(
            r#"<xsl:mode name="s" streamable="yes"/>
               <xsl:template match="a"><xsl:sequence select="preceding::*"/></xsl:template>"#
        ),
        None
    );
}

#[test]
fn streamable_source_documents() {
    let doc = |body: &str| {
        check(&format!(
            r#"<xsl:template name="main">
                 <xsl:source-document href="a.xml" streamable="yes">{body}</xsl:source-document>
               </xsl:template>"#
        ))
    };
    assert_eq!(doc(r#"<xsl:value-of select="count(/*/b)"/>"#), None);
    assert_eq!(doc(r#"<xsl:copy-of select="/a/b"/>"#), None);
    assert_eq!(
        doc(r#"<xsl:sequence select="/a/b"/>"#).as_deref(),
        Some("XTSE3430")
    );
    assert_eq!(
        doc(r#"<xsl:value-of select="count(/a/b) + count(/a/c)"/>"#).as_deref(),
        Some("XTSE3430")
    );
    // The default form of `unparsed-entity-uri` inspects the context.
    assert_eq!(
        doc(r#"<xsl:value-of select="unparsed-entity-uri('e')"/>"#),
        None
    );
    // Nodes at one depth cannot contain each other: the union strides.
    assert_eq!(
        doc(
            r#"<xsl:for-each select="/a/b/c | /a/b/d"><xsl:value-of select=". + 1"/></xsl:for-each>"#
        ),
        None
    );
    assert_eq!(
        doc(
            r#"<xsl:for-each select="/a/b | /a/b/d"><xsl:value-of select=". + 1"/></xsl:for-each>"#
        )
        .as_deref(),
        Some("XTSE3430")
    );
    // `xsl:copy select` with consuming content, nested.
    assert_eq!(
        doc(
            r#"<xsl:copy select="*"><xsl:copy select="b[1]"><xsl:copy-of select="c"/></xsl:copy></xsl:copy>"#
        ),
        None
    );
    assert_eq!(
        doc(r#"<xsl:copy select="//b"><xsl:copy-of select="c"/></xsl:copy>"#).as_deref(),
        Some("XTSE3430")
    );
    // One `xsl:fork` branch may return streamed nodes if the others read nothing.
    let fork = |a: &str, b: &str| {
        doc(&format!(
            r#"<xsl:for-each select="/a/b"><r><xsl:fork><xsl:sequence select="{a}"/><xsl:sequence select="{b}"/></xsl:fork></r></xsl:for-each>"#
        ))
    };
    assert_eq!(fork("string(@x)", "c"), None);
    assert_eq!(fork("count(d)", "c").as_deref(), Some("XTSE3430"));
    assert_eq!(fork("count(d)", "string(c)"), None);
}

#[test]
fn streamable_functions_follow_their_category() {
    let function = |cat: &str, param: &str, body: &str| {
        check(&format!(
            r#"<xsl:function name="f:f" streamability="{cat}">
                 <xsl:param name="n" as="{param}"/>{body}</xsl:function>"#
        ))
    };
    assert_eq!(
        function(
            "absorbing",
            "node()*",
            r#"<xsl:sequence select="sum($n/x)"/>"#
        ),
        None
    );
    assert_eq!(
        function(
            "inspection",
            "node()",
            r#"<xsl:sequence select="name($n)"/>"#
        ),
        None
    );
    assert_eq!(
        function("filter", "element()", r#"<xsl:sequence select="$n[@a]"/>"#),
        None
    );
    assert_eq!(
        function("ascent", "node()", r#"<xsl:sequence select="$n/.."/>"#),
        None
    );
    assert_eq!(
        function(
            "inspection",
            "node()",
            r#"<xsl:sequence select="string($n)"/>"#
        )
        .as_deref(),
        Some("XTSE3430")
    );
    assert_eq!(
        function("filter", "element()*", r#"<xsl:sequence select="$n"/>"#).as_deref(),
        Some("XTSE3430")
    );
    assert_eq!(
        check(r#"<xsl:function name="f:g" streamability="absorbing"><xsl:sequence select="1"/></xsl:function>"#)
            .as_deref(),
        Some("XTSE3155")
    );
}

/// What an `ascent` function returns is climbing when the node it was
/// given is streamed: its attributes can be read, but it cannot be copied.
#[test]
fn a_call_to_an_ascent_function_is_climbing() {
    let with = |body: &str| {
        check(&format!(
            r#"<xsl:mode streamable="yes"/>
               <xsl:function name="f:up" streamability="ascent">
                 <xsl:param name="n" as="node()"/>
                 <xsl:sequence select="$n/.."/>
               </xsl:function>
               <xsl:template match="item">{body}</xsl:template>"#
        ))
    };
    assert_eq!(with(r#"<xsl:value-of select="f:up(.)/@id"/>"#), None);
    assert_eq!(with(r#"<xsl:value-of select="name(f:up(.))"/>"#), None);
    assert_eq!(
        with(r#"<xsl:sequence select="f:up(.)"/>"#).as_deref(),
        Some("XTSE3430")
    );
    assert_eq!(
        with(r#"<xsl:value-of select="f:up(.)/title"/>"#).as_deref(),
        Some("XTSE3430")
    );
    // A node that is not streamed gives a grounded call.
    assert_eq!(
        with(
            r#"<xsl:variable name="copy" as="element()"><xsl:copy-of select="."/></xsl:variable>
               <xsl:copy-of select="f:up($copy/*[1])"/>"#
        ),
        None
    );
}

/// Beyond the spec's rules: `some` and `every` over streamed nodes, when
/// the test only inspects each node.
#[test]
fn a_quantifier_may_inspect_streamed_nodes() {
    streamable(
        "account",
        r#"<xsl:value-of select="some $t in transaction satisfies xs:decimal($t/@value) lt 0"/>"#,
    );
    streamable(
        "account",
        r#"<xsl:value-of select="every $t in .//transaction satisfies name($t) = 'transaction' and $t/@value != ''"/>"#,
    );
    // The test may not read into the node, nor consume anything itself,
    // and the quantifier counts as the one consuming operand.
    not_streamable(
        "account",
        r#"<xsl:value-of select="some $t in transaction satisfies $t/value lt 0"/>"#,
    );
    not_streamable(
        "account",
        r#"<xsl:value-of select="some $t in transaction satisfies $t/@value = owner"/>"#,
    );
    not_streamable(
        "account",
        r#"<xsl:value-of select="(some $t in transaction satisfies $t/@value lt 0, count(transaction))"/>"#,
    );
}

/// Section 3.9.1: an instruction with XSLT 1.0 behaviour is roaming and
/// free-ranging.
#[test]
fn instructions_with_xslt_1_0_behaviour_are_not_streamable() {
    streamable("*", r#"<xsl:copy><xsl:apply-templates/></xsl:copy>"#);
    not_streamable(
        "*",
        r#"<xsl:copy><xsl:apply-templates version="1.0"/></xsl:copy>"#,
    );
    not_streamable(
        "*",
        r#"<out xsl:version="1.0"><xsl:value-of select="@a"/></out>"#,
    );
    // An element that sets a later version again is checked as usual.
    streamable(
        "*",
        r#"<out xsl:version="1.0"><xsl:value-of select="@a" version="3.0"/></out>"#,
    );
    // Outside streamable constructs 1.0 behaviour changes nothing.
    assert_eq!(
        check(
            r#"<xsl:mode name="s" streamable="yes"/>
               <xsl:template match="*"><xsl:apply-templates version="1.0"/></xsl:template>"#
        ),
        None
    );
}

#[test]
fn streamable_accumulators() {
    assert_eq!(
        check(
            r#"<xsl:accumulator name="a" initial-value="0" streamable="yes">
                 <xsl:accumulator-rule match="item" select="$value + 1"/>
               </xsl:accumulator>"#
        ),
        None
    );
    assert_eq!(
        check(
            r#"<xsl:accumulator name="a" initial-value="0" streamable="yes">
                 <xsl:accumulator-rule match="item" select="$value + count(*)"/>
               </xsl:accumulator>"#
        )
        .as_deref(),
        Some("XTSE3430")
    );
}

#[test]
fn without_the_analysis_streamable_constructs_compile() {
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:mode streamable="yes"/>
             <xsl:template match="a"><xsl:sequence select="preceding::*"/></xsl:template>
           </xsl:stylesheet>"#
    );
    assert!(read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).is_ok());
}

#[test]
fn a_streamable_attribute_set_uses_streamable_ones_only() {
    let sets = |streamable: &str| {
        check(&format!(
            r#"<xsl:attribute-set name="a" streamable="yes" use-attribute-sets="b"/>
               <xsl:attribute-set name="b" streamable="{streamable}"><xsl:attribute name="x">1</xsl:attribute></xsl:attribute-set>"#
        ))
    };
    assert_eq!(sets("yes"), None);
    assert_eq!(sets("no").as_deref(), Some("XTSE0730"));
}
