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

/// Runs `body` with no source and returns the transformation result.
fn result(body: &str) -> urdr_xslt::TransformResult {
    let text =
        format!(r#"<xsl:stylesheet {XSL} version="3.0" expand-text="yes">{body}</xsl:stylesheet>"#);
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let options = TransformOptions {
        entry: Some(Entry::Template((
            "http://www.w3.org/1999/XSL/Transform".to_owned(),
            "initial-template".to_owned(),
        ))),
        ..TransformOptions::default()
    };
    transform(&s, options).unwrap()
}

fn serialized(
    value: &Sequence,
    output: &Result<urdr_xml_serialize::Params, urdr_xslt::XsltError>,
) -> String {
    let params = output.clone().unwrap();
    urdr_xml_serialize::serialize(value, &params).unwrap()
}

#[test]
fn output_declarations_and_character_maps() {
    let r = result(
        r#"
        <xsl:output method="xml" omit-xml-declaration="yes" use-character-maps="m"/>
        <xsl:output indent="no"/>
        <xsl:character-map name="m"><xsl:output-character character="§" string="[S]"/></xsl:character-map>
        <xsl:template name="xsl:initial-template"><out>a§b</out></xsl:template>
    "#,
    );
    assert_eq!(serialized(&r.principal, &r.output), "<out>a[S]b</out>");
    // Without a method, an html element in no namespace selects html.
    let r = result(
        r#"<xsl:template name="xsl:initial-template"><html><body><br/></body></html></xsl:template>"#,
    );
    assert!(serialized(&r.principal, &r.output).contains("<br>"));
    // An unknown character map is a static error.
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0"><xsl:output use-character-maps="nope"/><xsl:template name="xsl:initial-template"/></xsl:stylesheet>"#
    );
    let e =
        read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap_err();
    assert_eq!(e.code(), "XTSE1590");
}

#[test]
fn result_documents() {
    let r = result(
        r#"
        <xsl:output name="text" method="text"/>
        <xsl:template name="xsl:initial-template">
          <main/>
          <xsl:result-document href="a.txt" format="text"><x>one</x></xsl:result-document>
          <xsl:result-document href="b.xml" omit-xml-declaration="yes"><b/></xsl:result-document>
        </xsl:template>
    "#,
    );
    assert_eq!(r.result_documents.len(), 2);
    let a = &r.result_documents[0];
    assert_eq!(a.href, "a.txt");
    assert_eq!(serialized(&a.value, &a.output), "one");
    let b = &r.result_documents[1];
    assert_eq!(serialized(&b.value, &b.output), "<b/>");
    // Two result documents with the same URI.
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0"><xsl:template name="xsl:initial-template"><xsl:result-document href="a"/><xsl:result-document href="a"/></xsl:template></xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
    let e = transform(&s, TransformOptions::default()).unwrap_err();
    assert_eq!(e.code(), "XTDE1490");
}

#[test]
fn result_documents_rise_out_of_nested_elements() {
    // A result document made inside elements, at any depth, from a
    // called template, a loop or the content of an attribute, is a
    // secondary result and leaves nothing in the elements. Elements
    // whose content can only be text, attributes and such elements are
    // built as they are, next to the others.
    let r = result(
        r#"<xsl:output omit-xml-declaration="yes"/>
        <xsl:template name="r"><xsl:param name="n"/><xsl:result-document href="{$n}.xml" omit-xml-declaration="yes"><d n="{$n}"/></xsl:result-document></xsl:template>
        <xsl:template name="xsl:initial-template">
          <out>
            <a x="1"><b>text<c><xsl:value-of select="1 to 2"/></c></b></a>
            <e><f><xsl:call-template name="r"><xsl:with-param name="n" select="'one'"/></xsl:call-template>t</f><g/></e>
            <h><xsl:sequence select="1, 2"/><i><xsl:call-template name="r"><xsl:with-param name="n" select="'two'"/></xsl:call-template></i></h>
            <j><xsl:attribute name="k"><l><xsl:call-template name="r"><xsl:with-param name="n" select="'three'"/></xsl:call-template>m</l></xsl:attribute></j>
            <xsl:element name="n"><xsl:for-each select="1 to 2"><o><xsl:if test=". eq 2"><xsl:call-template name="r"><xsl:with-param name="n" select="'four'"/></xsl:call-template></xsl:if>{.}</o></xsl:for-each></xsl:element>
          </out>
        </xsl:template>"#,
    );
    assert_eq!(
        serialized(&r.principal, &r.output),
        "<out><a x=\"1\"><b>text<c>1 2</c></b></a><e><f>t</f><g/></e><h>1 2<i/></h>\
         <j k=\"m\"/><n><o>1</o><o>2</o></n></out>"
    );
    let documents: Vec<_> = r
        .result_documents
        .iter()
        .map(|d| format!("{} {}", d.href, serialized(&d.value, &d.output)))
        .collect();
    assert_eq!(
        documents,
        [
            r#"one.xml <d n="one"/>"#,
            r#"two.xml <d n="two"/>"#,
            r#"three.xml <d n="three"/>"#,
            r#"four.xml <d n="four"/>"#
        ]
    );
}

#[test]
fn comment_and_processing_instruction_text_is_fixed_up() {
    // A space after a `-` before another `-` or at the end, and between
    // `?` and `>` (sections 11.6 and 11.7).
    assert_eq!(
        run(
            r#"<xsl:template match="/"><xsl:comment>a--b---c-</xsl:comment><xsl:processing-instruction name="p">x?>y</xsl:processing-instruction></xsl:template>"#,
            "<r/>"
        ),
        "<!--a- -b- - -c- --><?p x? >y?>"
    );
}

#[test]
fn stream_available_is_document_availability() {
    assert_eq!(
        run(
            r#"<xsl:template match="/"><r>{stream-available('no-such-file.xml')} {stream-available(())} {function-available('stream-available', 1)}</r></xsl:template>"#,
            "<r/>"
        ),
        "<r>false false true</r>"
    );
}

#[test]
fn extension_functions_and_instructions() {
    // In backwards-compatible mode an unknown extension function fails
    // only when called; exsl:node-set is available.
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="1.0" xmlns:ext="urn:ext" xmlns:exsl="http://exslt.org/common" exclude-result-prefixes="ext exsl">
             <xsl:template match="/">
               <r a="{{function-available('ext:f')}}" n="{{function-available('exsl:node-set')}}">
                 <xsl:if test="false()"><xsl:value-of select="ext:f()"/></xsl:if>
                 <xsl:variable name="t"><x/><y/></xsl:variable>
                 <xsl:value-of select="count(exsl:node-set($t)/*)"/>
               </r>
             </xsl:template>
           </xsl:stylesheet>"#
    );
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let tree = parse_source(b"<d/>", ParseOptions::default(), &SpaceRules::of(&s)).unwrap();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        ..TransformOptions::default()
    };
    let r = transform(&s, options).unwrap();
    assert_eq!(
        urdr_xml_serialize::serialize(
            &r.principal,
            &urdr_xml_serialize::Params {
                omit_xml_declaration: true,
                ..urdr_xml_serialize::Params::default()
            }
        )
        .unwrap(),
        r#"<r a="false" n="true">2</r>"#
    );
    // An extension instruction runs its xsl:fallback.
    assert_eq!(
        run(
            r#"<xsl:template match="/"><r><e:x xmlns:e="urn:e" xsl:extension-element-prefixes="e"><xsl:fallback>fell back</xsl:fallback></e:x></r></xsl:template>"#,
            "<d/>"
        ),
        "<r>fell back</r>"
    );
    // A reserved namespace cannot hold extension instructions: XTSE0800
    // for an instruction in it, XTSE0085 for the declaration alone.
    assert_eq!(
        error(
            r#"<xsl:template match="/"><r xmlns:xs="http://www.w3.org/2001/XMLSchema" xsl:extension-element-prefixes="xs"/></xsl:template>"#,
            "<d/>"
        ),
        "XTSE0085"
    );
    assert_eq!(
        error(
            r#"<xsl:template match="/"><r xmlns:xs="http://www.w3.org/2001/XMLSchema" xsl:extension-element-prefixes="xs"><xs:x/></r></xsl:template>"#,
            "<d/>"
        ),
        "XTSE0800"
    );
}

/// Serves one parameter document.
struct ParameterDocument;

impl urdr_xslt::ModuleLoader for ParameterDocument {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        match uri {
            "file:///s/params.xml" => Ok(br#"<serialization-parameters xmlns="http://www.w3.org/2010/xslt-xquery-serialization"><omit-xml-declaration value="yes"/><use-character-maps><character-map character="a" map-string="AAA"/></use-character-maps></serialization-parameters>"#.to_vec()),
            "file:///s/separator.xml" => Ok(br##"<serialization-parameters xmlns="http://www.w3.org/2010/xslt-xquery-serialization"><item-separator value="#absent"/></serialization-parameters>"##.to_vec()),
            _ => Err(format!("no document {uri}")),
        }
    }
}

#[test]
fn item_separator_absent() {
    // On xsl:result-document, `#absent` takes away the separator of the
    // output definition (XSLT 3.0, section 25.1): the numbers are joined
    // as a sequence without a separator is, by one space.
    let r = result(
        r##"
        <xsl:output name="bars" method="text" build-tree="no" item-separator="|"/>
        <xsl:output name="none" method="text" build-tree="no" item-separator="#absent"/>
        <xsl:template name="xsl:initial-template">
          <xsl:result-document href="a" format="bars"><xsl:sequence select="1 to 3"/></xsl:result-document>
          <xsl:result-document href="b" format="bars" item-separator="#absent"><xsl:sequence select="1 to 3"/></xsl:result-document>
          <xsl:result-document href="c" format="bars" item-separator="{'#abs' || 'ent'}"><xsl:sequence select="1 to 3"/></xsl:result-document>
          <xsl:result-document href="d" format="none"><xsl:sequence select="1 to 3"/></xsl:result-document>
          <xsl:result-document href="e" format="none" item-separator="-"><xsl:sequence select="1 to 3"/></xsl:result-document>
          <xsl:result-document href="f" format="bars" item-separator="#absent" build-tree="yes"><x/><xsl:sequence select="1 to 3"/></xsl:result-document>
        </xsl:template>
    "##,
    );
    let texts: Vec<String> = r
        .result_documents
        .iter()
        .map(|d| serialized(&d.value, &d.output))
        .collect();
    assert_eq!(
        texts,
        ["1|2|3", "1 2 3", "1 2 3", "1 2 3", "1-2-3", "1 2 3"]
    );
    // The principal result, by xsl:output.
    let r = result(
        r##"
        <xsl:output method="text" build-tree="no" item-separator="#absent"/>
        <xsl:template name="xsl:initial-template"><xsl:sequence select="1 to 3"/></xsl:template>
    "##,
    );
    assert_eq!(serialized(&r.principal, &r.output), "1 2 3");
    // A parameter document has no such value: there it is the string.
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0"><xsl:output method="text" build-tree="no" parameter-document="separator.xml"/><xsl:template name="xsl:initial-template"><xsl:sequence select="1 to 3"/></xsl:template></xsl:stylesheet>"#
    );
    let options = CompileOptions {
        loader: Some(&ParameterDocument),
        ..CompileOptions::default()
    };
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let r = transform(&s, TransformOptions::default()).unwrap();
    assert_eq!(serialized(&r.principal, &r.output), "1#absent2#absent3");
}

#[test]
fn output_definitions() {
    // A parameter document on xsl:output, read with the module loader.
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0"><xsl:output parameter-document="params.xml" omit-xml-declaration="no"/><xsl:template name="xsl:initial-template"><t>a</t></xsl:template></xsl:stylesheet>"#
    );
    let options = CompileOptions {
        loader: Some(&ParameterDocument),
        ..CompileOptions::default()
    };
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let r = transform(&s, TransformOptions::default()).unwrap();
    assert_eq!(serialized(&r.principal, &r.output), "<t>AAA</t>");
    // Character maps named on xsl:result-document; a zero-length
    // doctype-system is none.
    let r = result(
        r#"
        <xsl:output doctype-system="old.dtd"/>
        <xsl:character-map name="m"><xsl:output-character character="b" string="BB"/></xsl:character-map>
        <xsl:template name="xsl:initial-template">
          <xsl:result-document href="b.xml" use-character-maps="m" doctype-system="" omit-xml-declaration="yes"><b>b</b></xsl:result-document>
        </xsl:template>
    "#,
    );
    let b = &r.result_documents[0];
    assert_eq!(serialized(&b.value, &b.output), "<b>BB</b>");
    // An XHTML html element takes the xhtml method.
    let r = result(
        r#"
        <xsl:output omit-xml-declaration="yes" include-content-type="no" indent="no"/>
        <xsl:template name="xsl:initial-template"><html xmlns="http://www.w3.org/1999/xhtml"><br/></html></xsl:template>
    "#,
    );
    assert_eq!(
        serialized(&r.principal, &r.output),
        "<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"><br /></html>"
    );
}

#[test]
fn build_tree() {
    // The json method serializes the raw result, a map here.
    let r = result(
        r#"
        <xsl:output method="json"/>
        <xsl:template name="xsl:initial-template"><xsl:sequence select="map { 'a': 1 }"/></xsl:template>
    "#,
    );
    assert!(matches!(r.principal.iter().next(), Some(Item::Map(_))));
    assert_eq!(serialized(&r.principal, &r.output), r#"{"a":1}"#);
    // A map in a result tree is a serialization error.
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0"><xsl:template name="xsl:initial-template"><xsl:sequence select="map {{ 'a': 1 }}"/></xsl:template></xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
    let e = transform(&s, TransformOptions::default()).unwrap_err();
    assert_eq!(e.code(), "SENR0001");
}

#[test]
fn current_datetime_comes_from_the_host() {
    let options = TransformOptions {
        current_datetime: Some(urdr_xdm::DateTime {
            year: 2026,
            month: 11,
            day: 23,
            hour: 12,
            minute: 30,
            second: 0,
            nanosecond: 0,
            timezone: Some(0),
        }),
        ..TransformOptions::default()
    };
    assert_eq!(
        run_with(
            r#"<xsl:template name="xsl:initial-template"><t>{current-dateTime()} {current-date()}</t></xsl:template>"#,
            "",
            options,
        )
        .unwrap(),
        "<t>2026-11-23T12:30:00Z 2026-11-23Z</t>"
    );
}

#[test]
fn separators_keep_their_spaces() {
    // `separator` is an attribute value template, read as written: the
    // spaces of ", " are part of the separator.
    let body = r#"<xsl:template match="/"><out><xsl:attribute name="x" select="//b" separator=", "/><xsl:value-of select="//b" separator=" {'-'} "/></out></xsl:template>"#;
    assert_eq!(
        run(body, "<a><b>1</b><b>2</b></a>"),
        r#"<out x="1, 2">1 - 2</out>"#
    );
}

#[test]
fn conditional_content() {
    // xsl:where-populated drops what is deemed empty; xsl:on-empty and
    // xsl:on-non-empty depend on the other instructions (section 8.4).
    let body = r#"
        <xsl:template match="/">
          <out>
            <xsl:for-each select="a/list">
              <xsl:where-populated>
                <table class="x">
                  <xsl:on-non-empty><thead/></xsl:on-non-empty>
                  <xsl:variable name="n" select="count(item)"/>
                  <xsl:for-each select="item"><tr n="{$n}">{.}</tr></xsl:for-each>
                </table>
              </xsl:where-populated>
              <xsl:value-of select="''"/>
              <xsl:on-empty><p>none</p></xsl:on-empty>
            </xsl:for-each>
          </out>
        </xsl:template>"#;
    assert_eq!(
        run(body, "<a><list><item>1</item></list><list/></a>"),
        r#"<out><table class="x"><thead/><tr n="1">1</tr></table><p>none</p></out>"#
    );
}

#[test]
fn number_counts_with_union_patterns_and_current() {
    // A union count pattern is tested operand by operand; current() in a
    // pattern is the node being tested (section 5.5.4).
    let body = r#"
        <xsl:template match="/">
          <out>
            <xsl:for-each select="//t">
              <xsl:number level="multiple" count="c|s" format="1.1 "/>
            </xsl:for-each>
            <xsl:for-each select="//f">
              <xsl:number count="f[@k = current()/@k]"/>
              <xsl:text>|</xsl:text>
            </xsl:for-each>
          </out>
        </xsl:template>"#;
    assert_eq!(
        run(
            body,
            r#"<d><c><t/><s><t/></s><s><t/></s></c><c><t/></c><f k="a"/><f k="b"/><f k="a"/></d>"#
        ),
        "<out>1 1.1 1.2 2 1|2|3|</out>"
    );
}

#[test]
fn number_values_and_errors() {
    // start-at applies to `value` too; XSLT 1.0 behaviour writes NaN as
    // it is; symbol sequences such as circled digits include zero.
    let body = r#"
        <xsl:template match="/">
          <out>
            <xsl:number value="1, 4, 5" start-at="0 2"/>
            <xsl:text> </xsl:text>
            <v xsl:version="1.0"><xsl:number value="'fizz'"/></v>
            <xsl:number value="0, 21" format="① "/>
          </out>
        </xsl:template>"#;
    assert_eq!(run(body, "<a/>"), "<out>0.5.6 <v>NaN</v>⓪.㉑ </out>");
    let select = |sel: &str| {
        error(
            &format!(r#"<xsl:template match="/"><xsl:number select="{sel}"/></xsl:template>"#),
            "<a><b/><b/></a>",
        )
    };
    assert_eq!(select("//b"), "XTTE1000");
    assert_eq!(select("//c"), "XTTE1000");
    assert_eq!(
        error(
            r#"<xsl:param name="l" select="42"/>
               <xsl:template match="/"><xsl:number value="2" lang="{$l}"/></xsl:template>"#,
            "<a/>"
        ),
        "XTDE0030"
    );
}

#[test]
fn context_item_types_and_unknown_accumulators() {
    // xsl:context-item as="..." checks the context item (XTTE0590); an
    // accumulator name that names none is XTDE3340, also when the
    // stylesheet declares no accumulator.
    let typed = r#"
        <xsl:template name="t">
          <xsl:context-item as="element(b)"/>
          <xsl:sequence select="name()"/>
        </xsl:template>
        <xsl:template match="/a"><xsl:call-template name="t"/></xsl:template>"#;
    assert_eq!(error(typed, "<a/>"), "XTTE0590");
    let fine = typed.replace("match=\"/a\"", "match=\"/a/b\"");
    assert_eq!(run(&fine, "<a><b/></a>"), "b");
    assert_eq!(
        error(
            r#"<xsl:template match="/"><xsl:sequence select="accumulator-before('nope')"/></xsl:template>"#,
            "<a/>"
        ),
        "XTDE3340"
    );
}

#[test]
fn default_collation_of_an_element_applies_to_its_comparisons() {
    // [xsl:]default-collation on any element sets the default collation
    // of the expressions inside it, comparison operators included.
    let body = r#"
        <xsl:template match="/" default-collation="http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive">
          <out>{a/@x eq a/@y} {a/@x = a/@y} <i xsl:default-collation="http://www.w3.org/2005/xpath-functions/collation/codepoint">{a/@x eq a/@y}</i></out>
        </xsl:template>"#;
    assert_eq!(
        run(body, r#"<a x="Hello" y="hELLO"/>"#),
        "<out>true true <i>false</i></out>"
    );
}

#[test]
fn current_output_uri_follows_the_output_state() {
    // The base output URI in final output state, the resolved `href`
    // inside xsl:result-document, and empty in temporary output state
    // (variable content, functions, patterns).
    let body = r#"
        <xsl:function name="f:uri" xmlns:f="urn:f"><xsl:sequence select="current-output-uri()"/></xsl:function>
        <xsl:template name="xsl:initial-template" xmlns:f="urn:f" exclude-result-prefixes="f">
          <xsl:variable name="v"><xsl:call-template name="t"/></xsl:variable>
          <out a="{current-output-uri()}" v="{$v}" f="{empty(f:uri())}" s="{empty($s())}"><xsl:call-template name="t"/></out>
          <xsl:result-document href="sub/r.xml"><r><xsl:call-template name="t"/></r></xsl:result-document>
        </xsl:template>
        <xsl:variable name="s" select="current-output-uri#0"/>
        <xsl:template name="t">[{current-output-uri()}]</xsl:template>"#;
    let options = TransformOptions {
        entry: Some(Entry::Template((
            "http://www.w3.org/1999/XSL/Transform".to_owned(),
            "initial-template".to_owned(),
        ))),
        base_output_uri: Some("file:///out/main.xml".to_owned()),
        ..TransformOptions::default()
    };
    let text =
        format!(r#"<xsl:stylesheet {XSL} version="3.0" expand-text="yes">{body}</xsl:stylesheet>"#);
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let r = transform(&s, options).unwrap();
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    assert_eq!(
        urdr_xml_serialize::serialize(&r.principal, &params).unwrap(),
        r#"<out a="file:///out/main.xml" v="[]" f="true" s="true">[file:///out/main.xml]</out>"#
    );
    let doc = &r.result_documents[0];
    assert_eq!(doc.href, "sub/r.xml");
    assert_eq!(
        urdr_xml_serialize::serialize(&doc.value, &params).unwrap(),
        "<r>[file:///out/sub/r.xml]</r>"
    );
    // Without a base output URI it is empty.
    let body = r#"<xsl:template match="/"><out>{empty(current-output-uri())}</out></xsl:template>"#;
    assert_eq!(run(body, "<a/>"), "<out>true</out>");
}

#[test]
fn computed_sort_attributes() {
    // `order`, `data-type` and `collation` given as attribute value
    // templates, evaluated once with the focus of the instruction.
    let body = r#"
        <xsl:template match="/">
          <out>
            <xsl:for-each select="a/w"><xsl:sort select="." order="{/a/@o}" data-type="{/a/@t}"/>{.} </xsl:for-each>
            <xsl:for-each select="a/w"><xsl:sort select="." collation="{/a/@c}"/>{.} </xsl:for-each>
          </out>
        </xsl:template>"#;
    let source = r#"<a o="descending" t="number" c="http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive"><w>9</w><w>10</w><w>B</w><w>a</w></a>"#;
    assert_eq!(run(body, source), "<out>10 9 B a 10 9 a B </out>");
    // An order that is neither ascending nor descending.
    let body = r#"<xsl:template match="/"><xsl:for-each select="a/w"><xsl:sort select="." order="{'up'}"/>{.}</xsl:for-each></xsl:template>"#;
    assert_eq!(error(body, "<a><w/></a>"), "XTDE0030");
    // A sort key of two items.
    let body = r#"<xsl:template match="/"><xsl:for-each select="a/w"><xsl:sort select="(., .)"/>{.}</xsl:for-each></xsl:template>"#;
    assert_eq!(error(body, "<a><w/><w/></a>"), "XTTE1020");
}

#[test]
fn result_documents_in_temporary_output_state() {
    // In the content of a variable, a function or a template called from
    // one, xsl:result-document is XTDE1480.
    let rd = r#"<xsl:template name="r"><xsl:result-document href="x.xml"><x/></xsl:result-document>r</xsl:template>"#;
    for main in [
        r#"<xsl:variable name="v"><xsl:call-template name="r"/></xsl:variable><xsl:sequence select="$v"/>"#,
        r#"<xsl:sequence select="f:f()" xmlns:f="urn:f"/>"#,
        r#"<xsl:perform-sort select="1 to 2"><xsl:sort><xsl:call-template name="r"/></xsl:sort></xsl:perform-sort>"#,
    ] {
        let body = format!(
            r#"{rd}<xsl:function name="f:f" xmlns:f="urn:f"><xsl:call-template name="r"/></xsl:function>
               <xsl:template match="/">{main}</xsl:template>"#
        );
        assert_eq!(error(&body, "<a/>"), "XTDE1480", "{main}");
    }
    // In the content of an attribute it is allowed: the attribute gets
    // the text, and the document is a secondary result.
    let body = format!(
        r#"{rd}<xsl:template name="xsl:initial-template"><b><xsl:attribute name="v"><xsl:call-template name="r"/></xsl:attribute></b></xsl:template>"#
    );
    let r = result(&body);
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    assert_eq!(
        urdr_xml_serialize::serialize(&r.principal, &params).unwrap(),
        r#"<b v="r"/>"#
    );
    assert_eq!(r.result_documents.len(), 1);
}

#[test]
fn temporary_output_state_is_passed_on() {
    // A template called in temporary output state calls others, which
    // run in it too, however deep: with the tunnel parameters of every
    // call on the way, and xsl:result-document is XTDE1480 in each.
    let templates = |last: &str| {
        format!(
            r#"<xsl:template name="a"><xsl:param name="p" tunnel="yes"/><xsl:variable name="inner"><xsl:call-template name="b"><xsl:with-param name="q" tunnel="yes" select="'q'"/></xsl:call-template></xsl:variable><xsl:sequence select="$inner"/><xsl:call-template name="b"/></xsl:template>
               <xsl:template name="b"><xsl:call-template name="c"><xsl:with-param name="r" tunnel="yes" select="'r'"/></xsl:call-template></xsl:template>
               <xsl:template name="c"><xsl:param name="p" tunnel="yes"/><xsl:param name="q" tunnel="yes" select="'-'"/><xsl:param name="r" tunnel="yes"/>{{$p}}{{$q}}{{$r}}{last}</xsl:template>
               <xsl:template match="/"><out><xsl:variable name="v"><xsl:call-template name="a"><xsl:with-param name="p" tunnel="yes" select="'p'"/></xsl:call-template></xsl:variable>{{$v}}</out></xsl:template>"#
        )
    };
    assert_eq!(run(&templates(""), "<a/>"), "<out>pqrp-r</out>");
    let written = r#"<xsl:result-document href="x.xml"><x/></xsl:result-document>"#;
    assert_eq!(error(&templates(written), "<a/>"), "XTDE1480");
}

#[test]
fn on_completion_has_no_focus() {
    // The context item is absent in xsl:on-completion (XPDY0002).
    let body = r#"<xsl:template match="/"><xsl:iterate select="1 to 3"><xsl:on-completion><xsl:value-of select="."/></xsl:on-completion>{.}</xsl:iterate></xsl:template>"#;
    assert_eq!(error(body, "<a/>"), "XPDY0002");
    let body = r#"<xsl:template match="/"><xsl:iterate select="1 to 3"><xsl:param name="n" select="0"/><xsl:on-completion>{$n}</xsl:on-completion><xsl:next-iteration><xsl:with-param name="n" select="$n + ."/></xsl:next-iteration></xsl:iterate></xsl:template>"#;
    assert_eq!(run(body, "<a/>"), "6");
}

#[test]
fn a_global_variable_s_name_bound_again_in_its_declaration() {
    // `for`, `let`, a quantifier and the parameter of an inline function
    // bind the name anew, so the reference is not to the global variable.
    let body = r#"<xsl:variable name="i" select="for $i in 1 to 3 return $i * 2"/>
        <xsl:variable name="j" select="let $j := 5, $j := $j + 1 return $j"/>
        <xsl:variable name="k" select="some $k in (1, 2) satisfies $k = 2"/>
        <xsl:variable name="f" select="function($f) { $f + 1 }"/>
        <xsl:variable name="g" select="(1 to 3)[for $g in . return $g mod 2 = 1]"/>
        <xsl:template match="/">{$i}|{$j}|{$k}|{$f(1)}|{$g}</xsl:template>"#;
    assert_eq!(run(body, "<a/>"), "2 4 6|6|true|2|1 3");
    // So do a local variable and a parameter of xsl:iterate, for what
    // follows them.
    let body = r#"<xsl:variable name="v"><xsl:variable name="v" select="1"/><b><xsl:value-of select="$v + 1"/></b></xsl:variable>
        <xsl:variable name="n"><xsl:iterate select="1 to 3"><xsl:param name="n" select="0"/><xsl:on-completion>{$n}</xsl:on-completion><xsl:next-iteration><xsl:with-param name="n" select="$n + ."/></xsl:next-iteration></xsl:iterate></xsl:variable>
        <xsl:template match="/">{$v}|{$n}</xsl:template>"#;
    assert_eq!(run(body, "<a/>"), "2|6");
    // A name bound that way makes no dependency between two global
    // variables: $a does not need $b here.
    let body = r#"<xsl:variable name="a" select="for $b in 1 to 2 return $b"/>
        <xsl:variable name="b" select="$a ! (. * 10)"/>
        <xsl:template match="/">{$a}|{$b}</xsl:template>"#;
    assert_eq!(run(body, "<a/>"), "1 2|10 20");
    // Outside the part the binding governs, the name is the global
    // variable, which is not in scope in its own declaration.
    for select in [
        "(for $v in 1 return $v), $v",
        "let $v := $v return 1",
        "some $v in $v satisfies true()",
        "function($x) { $v }",
    ] {
        let body = format!(
            r#"<xsl:variable name="v" select="{select}"/><xsl:template match="/">x</xsl:template>"#
        );
        assert_eq!(error(&body, "<a/>"), "XPST0008", "{select}");
    }
    let body = r#"<xsl:variable name="w"><xsl:value-of select="$w"/><xsl:variable name="w" select="1"/></xsl:variable>
        <xsl:template match="/">x</xsl:template>"#;
    assert_eq!(error(body, "<a/>"), "XPST0008");
    let body = r#"<xsl:variable name="w"><b><xsl:variable name="w" select="1"/></b><xsl:value-of select="$w"/></xsl:variable>
        <xsl:template match="/">x</xsl:template>"#;
    assert_eq!(error(body, "<a/>"), "XPST0008");
    // A circle through a reference that is free stays one.
    let body = r#"<xsl:variable name="p" select="$q"/>
        <xsl:variable name="q" select="for $x in 1 return $p"/>
        <xsl:template match="/">{$p}</xsl:template>"#;
    assert_eq!(error(body, "<a/>"), "XTDE0640");
}

#[test]
fn error_codes_of_the_xslt_specification() {
    // A global variable used in its own declaration is out of scope.
    assert_eq!(
        error(
            r#"<xsl:variable name="v" select="$v"/><xsl:template match="/">{$v}</xsl:template>"#,
            "<a/>"
        ),
        "XPST0008"
    );
    // An unknown collation in xsl:sort and in xsl:for-each-group.
    assert_eq!(
        error(
            r#"<xsl:template match="/"><xsl:for-each select="a"><xsl:sort select="." collation="urn:none"/>{.}</xsl:for-each></xsl:template>"#,
            "<a/>"
        ),
        "XTDE1035"
    );
    assert_eq!(
        error(
            r#"<xsl:template match="/"><xsl:for-each-group select="a" group-by="." collation="urn:none">{.}</xsl:for-each-group></xsl:template>"#,
            "<a/>"
        ),
        "XTDE1110"
    );
    // A sort `lang` that is not a language code, computed (fixed, it is
    // XTSE0020), and a `terminate` that is neither yes nor no.
    assert_eq!(
        error(
            r#"<xsl:template match="/"><xsl:for-each select="a"><xsl:sort select="." lang="{concat('x', '_y')}"/>{.}</xsl:for-each></xsl:template>"#,
            "<a/>"
        ),
        "XTDE0030"
    );
    assert_eq!(
        error(
            r#"<xsl:param name="t" select="'maybe'"/><xsl:template match="/"><xsl:message terminate="{$t}"/></xsl:template>"#,
            "<a/>"
        ),
        "XTDE0030"
    );
    // Children of xsl:analyze-string out of order.
    assert_eq!(
        error(
            r#"<xsl:template match="/"><xsl:analyze-string select="'a'" regex="a"><xsl:non-matching-substring/><xsl:matching-substring/></xsl:analyze-string></xsl:template>"#,
            "<a/>"
        ),
        "XTSE0010"
    );
}

#[test]
fn global_context_item_declarations() {
    let gci = |decl: &str| format!(r#"{decl}<xsl:template match="/">ok</xsl:template>"#);
    assert_eq!(
        error(
            &gci(r#"<xsl:global-context-item use="absent" as="node()"/>"#),
            "<a/>"
        ),
        "XTSE3089"
    );
    assert_eq!(
        error(
            &gci(r#"<xsl:global-context-item/><xsl:global-context-item/>"#),
            "<a/>"
        ),
        "XTSE3087"
    );
    assert_eq!(
        error(
            &gci(r#"<xsl:global-context-item as="document-node(element(b))"/>"#),
            "<a/>"
        ),
        "XTTE0590"
    );
    assert_eq!(
        run(
            &gci(r#"<xsl:global-context-item as="document-node(element(a))"/>"#),
            "<a/>"
        ),
        "ok"
    );
    let body = r#"<xsl:global-context-item use="required"/><xsl:template name="xsl:initial-template">ok</xsl:template>"#;
    assert_eq!(error(body, ""), "XTDE3086");
}

#[test]
fn parentless_nodes_match_single_step_patterns() {
    // A parentless element matches a one-step pattern with predicates,
    // but not a pattern that names its parent (section 5.5.3).
    let body = r#"<xsl:variable name="e" as="element()"><b x="1"/></xsl:variable><xsl:template match="/"><xsl:apply-templates select="$e"/><xsl:apply-templates select="$e" mode="p"/></xsl:template><xsl:template match="b[@x = 1]">yes</xsl:template><xsl:template match="b">no</xsl:template><xsl:template match="a/b" mode="p">parent</xsl:template><xsl:template match="b" mode="p">alone</xsl:template>"#;
    assert_eq!(run(body, "<a/>"), "yesalone");
}

#[test]
fn pattern_predicates_by_position_and_not() {
    // Predicates that do not depend on position test the node alone;
    // positional ones still count its siblings.
    let body = r#"<xsl:template match="/"><xsl:apply-templates select="a/*"/></xsl:template><xsl:template match="b[@x = '1']" priority="3">x</xsl:template><xsl:template match="b[2]" priority="2">2</xsl:template><xsl:template match="b[last()]" priority="2">L</xsl:template><xsl:template match="*[self::c or ../@k]">c</xsl:template><xsl:template match="b[c]">n</xsl:template><xsl:template match="*">.</xsl:template>"#;
    assert_eq!(
        run(body, r#"<a k="1"><b/><b/><b x="1"/><b><c/></b><b/></a>"#),
        "c2xnL"
    );
    assert_eq!(run(body, r#"<a><b/><b/><b><c/></b><c/></a>"#), ".2Lc");
}

#[test]
fn parameter_and_instruction_error_codes() {
    let main = |decls: &str, body: &str| {
        format!(r#"{decls}<xsl:template match="/">{body}</xsl:template>"#)
    };
    // A default that does not convert to the parameter's type is
    // XTTE0600; a parameter whose type excludes the empty sequence and
    // that has no default must be supplied (XTDE0700).
    let typed = r#"<xsl:template match="a"><xsl:param name="p" as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema" select="3.5"/>{$p}</xsl:template>"#;
    assert_eq!(
        error(&main(typed, r#"<xsl:apply-templates select="a"/>"#), "<a/>"),
        "XTTE0600"
    );
    let mandatory = r#"<xsl:template match="a"><xsl:param name="p" as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>{$p}</xsl:template>"#;
    assert_eq!(
        error(
            &main(mandatory, r#"<xsl:apply-templates select="a"/>"#),
            "<a/>"
        ),
        "XTDE0700"
    );
    assert_eq!(
        run(
            &main(
                mandatory,
                r#"<xsl:apply-templates select="a"><xsl:with-param name="p" select="7"/></xsl:apply-templates>"#
            ),
            "<a/>"
        ),
        "7"
    );
    assert_eq!(
        error(
            &main(
                r#"<xsl:param name="g" as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>"#,
                "{$g}"
            ),
            "<a/>"
        ),
        "XTDE0700"
    );
    // ... and in xsl:iterate it is a static error.
    assert_eq!(
        error(
            &main(
                "",
                r#"<xsl:iterate select="1 to 3"><xsl:param name="p" as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>{.}</xsl:iterate>"#
            ),
            "<a/>"
        ),
        "XTSE3520"
    );
    // xsl:map takes only maps, with distinct keys.
    assert_eq!(
        error(
            &main(
                "",
                r#"<xsl:variable name="m" as="map(*)"><xsl:map><xsl:sequence select="1"/></xsl:map></xsl:variable>{count($m)}"#
            ),
            "<a/>"
        ),
        "XTTE3375"
    );
    assert_eq!(
        error(
            &main(
                "",
                r#"<xsl:variable name="m" as="map(*)"><xsl:map><xsl:map-entry key="1" select="1"/><xsl:map-entry key="1" select="2"/></xsl:map></xsl:variable>{count($m)}"#
            ),
            "<a/>"
        ),
        "XTDE3365"
    );
    // xsl:copy copies at most one selected item.
    assert_eq!(
        error(&main("", r#"<xsl:copy select="(r, r)"/>"#), "<r/>"),
        "XTTE3180"
    );
    // Functions that have no value in a pattern.
    assert_eq!(
        error(
            r#"<xsl:template match="*[empty(current-group())]"/>"#,
            "<a/>"
        ),
        "XTSE1060"
    );
    assert_eq!(
        error(
            r#"<xsl:template match="*[empty(current-merge-key())]"/>"#,
            "<a/>"
        ),
        "XTSE3500"
    );
    // Static checks of attributes and content.
    assert_eq!(
        error(r#"<xsl:template match="a" priority="2.0e2"/>"#, "<a/>"),
        "XTSE0530"
    );
    assert_eq!(
        error(
            &main(r#"<xsl:output name="o" method="your::xml"/>"#, "ok"),
            "<a/>"
        ),
        "XTSE1570"
    );
    assert_eq!(
        error(
            &main(
                r#"<xsl:strip-space elements="*" xml:space="preserve"> </xsl:strip-space>"#,
                "ok"
            ),
            "<a/>"
        ),
        "XTSE0260"
    );
    assert_eq!(
        error(
            &main("", r#"<xsl:analyze-string select="'a'" regex="a"/>"#),
            "<a/>"
        ),
        "XTSE1130"
    );
}

#[test]
fn xsl_evaluate_compiles_its_target_expression() {
    let main = |body: &str| format!(r#"<xsl:template match="/">{body}</xsl:template>"#);
    // Parameters, from xsl:with-param and with-params; with-params wins.
    assert_eq!(
        run(
            &main(
                r#"<xsl:evaluate xpath="'$a + $b'" with-params="map { QName('', 'b'): 10 }"><xsl:with-param name="a" select="1"/><xsl:with-param name="b" select="2"/></xsl:evaluate>"#
            ),
            "<a/>"
        ),
        "11"
    );
    // The context item, and the namespaces of the element.
    assert_eq!(
        run(
            &main(r#"<xsl:evaluate xpath="'string(p:b/@n)'" context-item="*" xmlns:p="urn:p"/>"#),
            r#"<a xmlns:q="urn:p"><q:b n="x"/></a>"#
        ),
        "x"
    );
    // Without a context item the focus is absent.
    assert_eq!(
        error(&main(r#"<xsl:evaluate xpath="'.'"/>"#), "<a/>"),
        "XPDY0002"
    );
    // Public stylesheet functions can be called; private ones cannot.
    let functions = r#"<xsl:function name="f:pub" visibility="public" xmlns:f="urn:f"><xsl:param name="x"/><xsl:sequence select="$x * 2"/></xsl:function><xsl:function name="f:priv" xmlns:f="urn:f"><xsl:param name="x"/><xsl:sequence select="$x"/></xsl:function>"#;
    assert_eq!(
        run(
            &format!(
                "{functions}{}",
                main(r#"<xsl:evaluate xpath="'f:pub(21)'" xmlns:f="urn:f"/>"#)
            ),
            "<a/>"
        ),
        "42"
    );
    assert_eq!(
        error(
            &format!(
                "{functions}{}",
                main(r#"<xsl:evaluate xpath="'f:priv(21)'" xmlns:f="urn:f"/>"#)
            ),
            "<a/>"
        ),
        "XTDE3160"
    );
    // A target expression that is not XPath, and a context of two items.
    assert_eq!(
        error(&main(r#"<xsl:evaluate xpath="'1 +'"/>"#), "<a/>"),
        "XTDE3160"
    );
    assert_eq!(
        error(
            &main(r#"<xsl:evaluate xpath="'.'" context-item="(1, 2)"/>"#),
            "<a/>"
        ),
        "XTTE3210"
    );
    // The result converts to the `as` type.
    assert_eq!(
        error(
            &main(
                r#"<xsl:evaluate xpath="'(1, 2)'" as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>"#
            ),
            "<a/>"
        ),
        "XPTY0004"
    );
}

#[test]
fn function_lookup_in_xsl_evaluate_finds_the_xslt_functions() {
    // Decision `evaluate-function-lookup`: the target expression cannot
    // call an XSLT function by name (section 10.4.1), and can look one
    // up, as an expression of the stylesheet can.
    const FN: &str = "http://www.w3.org/2005/xpath-functions";
    let main = |xpath: &str| {
        format!(
            r#"<xsl:key name="by-id" match="b" use="@id"/>
               <xsl:function name="f:priv" xmlns:f="urn:f"><xsl:param name="x"/><xsl:sequence select="$x"/></xsl:function>
               <xsl:template match="/"><out><xsl:evaluate xpath="{xpath}" context-item="."/></out></xsl:template>"#
        )
    };
    let lookup =
        |name: &str, arity: u32| format!("function-lookup(QName('{FN}', '{name}'), {arity})");
    let source = r#"<a><b id="x">found</b></a>"#;
    // By name the function is not there: a static error of the target.
    assert_eq!(
        error(&main("&quot;system-property('xsl:version')&quot;"), source),
        "XTDE3160"
    );
    assert_eq!(
        run(
            &main(&format!(
                "&quot;{}('xsl:version')&quot;",
                lookup("system-property", 1)
            )),
            source
        ),
        "<out>3.0</out>"
    );
    // One that reads the stylesheet: a key, searched in the document
    // given as the third argument.
    assert_eq!(
        run(
            &main(&format!(
                "&quot;string({}('by-id', 'x', /))&quot;",
                lookup("key", 3)
            )),
            source
        ),
        "<out>found</out>"
    );
    // `document` is found; what it reads is up to the host, which has
    // no documents here.
    assert_eq!(
        error(
            &main(&format!(
                "&quot;{}('file:///s/none.xml')&quot;",
                lookup("document", 1)
            )),
            source
        ),
        "FODC0002"
    );
    // A function whose focus a function item does not have fails when
    // called, as it does when looked up in the stylesheet.
    assert_eq!(
        error(
            &main(&format!("&quot;{}()&quot;", lookup("current", 0))),
            source
        ),
        "XTDE1360"
    );
    // The standard functions are found as before, and what is not a
    // function is not found: no arity that the function lacks, no
    // private function of the stylesheet, nothing in another namespace.
    assert_eq!(
        run(
            &main(&format!("&quot;{}(-2)&quot;", lookup("abs", 1))),
            source
        ),
        "<out>2</out>"
    );
    for missing in [
        lookup("system-property", 3),
        lookup("no-such-function", 1),
        "function-lookup(QName('urn:f', 'priv'), 1)".to_owned(),
        "function-lookup(QName('urn:other', 'document'), 1)".to_owned(),
    ] {
        assert_eq!(
            run(&main(&format!("&quot;exists({missing})&quot;")), source),
            "<out>false</out>",
            "{missing}"
        );
    }
}

#[test]
fn copied_elements_keep_the_namespaces_asked_for() {
    let body = r#"
        <xsl:variable name="inner"><r xmlns="uri:r" xmlns:s="uri:s"/></xsl:variable>
        <xsl:template match="/">
          <!-- inherit-namespaces="no": the copy does not get d. -->
          <xsl:variable name="v">
            <c xmlns:d="uri:d" xsl:inherit-namespaces="no"><xsl:copy-of select="$inner/*"/></c>
          </xsl:variable>
          <!-- copy-namespaces="no": the copy loses s, and inherits d. -->
          <xsl:variable name="w">
            <c xmlns:d="uri:d"><xsl:copy-of select="$inner/*" copy-namespaces="no"/></c>
          </xsl:variable>
          <!-- xsl:copy with inherit-namespaces="no". -->
          <xsl:variable name="y">
            <xsl:for-each select="$w/*">
              <xsl:copy inherit-namespaces="no"><xsl:copy-of select="$inner/*"/></xsl:copy>
            </xsl:for-each>
          </xsl:variable>
          <!-- A prefixed literal element has the default namespace too. -->
          <xsl:variable name="x"><a xmlns="uri:a"><b:b xmlns:b="uri:b"/></a></xsl:variable>
          <out v="{sort(in-scope-prefixes($v//*:r))}" w="{sort(in-scope-prefixes($w//*:r))}"
               y="{sort(in-scope-prefixes($y//*:r))}" x="{namespace-uri-for-prefix('', $x//*:b)}"/>
        </xsl:template>
    "#;
    assert_eq!(
        run(body, "<a/>"),
        r#"<out v=" s xml" w=" d xml" y=" s xml" x="uri:a"/>"#
    );
}

#[test]
fn xml_base_in_the_stylesheet_sets_the_static_base_uri() {
    let body = r#"
        <xsl:template match="/" xml:base="http://example.com/t/">
          <xsl:variable name="v" xml:base="v/"><e/></xsl:variable>
          <out r="{resolve-uri('a')}" v="{base-uri($v)}" e="{base-uri($v/e)}"/>
        </xsl:template>
    "#;
    assert_eq!(
        run(body, "<a/>"),
        r#"<out r="http://example.com/t/a" v="http://example.com/t/v/" e="http://example.com/t/v/"/>"#
    );
}

#[test]
fn the_result_tree_takes_the_item_separator() {
    let body = r#"
        <xsl:output method="text" item-separator="&#x0a;"/>
        <xsl:template match="/"><xsl:sequence select="1 to 3, 'x'"/></xsl:template>
    "#;
    let text = format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let tree = parse_source(
        b"<a/>".as_slice(),
        ParseOptions::default(),
        &SpaceRules::of(&s),
    )
    .unwrap();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        ..TransformOptions::default()
    };
    let result = transform(&s, options).unwrap();
    let params = result.output.unwrap();
    assert_eq!(
        urdr_xml_serialize::serialize(&result.principal, &params).unwrap(),
        "1\n2\n3\nx"
    );
}

#[test]
fn a_snapshot_keeps_copies_of_the_ancestors() {
    let body = r#"
        <xsl:template match="/">
          <xsl:variable name="s" select="snapshot(//c)"/>
          <xsl:variable name="t" select="snapshot(//c/@id)"/>
          <out>
            <xsl:value-of select="string-join($s/ancestor::*/name(), ' '),
              $s/../@k, $s/ancestor::* intersect //*, name($t/..), $t,
              $s is //c, count(snapshot((1, //c)))" separator="|"/>
          </out>
        </xsl:template>
    "#;
    let text = format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let tree = parse_source(
        br#"<a><x/><b k="v"><y/><c id="i">t</c></b></a>"#.as_slice(),
        ParseOptions::default(),
        &SpaceRules::of(&s),
    )
    .unwrap();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        ..TransformOptions::default()
    };
    let result = transform(&s, options).unwrap();
    assert_eq!(
        urdr_xml_serialize::serialize(&result.principal, &result.output.unwrap()).unwrap(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><out>a b|v|c|i|false|2</out>"
    );
}

#[test]
fn copies_are_new_nodes_where_they_are_kept() {
    // A copy kept in a variable with `as` has no parent.
    let body = r#"
        <xsl:variable name="orphan" as="element()"><xsl:copy-of select="/*"/></xsl:variable>
        <xsl:template match="/"><r a="{path($orphan)}" b="{exists($orphan/..)}"/></xsl:template>
    "#;
    assert_eq!(
        run(body, "<doc><in/></doc>"),
        r#"<r a="Q{http://www.w3.org/2005/xpath-functions}root()" b="false"/>"#
    );
}

#[test]
fn xslt_functions_by_reference() {
    let body = r#"
        <xsl:template match="/">
          <r a="{function-lookup(QName('http://www.w3.org/2005/xpath-functions', 'system-property'), 1)('xsl:version')}"
             b="{count(available-system-properties#0())}">
            <xsl:analyze-string select="'ab'" regex="(a)">
              <xsl:matching-substring><xsl:variable name="g" select="regex-group#1"/>[{$g(1)}]</xsl:matching-substring>
            </xsl:analyze-string>
          </r>
        </xsl:template>
    "#;
    assert_eq!(run(body, "<a/>"), r#"<r a="3.0" b="14">[]</r>"#);
    let body = r#"
        <xsl:variable name="f" select="current-group#0"/>
        <xsl:template match="/">
          <xsl:for-each-group select="1 to 4" group-by=". mod 2">{$f()}</xsl:for-each-group>
        </xsl:template>
    "#;
    assert_eq!(error(body, "<a/>"), "XTDE1061");
    // `key` by reference: with two arguments it searches the document of
    // the context item the reference was made with.
    let body = r#"
        <xsl:key name="by-id" match="b" use="@id"/>
        <xsl:template match="/">
          <xsl:variable name="two" select="key#2"/>
          <xsl:variable name="three"
              select="function-lookup(QName('http://www.w3.org/2005/xpath-functions', 'key'), 3)"/>
          <xsl:variable name="uri" select="current-output-uri#0"/>
          <r two="{(1 to 2) ! $two('by-id', 'x')}" three="{$three('by-id', 'y', /)}"
             uri="{count($uri())}"/>
        </xsl:template>
    "#;
    assert_eq!(
        run(body, r#"<a><b id="x">X</b><b id="y">Y</b></a>"#),
        r#"<r two="X X" three="Y" uri="0"/>"#
    );
}

#[test]
fn simple_content_merges_adjacent_text() {
    let body = r#"
        <xsl:function name="f:t" xmlns:f="f" as="item()*">
          <xsl:sequence>a</xsl:sequence><xsl:sequence>b</xsl:sequence>
        </xsl:function>
        <xsl:template match="/" xmlns:f="f">
          <r a="{f:t()}"><xsl:value-of select="f:t()"/>|<xsl:sequence>{f:t()}</xsl:sequence><xsl:comment>{f:t()}<xsl:sequence select="1, 2"/></xsl:comment></r>
        </xsl:template>
    "#;
    // Simple content first merges adjacent text nodes, then joins what
    // is left with spaces: in attribute value templates too (section
    // 5.6.1 converts their values by the rules of 5.7.2).
    assert_eq!(
        run(body, "<a/>"),
        "<r xmlns:f=\"f\" a=\"ab\">ab|ab<!--ab 1 2--></r>"
    );
}

#[test]
fn patterns_match_in_trees_without_a_document() {
    let body = r#"
        <xsl:variable name="nodes" as="element()"><x><a>1</a><z><b>2</b></z></x></xsl:variable>
        <xsl:template match="/"><r><xsl:apply-templates select="$nodes"/></r></xsl:template>
        <xsl:template match="x/(child::a|descendant::b)/text()">[{.}]</xsl:template>
    "#;
    assert_eq!(run(body, "<a/>"), "<r>[1][2]</r>");
}

#[test]
fn all_modes_include_modes_only_applied() {
    let body = r##"
        <xsl:template match="/"><r><xsl:apply-templates mode="m"/></r></xsl:template>
        <xsl:template match="a" mode="#all">A</xsl:template>
    "##;
    assert_eq!(run(body, "<a/>"), "<r>A</r>");
}

#[test]
fn sort_keys_see_the_input_focus_and_case_order() {
    let body = r#"
        <xsl:template match="/">
          <r>
            <xsl:for-each select="*/*"><xsl:sort select="position()" order="descending"/>{.}</xsl:for-each>|<xsl:for-each select="*/*"><xsl:sort select="." case-order="lower-first"/>{.}</xsl:for-each>|<xsl:for-each select="*/*"><xsl:sort select="." case-order="upper-first"/>{.}</xsl:for-each>
          </r>
        </xsl:template>
    "#;
    assert_eq!(
        run(body, "<l><i>b</i><i>B</i><i>a</i></l>"),
        "<r>aBb|abB|aBb</r>"
    );
}

#[test]
fn grouping_many_items_by_key() {
    // One pass over the items: 20,000 items in 10,000 groups.
    let body = r#"
        <xsl:template match="/">
          <r><xsl:for-each-group select="1 to 20000" group-by=". mod 10000">
            <xsl:if test="count(current-group()) ne 2">bad</xsl:if>
          </xsl:for-each-group>{count(distinct-values((1 to 20000) ! (. mod 10000)))}</r>
        </xsl:template>
    "#;
    assert_eq!(run(body, "<a/>"), "<r>10000</r>");
}

#[test]
fn groups_by_key_and_by_adjacent_keys() {
    // With the codepoint collation one built-in function finds the
    // groups; a named collation and composite `group-by` keys use
    // generated code.
    let source = r#"<l><i k="b" n="1">1</i><i k="a" n="1.0">2</i><i k="b" n="2">3</i><i k="b" n="2">4</i><i k="a" n="1">5</i><i n="3">6</i></l>"#;
    let grouped = |attributes: &str, sort: &str| {
        let body = format!(
            r#"<xsl:template match="/"><out><xsl:for-each-group select="//i" {attributes}>{sort}<g k="{{current-grouping-key()}}" p="{{position()}}/{{last()}}">{{current-group()}}</g></xsl:for-each-group></out></xsl:template>"#
        );
        run(&body, source)
            .replace("<out>", "")
            .replace("</out>", "")
            .replace("</g>", "|")
            .replace("<g k=\"", "")
            .replace("\" p=\"", " ")
            .replace("\">", ": ")
    };
    let codepoint = "http://www.w3.org/2005/xpath-functions/collation/codepoint";
    let by_k = "b 1/2: 1 3 4|a 2/2: 2 5|";
    assert_eq!(grouped(r#"group-by="@k""#, ""), by_k);
    assert_eq!(
        grouped(&format!(r#"group-by="@k" collation="{codepoint}""#), ""),
        by_k
    );
    assert_eq!(
        grouped(
            &format!(r#"group-by="@k" collation="{{'{codepoint}'}}""#),
            ""
        ),
        by_k
    );
    assert_eq!(
        grouped(
            r#"group-by="@k""#,
            r#"<xsl:sort select="current-grouping-key()"/>"#
        ),
        "a 1/2: 2 5|b 2/2: 1 3 4|"
    );
    assert_eq!(
        grouped(
            r#"group-by="@k""#,
            r#"<xsl:sort select="count(current-group())" order="descending"/>"#
        ),
        by_k
    );
    // An item is in the group of each of its keys; untyped keys are
    // strings, so `1` and `1.0` are two keys.
    assert_eq!(
        grouped(r#"group-by="@k, @n, @n""#, ""),
        "b 1/6: 1 3 4|1 2/6: 1 5|a 3/6: 2 5|1.0 4/6: 2|2 5/6: 3 4|3 6/6: 6|"
    );
    assert_eq!(
        grouped(
            r#"group-by="Q{http://www.w3.org/2001/XMLSchema}decimal(@n)""#,
            ""
        ),
        "1 1/3: 1 2 5|2 2/3: 3 4|3 3/3: 6|"
    );
    assert_eq!(
        grouped(r#"group-by="@k, @n" composite="yes""#, ""),
        "b 1 1/5: 1|a 1.0 2/5: 2|b 2 3/5: 3 4|a 1 4/5: 5|3 5/5: 6|"
    );
    let adjacent = "1 1/5: 1|1.0 2/5: 2|2 3/5: 3 4|1 4/5: 5|3 5/5: 6|";
    assert_eq!(grouped(r#"group-adjacent="@n""#, ""), adjacent);
    assert_eq!(
        grouped(
            &format!(r#"group-adjacent="@n" collation="{codepoint}""#),
            ""
        ),
        adjacent
    );
    assert_eq!(
        grouped(r#"group-adjacent="number(@n)""#, ""),
        "1 1/4: 1 2|2 2/4: 3 4|1 3/4: 5|3 4/4: 6|"
    );
    assert_eq!(
        grouped(r#"group-adjacent="@k, number(@n)" composite="yes""#, ""),
        "b 1 1/5: 1|a 1 2/5: 2|b 2 3/5: 3 4|a 1 4/5: 5|3 5/5: 6|"
    );
    assert_eq!(
        grouped(
            r#"group-adjacent="number(@n)""#,
            r#"<xsl:sort select="current-grouping-key()" order="descending"/>"#
        ),
        "3 1/4: 6|2 2/4: 3 4|1 3/4: 1 2|1 4/4: 5|"
    );
    // A group-adjacent key that is not one value.
    let none = r#"<xsl:template match="/"><xsl:for-each-group select="//i" group-adjacent="@k">x</xsl:for-each-group></xsl:template>"#;
    assert_eq!(error(none, source), "XTTE1100");
}

#[test]
fn a_key_that_is_always_one_value_groups_as_any_other_key() {
    // A key such as `string(@k)` is one atomic value for every item, and
    // the keys are then handed over as they are, with no array for each
    // item. The groups are the ones the same key gives when written so
    // that this cannot be seen (`(key)[true()]`).
    let source = r#"<l><i k="b" n="1">1</i><i k="a" n="1.0">2</i><i k="B" n="2">3</i><i k="b" n="2">4</i><i k="a" n="1">5</i><i n="3">6</i></l>"#;
    let grouped = |attributes: &str| {
        let body = format!(
            r#"<xsl:function name="my:string" xmlns:my="urn:my"><xsl:param name="i"/><xsl:sequence select="$i/@k/string()"/></xsl:function>
<xsl:template match="/" xmlns:my="urn:my" exclude-result-prefixes="my"><out><xsl:for-each-group select="//i" {attributes}><g k="{{current-grouping-key()}}" p="{{position()}}/{{last()}}">{{current-group()}}</g></xsl:for-each-group></out></xsl:template>"#
        );
        run_with(&body, source, TransformOptions::default()).map(|out| {
            out.replace("<out>", "")
                .replace("</out>", "")
                .replace("</g>", "|")
                .replace("<g k=\"", "")
                .replace("\" p=\"", " ")
                .replace("\">", ": ")
        })
    };
    let keys = [
        "string(@k)",
        "lower-case(@k)",
        "upper-case(substring(@k, 1, 1))",
        "normalize-space(concat(@k, ' ', @n))",
        "@k || '-' || @n",
        "count(@k)",
        "string-length(@n)",
        "@k = 'b'",
        "@n > 1 or not(@k)",
        "number(@n)",
        "number(@k)",
        "position()",
        "last()",
        "local-name()",
        "namespace-uri()",
        "'one'",
        "(1)",
        "exists(@k)",
        "translate(@k, 'b', 'a')",
        "string-join((@k, @n), '/')",
    ];
    for key in keys {
        for how in ["group-by", "group-adjacent"] {
            let plain = grouped(&format!(r#"{how}="{key}""#));
            let hidden = grouped(&format!(r#"{how}="({key})[true()]""#));
            assert!(plain.is_ok(), "{how} {key}: {plain:?}");
            assert_eq!(plain, hidden, "{how} {key}");
        }
    }
    assert_eq!(
        grouped(r#"group-by="lower-case(@k)""#).unwrap(),
        "b 1/3: 1 3 4|a 2/3: 2 5| 3/3: 6|"
    );
    assert_eq!(
        grouped(r#"group-adjacent="lower-case(@k)""#).unwrap(),
        "b 1/5: 1|a 2/5: 2|b 3/5: 3 4|a 4/5: 5| 5/5: 6|"
    );
    assert_eq!(
        grouped(r#"group-by="count(@k)""#).unwrap(),
        "1 1/2: 1 2 3 4 5|0 2/2: 6|"
    );
    // NaN is one key, as `fn:distinct-values` has it.
    assert_eq!(
        grouped(r#"group-by="number(@k)""#).unwrap(),
        "NaN 1/1: 1 2 3 4 5 6|"
    );
    // A stylesheet function with the name of a standard one may give no
    // value or several: its keys are not taken for one value each.
    assert_eq!(
        grouped(r#"group-by="my:string(.)""#).unwrap(),
        "b 1/3: 1 4|a 2/3: 2 5|B 3/3: 3|"
    );
    assert_eq!(
        grouped(r#"group-adjacent="my:string(.)""#).unwrap_err(),
        "XTTE1100"
    );
    // With `composite`, the key is the whole sequence either way.
    assert_eq!(
        grouped(r#"group-by="string(@k)" composite="yes""#).unwrap(),
        "b 1/4: 1 4|a 2/4: 2 5|B 3/4: 3| 4/4: 6|"
    );
    // An error in the key is the error of the instruction.
    assert_eq!(
        grouped(r#"group-by="string(error(QName('urn:e', 'e:KEY')))""#).unwrap_err(),
        "KEY"
    );
}

#[test]
fn shallow_copy_copies_whole_what_no_rule_matches_inside() {
    // An element in which no rule of a shallow-copy mode can match is
    // copied in one step. The result is the one the rule gives node by
    // node, which a rule that names no element (and matches nothing)
    // brings back.
    let source = r#"<r xmlns:p="urn:p" xml:base="http://example.com/b/"><a x="1" p:y="2"><p:b xmlns:q="urn:q" xml:base="sub/">t<!--c--><?pi d?><c xmlns="" z="3"><d/>u</c></p:b><c/></a><e xmlns="urn:d"><f/><c xmlns=""><g/></c></e>tail</r>"#;
    let out = |rules: &str| {
        let body = format!(
            r#"<xsl:mode name="m" on-no-match="shallow-copy"/>{rules}
<xsl:template match="/" xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xsl:variable name="t"><xsl:apply-templates select="node()" mode="m"><xsl:with-param name="tp" select="'T'" tunnel="yes"/></xsl:apply-templates></xsl:variable>
  <out>
    <final><xsl:apply-templates select="node()" mode="m"/></final>
    <temp><xsl:copy-of select="$t"/></temp>
    <facts n="{{count($t//node())}} {{count($t//@*)}}" base="{{distinct-values($t//* ! base-uri(.))}}"
           untyped="{{distinct-values(($t//* ! (. instance of element(*, xs:untyped)), $t//@* ! (. instance of attribute(*, xs:untypedAtomic))))}}"
           prefixes="{{$t//* ! string-join(sort(in-scope-prefixes(.)), ',')}}"
           fresh="{{empty($t//node() intersect //node())}} {{$t/*/.. instance of document-node()}}"/>
    <leaf><xsl:apply-templates select="//a/@x, //comment(), //d" mode="m"/></leaf>
  </out>
</xsl:template>"#
        );
        run(&body, source)
    };
    let guard = r#"<xsl:template match="text()[false()]" mode="m"/>"#;
    let named = r#"<xsl:template match="c" mode="m"><xsl:param name="tp" tunnel="yes"/><C p="{position()}/{last()}" t="{$tp}"><xsl:apply-templates select="@*, node()" mode="m"/></C></xsl:template>"#;
    let absent = r#"<xsl:template match="zzz | p:zzz" mode="m" xmlns:p="urn:p">no</xsl:template>"#;
    let five = r#"<xsl:template match="c | k1 | k2 | k3 | k4" mode="m"><C/></xsl:template>"#;
    for rules in ["", named, absent, five] {
        assert_eq!(out(rules), out(&format!("{rules}{guard}")), "{rules}");
    }
    // Nothing matches: every node is copied, none is the source's.
    let whole = out("");
    assert!(whole.contains(r#"fresh="true true""#), "{whole}");
    assert!(whole.contains(r#"<c z="3"><d/>u</c>"#), "{whole}");
    // A rule for `c` is applied at every depth, with its tunnel
    // parameter and its position among its siblings.
    let with_c = out(named);
    assert_eq!(with_c.matches("<C ").count(), 6, "{with_c}");
    assert!(
        with_c.contains(r#"<C p="5/5" t="T" z="3"><d/>u</C>"#),
        "{with_c}"
    );
}

#[test]
fn xslt_error_codes_for_engine_errors() {
    let doc_attr = r#"<xsl:template match="/"><xsl:document><xsl:attribute name="a"/></xsl:document></xsl:template>"#;
    assert_eq!(error(doc_attr, "<a/>"), "XTDE0420");
    let default_ns = r#"<xsl:template match="/"><out><xsl:namespace name="">u</xsl:namespace></out></xsl:template>"#;
    assert_eq!(error(default_ns, "<a/>"), "XTDE0440");
    let sort = r#"<xsl:template match="/"><xsl:for-each select="(1, 'a')"><xsl:sort select="."/></xsl:for-each></xsl:template>"#;
    assert_eq!(error(sort, "<a/>"), "XTDE1030");
    let var = r#"<xsl:template match="/"><xsl:variable name="v" as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema">x</xsl:variable>{$v}</xsl:template>"#;
    assert_eq!(error(var, "<a/>"), "XTTE0570");
    let result = r#"<xsl:function name="f:f" xmlns:f="f" as="xs:integer" xmlns:xs="http://www.w3.org/2001/XMLSchema"><xsl:sequence select="'x'"/></xsl:function>
        <xsl:template match="/" xmlns:f="f">{f:f()}</xsl:template>"#;
    assert_eq!(error(result, "<a/>"), "XTTE0780");
    let reserved = r#"<xsl:template match="/"><xsl:element name="a" namespace="http://www.w3.org/2000/xmlns/"/></xsl:template>"#;
    assert_eq!(error(reserved, "<a/>"), "XTDE0835");
}

#[test]
fn static_errors_of_declarations_and_instructions() {
    let xs = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
    // An unknown XSLT instruction without xsl:fallback, even in
    // forwards-compatible mode.
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="22.0"><xsl:template name="main"><xsl:banana/></xsl:template></xsl:stylesheet>"#
    );
    let e =
        read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap_err();
    assert_eq!(e.code(), "XTSE0010");
    let accumulators = r#"<xsl:accumulator name="a" initial-value="0"><xsl:accumulator-rule match="x" select="1"/></xsl:accumulator>
        <xsl:accumulator name="a" initial-value="1"><xsl:accumulator-rule match="x" select="2"/></xsl:accumulator>"#;
    assert_eq!(error(accumulators, "<a/>"), "XTSE3350");
    let collation = r#"<xsl:key name="k" match="*" use="1" collation="http://unknown.example/"/>"#;
    assert_eq!(error(collation, "<a/>"), "XTSE1210");
    let mode = r##"<xsl:accumulator name="a" initial-value="0"><xsl:accumulator-rule match="x" select="1"/></xsl:accumulator>
        <xsl:mode name="m" use-accumulators="a"/><xsl:mode name="m" use-accumulators="#all"/>"##;
    assert_eq!(error(mode, "<a/>"), "XTSE0545");
    // xsl:context-item: a type without occurrence indicator, none with
    // use="absent", and only "required" in a template without a name.
    let occurrence = format!(
        r#"<xsl:template name="t" {xs}><xsl:context-item as="xs:integer?"/></xsl:template>"#
    );
    assert_eq!(error(&occurrence, "<a/>"), "XTSE0020");
    let absent = format!(
        r#"<xsl:template name="t" {xs}><xsl:context-item as="xs:integer" use="absent"/></xsl:template>"#
    );
    assert_eq!(error(&absent, "<a/>"), "XTSE3088");
    let unnamed = r#"<xsl:template match="a"><xsl:context-item use="absent"/></xsl:template>"#;
    assert_eq!(error(unnamed, "<a/>"), "XTSE0020");
    // Patterns: no parenthesized predicate pattern, no `/` before key().
    let predicate = format!(r#"<xsl:template match="(.[. instance of xs:integer])" {xs}/>"#);
    assert_eq!(error(&predicate, "<a/>"), "XTSE0340");
    let rooted = r#"<xsl:key name="k" match="*" use="1"/><xsl:template match="/key('k', 1)//a"/>"#;
    assert_eq!(error(rooted, "<a/>"), "XTSE0340");
    let comment = r#"<xsl:template match="/">{count(1)}</xsl:template><xsl:template match="(: c :) .[. = 'z']"/>"#;
    assert_eq!(run(comment, "<a/>"), "1");
}

#[test]
fn dynamic_errors_of_keys_groups_and_documents() {
    let key = r#"<xsl:key name="k" match="*" use="'v'"/>
        <xsl:template match="/"><xsl:variable name="e" as="element()"><e/></xsl:variable>
        <xsl:for-each select="$e">{count(key('k', 'v'))}</xsl:for-each></xsl:template>"#;
    assert_eq!(error(key, "<a/>"), "XTDE1270");
    let group = r#"<xsl:template match="/"><xsl:for-each-group select="1 to 4" group-starting-with=".[. = 3]">{current-grouping-key()}</xsl:for-each-group></xsl:template>"#;
    assert_eq!(error(group, "<a/>"), "XTDE1071");
    let base = r#"<xsl:variable name="t" as="text()"><xsl:value-of select="'x'"/></xsl:variable>
        <xsl:template match="/">{count(document('a.xml', $t))}</xsl:template>"#;
    assert_eq!(error(base, "<a/>"), "XTDE1162");
    // Without a second argument the node that holds the reference gives
    // the base URI: a text node without a parent has none, and neither
    // has a source that came without an address. An absolute reference
    // needs none, and a string has the stylesheet's.
    let held = r#"<xsl:variable name="t" as="text()"><xsl:value-of select="'a.xml'"/></xsl:variable>
        <xsl:template match="/">{count(document($t))}</xsl:template>"#;
    assert_eq!(error(held, "<a/>"), "XTDE1162");
    let source = r#"<xsl:template match="/">{count(document(a/@href))}</xsl:template>"#;
    assert_eq!(error(source, r#"<a href="a.xml"/>"#), "XTDE1162");
    for reference in ["a/@href", "string(a/@rel)"] {
        let found =
            format!(r#"<xsl:template match="/">{{count(document({reference}))}}</xsl:template>"#);
        // Resolved, and then not among the documents of this host.
        assert_eq!(
            error(&found, r#"<a href="file:///s/other.xml" rel="other.xml"/>"#),
            "FODC0002"
        );
    }
    // current() where there is no context item, when it is evaluated.
    let function = r#"<xsl:function name="f:f" xmlns:f="urn:f"><xsl:param name="p"/><xsl:sequence select="if ($p) then 1 else current()"/></xsl:function>
        <xsl:template match="/" xmlns:f="urn:f">{f:f(true())},{f:f(false())}</xsl:template>"#;
    assert_eq!(error(function, "<a/>"), "XTDE1360");
    let named = r#"<xsl:template name="xsl:initial-template"><xsl:param name="p" select="true()"/><out>{if ($p) then 'no call' else name(current())}</out></xsl:template>"#;
    assert_eq!(run(named, ""), "<out>no call</out>");
    let present = r#"<xsl:template match="/"><out>{name(current()/*)}</out></xsl:template>"#;
    assert_eq!(run(present, "<a/>"), "<out>a</out>");
    let absent =
        r#"<xsl:template name="xsl:initial-template"><out>{name(current())}</out></xsl:template>"#;
    assert_eq!(error(absent, ""), "XTDE1360");
    let namespace = r#"<xsl:template match="/"><out><xsl:namespace name="p">http://www.w3.org/2000/xmlns/</xsl:namespace></out></xsl:template>"#;
    assert_eq!(error(namespace, "<a/>"), "XTDE0905");
    let property = r#"<xsl:param name="p" select="''"/><xsl:template match="/">{system-property($p || ':x')}</xsl:template>"#;
    assert_eq!(error(property, "<a/>"), "XTDE1390");
    let typed = r#"<xsl:mode name="s" typed="yes"/><xsl:template match="/"><xsl:apply-templates select="*" mode="s"/></xsl:template>"#;
    assert_eq!(error(typed, "<a/>"), "XTTE3100");
}

#[test]
fn context_items_of_templates_are_not_converted() {
    let xs = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
    let string = format!(
        r#"<xsl:template name="t" {xs}><xsl:context-item as="xs:string"/>{{.}}</xsl:template>
        <xsl:template match="/"><xsl:call-template name="t"/></xsl:template>"#
    );
    assert_eq!(error(&string, "<a>x</a>"), "XTTE0590");
    let absent = r#"<xsl:template match="a" name="t"><xsl:context-item use="absent"/>{name(.)}</xsl:template>
        <xsl:template match="a" priority="2"><xsl:next-match/></xsl:template>"#;
    assert_eq!(error(absent, "<a/>"), "XPDY0002");
}

#[test]
fn captured_substrings_reach_called_templates() {
    let body = r#"<xsl:template match="/"><out><xsl:analyze-string select="'a1b22'" regex="([0-9]+)">
          <xsl:matching-substring><xsl:call-template name="t"/></xsl:matching-substring>
          <xsl:non-matching-substring>[<xsl:call-template name="t"/>]</xsl:non-matching-substring>
        </xsl:analyze-string></out></xsl:template>
        <xsl:template name="t">({regex-group(1)})</xsl:template>"#;
    assert_eq!(run(body, "<a/>"), "<out>[()](1)[()](22)</out>");
}

#[test]
fn nested_result_documents_and_compatible_behaviour() {
    let r = result(
        r#"<xsl:template name="xsl:initial-template">
          <xsl:result-document href="a.xml"><a><xsl:result-document><main/></xsl:result-document></a></xsl:result-document>
        </xsl:template>"#,
    );
    assert!(serialized(&r.principal, &r.output).ends_with("<main/>"));
    assert_eq!(r.result_documents.len(), 1);
    let a = &r.result_documents[0];
    assert!(serialized(&a.value, &a.output).ends_with("<a/>"));
    // XSLT 1.0 behaviour: value-of with a separator keeps every item, and
    // key values compare as strings.
    let compat = r#"<xsl:key name="k" match="i" use="." version="1.0"/>
        <xsl:template match="/" version="1.0"><out><xsl:value-of select="1 to 3" separator=","/>;<xsl:value-of select="count(key('k', 1.0))"/></out></xsl:template>"#;
    assert_eq!(run(compat, "<r><i>1</i></r>"), "<out>1,2,3;1</out>");
}

#[test]
fn global_variables_without_a_global_context_item() {
    let body = r#"<xsl:global-context-item use="absent"/><xsl:variable name="g" select="/a"/>
        <xsl:template match="/">{count($g)}</xsl:template>"#;
    assert_eq!(error(body, "<a/>"), "XPDY0002");
}

#[test]
fn pattern_errors_and_namespace_patterns() {
    // An error while testing a pattern means no match (section 5.5.4):
    // `1 eq 'x'` fails, so 1 falls through to the earlier rule.
    let body = r#"
        <xsl:template match="/"><out><xsl:apply-templates select="1, 'x'"/></out></xsl:template>
        <xsl:template match=".[. instance of Q{http://www.w3.org/2001/XMLSchema}integer]">i</xsl:template>
        <xsl:template match=".[. eq 'x']">s</xsl:template>
    "#;
    assert_eq!(run(body, "<a/>"), "<out>is</out>");
    // A parentless namespace node matches `namespace::p`.
    let body = r#"
        <xsl:template match="/">
          <xsl:variable name="ns" as="node()"><xsl:namespace name="p">urn:p</xsl:namespace></xsl:variable>
          <out><xsl:apply-templates select="$ns"/></out>
        </xsl:template>
        <xsl:template match="namespace::p">{.}</xsl:template>
    "#;
    assert_eq!(run(body, "<a/>"), "<out>urn:p</out>");
}

#[test]
fn a_key_of_several_element_names_finds_them_in_document_order() {
    // The index of a key whose patterns name a few elements is built
    // from one step for each name: the nodes of all names come out in
    // document order, once each, also where one is inside another, and
    // the third argument keeps the search below a node, itself included.
    let body = r#"
        <xsl:key name="k" match="a | b | p:c | d[@k]" use="@k" xmlns:p="urn:p"/>
        <xsl:key name="k" match="b" use="@l"/>
        <xsl:template match="/">
            <out>{key('k', 'x') ! @id};{key('k', 'y') ! @id};{key('k', 'x', //b[@id = '2']) ! @id};{key('k', 'x', //e) ! @id};{key('k', 'z') ! @id}</out>
        </xsl:template>
    "#;
    let source = r#"<r xmlns:p="urn:p"><b id="1" k="x"><a id="1a" k="x"><c id="no" k="x"/><p:c id="1c" k="x"/></a></b>
        <d id="3" k="x"/><d id="no2"/><e k="x"><b id="2" k="y" l="x"><a id="2a" k="x"/></b></e><p:c id="4" k="y"/><a id="5" k="z" l="x"/></r>"#;
    assert_eq!(
        run(body, source),
        "<out>1 1a 1c 3 2 2a;2 4;2 2a;2 2a;5</out>"
    );
    // More names than are read one by one: every element is tested.
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let body = format!(
        r#"<xsl:key name="k" match="{}" use="@k"/>
           <xsl:template match="/"><out>{{key('k', 'x') ! name()}}</out></xsl:template>"#,
        names.join(" | ")
    );
    let source = format!(
        "<r>{}<z k='x'/></r>",
        names
            .iter()
            .rev()
            .map(|n| format!("<{n} k='x'><{n} k='y'/></{n}>"))
            .collect::<String>()
    );
    assert_eq!(run(&body, &source), "<out>j i h g f e d c b a</out>");
}

#[test]
fn indexed_keys_find_what_the_tree_walk_finds() {
    // Numbers of different types compare as `eq` does, not as map keys.
    let body = r#"
        <xsl:key name="n" match="i" use="number(@v)"/>
        <xsl:template match="/"><out>{key('n', 3.7) ! @id} {key('n', 2) ! @id} {key('n', xs:float(1)) ! @id}</out></xsl:template>
    "#;
    let source =
        r#"<a><i id="a" v="1"/><i id="b" v="2.0"/><i id="c" v="3.7"/><i id="d" v="2"/></a>"#;
    assert_eq!(
        run(
            &body.replace(
                "<xsl:template",
                r#"<xsl:template exclude-result-prefixes="xs" xmlns:xs="http://www.w3.org/2001/XMLSchema""#
            ),
            source
        ),
        "<out>c b d a</out>"
    );
    // Untyped values, strings and URIs find each other; two declarations
    // of one key both count; the result is in document order, once each.
    let body = r#"
        <xsl:key name="k" match="i" use="@a"/>
        <xsl:key name="k" match="i" use="@b"/>
        <xsl:template match="/"><out>{key('k', ('x', 'y')) ! @id}</out></xsl:template>
    "#;
    let source =
        r#"<a><i id="1" a="y"/><i id="2" a="x" b="y"/><i id="3" b="z"/><i id="4" b="x"/></a>"#;
    assert_eq!(run(body, source), "<out>1 2 4</out>");
    // Other types share one map key and are told apart by `eq`.
    let body = r#"
        <xsl:key name="d" match="i" use="xs:date(@d)" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>
        <xsl:template match="/" exclude-result-prefixes="xs" xmlns:xs="http://www.w3.org/2001/XMLSchema"><out>{key('d', xs:date('2026-11-25')) ! @id}</out></xsl:template>
    "#;
    let source = r#"<a><i id="1" d="2026-11-24"/><i id="2" d="2026-11-25"/></a>"#;
    assert_eq!(run(body, source), "<out>2</out>");
    // Each tree has its own index.
    let body = r#"
        <xsl:key name="k" match="i" use="@a"/>
        <xsl:variable name="other"><a><i id="o" a="x"/></a></xsl:variable>
        <xsl:template match="/"><out>{key('k', 'x') ! @id} {key('k', 'x', $other) ! @id}</out></xsl:template>
    "#;
    assert_eq!(run(body, r#"<a><i id="m" a="x"/></a>"#), "<out>m o</out>");
    // A string asked for finds the nodes filed under it without testing
    // them again: once each, and only those whose value is a string. The
    // number 2 is not the untyped value "2", and the string the index
    // files other types under finds a node with that string, not a date.
    let body = r#"
        <xsl:key name="k" match="i" use="@a"/>
        <xsl:key name="k" match="i" use="@b"/>
        <xsl:key name="k" match="i" use="xs:date(@d)" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>
        <xsl:key name="k" match="i" use="xs:integer(@n)" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>
        <xsl:variable name="other" select="'Q{urn:urdr:xslt}other'"/>
        <xsl:template match="/"><out>{key('k', 'x') ! @id};{key('k', ('2', 2)) ! @id};{key('k', 2) ! @id};{key('k', $other) ! @id};{key('k', xs:date('2026-11-25')) ! @id}</out></xsl:template>
    "#;
    let source = r#"<a><i id="1" a="x" b="x"/><i id="2" a="2"/><i id="3" n="2"/><i id="4" d="2026-11-25"/><i id="5" a="Q{urn:urdr:xslt}other"/><i id="6" b="x" n="2"/></a>"#;
    assert_eq!(
        run(
            &body.replace(
                "<xsl:template",
                r#"<xsl:template exclude-result-prefixes="xs" xmlns:xs="http://www.w3.org/2001/XMLSchema""#
            ),
            source
        ),
        "<out>1 6;2 3 6;3 6;5;4</out>"
    );
}

#[test]
fn keys_on_namespace_nodes_and_xmlns_attribute_names() {
    // A key whose pattern matches namespace nodes indexes them.
    let body = r#"
        <xsl:key name="ns" match="namespace-node()" use="name()"/>
        <xsl:template match="/"><out>{key('ns', 'p') ! name(..)}</out></xsl:template>
    "#;
    assert_eq!(
        run(body, r#"<a><b xmlns:p="urn:p"><c/></b></a>"#),
        "<out>b c</out>"
    );
    // The prefix xmlns is not kept: the attribute gets another one.
    let body = r#"
        <xsl:template match="/">
          <xsl:variable name="e" as="element()"><e><xsl:attribute name="xmlns:x" namespace="urn:x">v</xsl:attribute></e></xsl:variable>
          <out>{$e/@*/local-name()} {$e/@*/namespace-uri()} {$e/@*/prefix-from-QName(node-name()) != 'xmlns'}</out>
        </xsl:template>
    "#;
    assert_eq!(run(body, "<a/>"), "<out>x urn:x true</out>");
}

#[test]
fn static_parameters_have_their_type() {
    let xs = r#"xmlns:xs="http://www.w3.org/2001/XMLSchema""#;
    let main = r#"<xsl:template match="/"><out>{$p}</out></xsl:template>"#;
    // No value and a type the empty sequence does not match.
    let missing = format!(r#"<xsl:param name="p" static="yes" as="xs:integer" {xs}/>{main}"#);
    assert_eq!(error(&missing, "<a/>"), "XTDE0700");
    // A default value that does not match the type.
    let wrong = format!(
        r#"<xsl:param name="p" static="yes" as="xs:integer" select="xs:date('2014-03-03')" {xs}/>{main}"#
    );
    assert_eq!(error(&wrong, "<a/>"), "XTDE0050");
    // A default value is converted to the type as an argument is.
    let converted =
        format!(r#"<xsl:param name="p" static="yes" as="xs:double" select="2" {xs}/>{main}"#);
    assert_eq!(run(&converted, "<a/>"), "<out>2</out>");
    let optional = format!(r#"<xsl:param name="p" static="yes" as="xs:integer?" {xs}/>{main}"#);
    assert_eq!(run(&optional, "<a/>"), "<out/>");
}

#[test]
fn merge_keys_sort_by_language_and_case_order() {
    // ('a', 'B') is in order only with the UCA collation, upper case
    // first; codepoints put 'B' before 'a'.
    let body = r#"
        <xsl:template name="xsl:initial-template">
          <out><xsl:merge>
            <xsl:merge-source select="'A', 'b'"><xsl:merge-key select="." lang="en" case-order="upper-first"/></xsl:merge-source>
            <xsl:merge-source select="'a', 'B'"><xsl:merge-key select="." lang="en" case-order="upper-first"/></xsl:merge-source>
            <xsl:merge-action>{current-merge-group()}</xsl:merge-action>
          </xsl:merge></out>
        </xsl:template>
    "#;
    assert_eq!(run(body, ""), "<out>AaBb</out>");
}

#[test]
fn mode_warnings_go_to_the_message_sink() {
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
          <xsl:mode warning-on-no-match="yes" warning-on-multiple-match="yes"/>
          <xsl:template match="a"><x/></xsl:template>
          <xsl:template match="a"><y/></xsl:template>
        </xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
    let tree = parse_source(
        b"<r><a/><b/></r>",
        ParseOptions::default(),
        &SpaceRules::of(&s),
    )
    .unwrap();
    let sink = std::sync::Arc::new(urdr_xslt::Messages::default());
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        messages: Some(sink.clone()),
        ..TransformOptions::default()
    };
    transform(&s, options).unwrap();
    let warnings = sink.take_warnings();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("no template rule matches"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("several template rules"))
    );
    assert!(sink.take().is_empty());
}

#[test]
fn initial_modes_in_packages() {
    let run_mode = |text: &str, mode: (&str, &str)| -> Result<String, String> {
        let s = read_stylesheet(text.as_bytes(), "file:///p.xsl", &CompileOptions::default())
            .map_err(|e| e.code().to_owned())?;
        let tree = parse_source(b"<a/>", ParseOptions::default(), &SpaceRules::of(&s)).unwrap();
        let options = TransformOptions {
            context_item: Some(Item::Node(tree.root_handle())),
            entry: Some(Entry::Mode(Some((mode.0.to_owned(), mode.1.to_owned())))),
            ..TransformOptions::default()
        };
        let r = transform(&s, options).map_err(|e| e.code().to_owned())?;
        let params = urdr_xml_serialize::Params {
            omit_xml_declaration: true,
            ..urdr_xml_serialize::Params::default()
        };
        Ok(urdr_xml_serialize::serialize(&r.principal, &params).unwrap())
    };
    let package = format!(
        r##"<xsl:package {XSL} version="3.0" declared-modes="no" default-mode="d">
          <xsl:template match="/" mode="#unnamed"><unnamed/></xsl:template>
          <xsl:template match="/" mode="rule"><rule/><xsl:apply-templates mode="only-applied"/></xsl:template>
        </xsl:package>"##
    );
    // The unnamed mode, which is not the default mode here.
    let unnamed = ("http://www.w3.org/1999/XSL/Transform", "unnamed");
    assert_eq!(run_mode(&package, unnamed).unwrap(), "<unnamed/>");
    // A mode template rules name is eligible; one only applied is private.
    assert_eq!(run_mode(&package, ("", "rule")).unwrap(), "<rule/>");
    assert_eq!(
        run_mode(&package, ("", "only-applied")).unwrap_err(),
        "XTDE0045"
    );
    // The default mode can start a transformation even when private.
    let private_default = format!(
        r#"<xsl:package {XSL} version="3.0" default-mode="d">
          <xsl:mode name="d" visibility="private"/>
          <xsl:template match="/" mode="d"><d/></xsl:template>
        </xsl:package>"#
    );
    assert_eq!(run_mode(&private_default, ("", "d")).unwrap(), "<d/>");
}

#[test]
fn merge_keys_with_computed_collations_and_static_variable_visibility() {
    // Case-blind merging by a collation computed at run time; the key is
    // the first item's, as written.
    let body = r#"
        <xsl:param name="c" select="'http://www.w3.org/2013/collation/UCA?strength=secondary'"/>
        <xsl:template name="xsl:initial-template">
          <out><xsl:merge>
            <xsl:merge-source select="'a', 'B'"><xsl:merge-key select="." collation="{$c}"/></xsl:merge-source>
            <xsl:merge-source select="'A', 'b'"><xsl:merge-key select="." collation="{$c}"/></xsl:merge-source>
            <xsl:merge-action><g k="{current-merge-key()}" n="{count(current-merge-group())}"/></xsl:merge-action>
          </xsl:merge></out>
        </xsl:template>
    "#;
    assert_eq!(
        run(body, ""),
        r#"<out><g k="a" n="2"/><g k="B" n="2"/></out>"#
    );
    // A static variable is never a component.
    let final_static = r#"<xsl:variable name="v" static="yes" select="2" visibility="final"/>"#;
    assert_eq!(error(final_static, "<a/>"), "XTSE0020");
}

#[test]
fn function_available_finds_stylesheet_functions() {
    let out = run(
        r#"<xsl:param name="two" select="2"/>
<xsl:template match="/" xmlns:my="http://ohmy/">
  <out a="{function-available('my:f')}" b="{function-available('Q{http://ohmy/}f', $two)}"
       c="{function-available('my:f', 1)}" d="{function-available('translate', $two)}"/>
</xsl:template>
<xsl:function name="my:f" xmlns:my="http://ohmy/">
  <xsl:param name="i"/><xsl:param name="j"/><xsl:sequence select="$i + $j"/>
</xsl:function>"#,
        "<a/>",
    );
    assert_eq!(
        out,
        r#"<out xmlns:my="http://ohmy/" a="true" b="true" c="false" d="false"/>"#
    );
}

#[test]
fn built_in_rules_apply_templates_to_array_members() {
    let body = r##"<xsl:variable name="data" as="element()*"><a/><b/></xsl:variable>
<xsl:mode name="skip" on-no-match="shallow-skip"/>
<xsl:template match="/"><out><xsl:apply-templates select="array { $data }"/>|<xsl:apply-templates select="[[$data]]" mode="skip"/></out></xsl:template>
<xsl:template match="*" mode="#all"><e n="{name()}"/></xsl:template>"##;
    assert_eq!(
        run(body, "<doc/>"),
        r#"<out><e n="a"/><e n="b"/>|<e n="a"/><e n="b"/></out>"#
    );
}

#[test]
fn group_ending_with_sees_local_variables() {
    let body = r#"<xsl:template match="/">
  <out><xsl:for-each select="*/..">
    <xsl:variable name="p" select="'no'"/>
    <xsl:for-each-group select="*/*" group-ending-with="*[@cont = $p]">
      <g><xsl:value-of select="current-group()/name()"/></g>
    </xsl:for-each-group>
  </xsl:for-each></out>
</xsl:template>"#;
    assert_eq!(
        run(body, r#"<d><a cont="yes"/><b cont="no"/><c/></d>"#),
        "<out><g>a b</g><g>c</g></out>"
    );
}

#[test]
fn strip_space_names_need_declared_prefixes() {
    assert_eq!(
        error(r#"<xsl:strip-space elements="xfa:*"/>"#, "<a/>"),
        "XTSE0280"
    );
    assert_eq!(
        run(
            r#"<xsl:strip-space elements="* *:b Q{urn:x}*"/><xsl:template match="/"><out/></xsl:template>"#,
            "<a/>"
        ),
        "<out/>"
    );
}

#[test]
fn a_namespace_node_cannot_rebind_the_prefix_of_a_literal_result_element() {
    let body = r#"<xsl:template match="/">
  <p:item xmlns:p="http://p.uri/"><xsl:namespace name="p">http://q.uri/</xsl:namespace></p:item>
</xsl:template>"#;
    assert_eq!(error(body, "<a/>"), "XTDE0430");
}

#[test]
fn a_namespace_node_takes_any_xsd_1_1_uri() {
    // XSD 1.1 puts nearly every string in the lexical space of
    // xs:anyURI, so this is no XTDE0905.
    let body = r#####"<xsl:template match="/"><out><xsl:namespace name="ns">####</xsl:namespace></out></xsl:template>"#####;
    assert_eq!(run(body, "<a/>"), "<out xmlns:ns=\"####\"/>");
}

#[test]
fn a_fixed_sort_language_must_be_a_language_tag() {
    let body = |lang: &str| {
        format!(
            r#"<xsl:template match="/"><out><xsl:for-each select="*/*"><xsl:sort select="." lang="{lang}"/><xsl:value-of select="."/></xsl:for-each></out></xsl:template>"#
        )
    };
    assert_eq!(error(&body("'de'"), "<a><b>2</b><b>1</b></a>"), "XTSE0020");
    assert_eq!(
        run(&body("de-DE"), "<a><b>2</b><b>1</b></a>"),
        "<out>12</out>"
    );
}

#[test]
fn number_formats_tokens_separators_grouping_and_ordinals() {
    // Each number takes the next format token and the punctuation before
    // it, the last of each serving the rest; a format with no token
    // stands on both sides of the numbers; attributes may be value
    // templates.
    let one = |number: &str| {
        run(
            &format!(r#"<xsl:template match="/"><out>{number}</out></xsl:template>"#),
            "<a f='A.1-i)' s='3'/>",
        )
    };
    let cases = [
        (r#"value="1, 2, 3, 4, 5" format="{/a/@f}""#, "A.2-iii-iv-v)"),
        (r#"value="1, 2, 3" format="-""#, "-1.2.3-"),
        (r#"value="1, 2, 3" format="""#, "1.2.3"),
        (r#"value="()" format="[1]""#, "[]"),
        (r#"value="5" format="zz""#, "5"),
        (
            r#"value="1234567" grouping-separator="," grouping-size="{/a/@s}""#,
            "1,234,567",
        ),
        (
            r#"value="1234567" grouping-separator="," grouping-size="3" format="(0001)""#,
            "(1,234,567)",
        ),
        (r#"value="7, 8" grouping-size="3""#, "7.8"),
        (r#"value="3, 4" format="[a]" ordinal="yes""#, "[c.d]"),
        (
            r#"value="3, 4" format="Ww|w" ordinal="yes" lang="de""#,
            "Dritte|vierte",
        ),
    ];
    for (attributes, expected) in cases {
        assert_eq!(
            one(&format!("<xsl:number {attributes}/>")),
            format!("<out>{expected}</out>"),
            "{attributes}"
        );
    }
    let fails = |attributes: &str| {
        error(
            &format!(
                r#"<xsl:template match="/"><xsl:number value="1" {attributes}/></xsl:template>"#
            ),
            "<a l='!!' s='x'/>",
        )
    };
    assert_eq!(fails(r#"lang="{/a/@l}""#), "XTDE0030");
    // A lang that is not valid is reported even when the numbers fail.
    assert_eq!(
        error(
            r#"<xsl:template match="/"><xsl:number select="()" lang="{/a/@l}"/></xsl:template>"#,
            "<a l='!!'/>",
        ),
        "XTDE0030"
    );
    assert_eq!(
        fails(r#"grouping-separator="," grouping-size="{/a/@s}""#),
        "FORG0001"
    );
}

#[test]
fn number_level_any_counts_from_one_index_per_tree() {
    // Default count (same kind and name), a count pattern, an attribute
    // (which walks: the preceding axis holds no attributes), and a from
    // pattern (which walks).
    let body = r#"<xsl:template match="/">
  <out>
    <xsl:for-each select="//q"><n><xsl:number level="any"/></n></xsl:for-each>
    <xsl:for-each select="//q"><c><xsl:number level="any" count="q | note"/></c></xsl:for-each>
    <xsl:for-each select="//q/@id"><a><xsl:number level="any"/></a></xsl:for-each>
    <xsl:for-each select="//q"><f><xsl:number level="any" from="div"/></f></xsl:for-each>
  </out>
</xsl:template>"#;
    let source = r#"<doc><q id="x"/><div><note/><q/><p><q id="y"/></p></div><div><q/></div></doc>"#;
    assert_eq!(
        run(body, source),
        "<out><n>1</n><n>2</n><n>3</n><n>4</n><c>1</c><c>3</c><c>4</c><c>5</c><a>1</a><a>1</a><f>1</f><f>1</f><f>2</f><f>1</f></out>"
    );
}

#[test]
fn number_with_the_default_count_files_nodes_by_kind_and_name() {
    // The index of the default count lists elements by name (`n:a` and
    // `m:a` are one name) and other nodes by kind, a processing
    // instruction also by its target; the tree may start at an element.
    let body = r#"<xsl:template match="/">
  <xsl:variable name="v" as="element()*"><x><y/><z/><y/></x></xsl:variable>
  <out>
    <xsl:for-each select="//*:a"><e><xsl:number level="any"/></e></xsl:for-each>
    <xsl:for-each select="//comment() | //text() | //processing-instruction()"><o><xsl:number level="any"/></o></xsl:for-each>
    <d><xsl:number level="any"/></d>
    <xsl:for-each select="//*:a | //b/node()"><s><xsl:number/></s></xsl:for-each>
    <xsl:for-each select="$v/descendant-or-self::*"><v><xsl:number level="any"/>.<xsl:number/></v></xsl:for-each>
  </out>
</xsl:template>"#;
    let source = r#"<r xmlns:n="urn:n" xmlns:m="urn:n" xmlns:o="urn:o"><n:a/><a/><m:a/><o:a/><!--c1-->t1<?p x?><b>t2<!--c2--><?q y?><?p z?><?p w?></b><n:a/></r>"#;
    assert_eq!(
        run(body, source),
        "<out><e>1</e><e>1</e><e>2</e><e>1</e><e>3</e>\
         <o>1</o><o>1</o><o>1</o><o>2</o><o>2</o><o>1</o><o>2</o><o>3</o>\
         <d>1</d>\
         <s>1</s><s>1</s><s>2</s><s>1</s><s>1</s><s>1</s><s>1</s><s>1</s><s>2</s><s>3</s>\
         <v>1.1</v><v>1.1</v><v>1.1</v><v>2.2</v></out>"
    );
}

#[test]
fn group_adjacent_over_many_items_keeps_groups() {
    let items: String = (0..2000).map(|i| format!("<i k=\"{}\"/>", i / 3)).collect();
    let body = r#"<xsl:template match="/">
  <out><xsl:for-each-group select="//i" group-adjacent="@k"><xsl:if test="position() le 3 or position() eq last()"><g k="{current-grouping-key()}" n="{count(current-group())}"/></xsl:if></xsl:for-each-group></out>
</xsl:template>"#;
    assert_eq!(
        run(body, &format!("<d>{items}</d>")),
        r#"<out><g k="0" n="3"/><g k="1" n="3"/><g k="2" n="3"/><g k="666" n="2"/></out>"#
    );
}

#[test]
fn positions_and_subsequences_of_bound_sequences() {
    let body = r#"<xsl:template match="/">
  <xsl:variable name="s" select="(10, 20, 30, 40, 50)"/>
  <xsl:variable name="t" select="(2, 4)"/>
  <xsl:variable name="i" select="3"/>
  <out>{$s[$i - 1]} {$s[$t[2]]} {$s[$i * 2]} {$s[-$i]} {$s[$i div 2]} | {subsequence($s, 2, 2)} | {subsequence($s, 0)} | {subsequence($s, 4.5)} | {subsequence($s, -1, 3)} | {subsequence($s, xs:double('NaN'))} | {subsequence($s, 2, xs:double('INF'))} | {subsequence($s, xs:double('-INF'), xs:double('INF'))} | {count($s)}</out>
</xsl:template>"#;
    let body = body.replace(
        "<xsl:template",
        r#"<xsl:template xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs""#,
    );
    // A NaN start, or an end of -INF + INF, selects nothing (F&O 3.1,
    // section 14.1.12).
    assert_eq!(
        run(&body, "<a/>"),
        "<out>20 40    | 20 30 | 10 20 30 40 50 | 50 | 10 |  | 20 30 40 50 |  | 5</out>"
    );
}

#[test]
fn map_merge_combine_keeps_key_order_and_values() {
    let body = r#"<xsl:template match="/">
  <xsl:variable name="m" select="map:merge(for $i in 1 to 9 return map:entry($i mod 3, $i), map { 'duplicates': 'combine' })"/>
  <out>{map:keys($m)} | {$m(1)} | {$m(0)}</out>
</xsl:template>"#;
    let body = body.replace(
        "<xsl:template",
        r#"<xsl:template xmlns:map="http://www.w3.org/2005/xpath-functions/map" exclude-result-prefixes="map""#,
    );
    assert_eq!(run(&body, "<a/>"), "<out>1 2 0 | 1 4 7 | 3 6 9</out>");
}

#[test]
fn id_finds_the_first_element_of_each_value() {
    let body = r#"<xsl:template match="/">
  <out>{id('b a z  c')/@n} | {id('a')/@n} | {element-with-id('c')/@n} | {count(id(''))}</out>
</xsl:template>"#;
    let source = r#"<d><e xml:id="a" n="1"/><e xml:id="b" n="2"/><e xml:id=" a " n="3"/><e xml:id="c" n="4"/></d>"#;
    assert_eq!(run(body, source), "<out>1 2 4 | 1 | 4 | 0</out>");
}

#[test]
fn a_filtered_union_step_in_a_pattern_matches_each_alternative() {
    // `(a|c)[b]//b` is tested as `a[b]//b or c[b]//b`, not by selecting
    // every match in the document; a positional predicate keeps the
    // general test.
    let body = r#"<xsl:key name="k" match="(a|c)[b]//b" use="@n"/>
<xsl:key name="p" match="(a|c)[1]//b" use="@n"/>
<xsl:template match="/"><out>{key('k', ('1', '2', '3', '4'))/@n} | {key('p', ('1', '2', '3', '4'))/@n}</out></xsl:template>"#;
    let source =
        r#"<d><a><x><b n="1"/></x></a><c><b n="2"/><y><b n="3"/></y></c><a><b n="4"/></a></d>"#;
    assert_eq!(run(body, source), "<out>2 3 4 | 1</out>");
}

#[test]
fn disable_output_escaping_marks_result_text() {
    let body = r#"<xsl:template match="/">
          <out>
            <xsl:text disable-output-escaping="yes">&lt;b/&gt;</xsl:text>
            <xsl:variable name="v">
              <xsl:value-of select="'&lt;'" disable-output-escaping="yes"/>
            </xsl:variable>
            <xsl:copy-of select="$v"/>
            <xsl:call-template name="t"/>
          </out>
        </xsl:template>
        <xsl:template name="t" as="text()">
          <xsl:value-of select="'&amp;amp;'" disable-output-escaping="yes"/>
        </xsl:template>"#;
    // The text in the variable's temporary tree loses the mark.
    assert_eq!(run(body, "<a/>"), "<out><b/>&lt;&amp;</out>");
    let text = format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions {
            ignore_disable_output_escaping: true,
            ..CompileOptions::default()
        },
    )
    .unwrap();
    let tree = parse_source(b"<a/>", ParseOptions::default(), &SpaceRules::of(&s)).unwrap();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        ..TransformOptions::default()
    };
    let result = transform(&s, options).unwrap().principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    assert_eq!(
        urdr_xml_serialize::serialize(&result, &params).unwrap(),
        "<out>&lt;b/&gt;&lt;&amp;amp;</out>"
    );
}

#[test]
fn accumulators_apply_to_the_trees_that_name_them() {
    // The initial match selection takes the accumulators of the initial
    // mode's `use-accumulators`, none without it; a temporary tree takes
    // every accumulator (XSLT 3.0, section 18.2.2). Calling one that does
    // not apply is XTDE3362.
    let acc = r#"
        <xsl:accumulator name="n" initial-value="0">
          <xsl:accumulator-rule match="b" select="$value + 1"/>
        </xsl:accumulator>
        <xsl:template match="/"><out>{accumulator-after('n')}</out></xsl:template>"#;
    assert_eq!(error(acc, "<a><b/><b/></a>"), "XTDE3362");
    let named = format!(r#"<xsl:mode use-accumulators="n"/>{acc}"#);
    assert_eq!(run(&named, "<a><b/><b/></a>"), "<out>2</out>");
    let all = format!(r##"<xsl:mode use-accumulators="#all"/>{acc}"##);
    assert_eq!(run(&all, "<a><b/><b/></a>"), "<out>2</out>");
    let none = format!(r#"<xsl:mode use-accumulators=""/>{acc}"#);
    assert_eq!(error(&none, "<a><b/><b/></a>"), "XTDE3362");
    let temporary = r#"
        <xsl:accumulator name="n" initial-value="0">
          <xsl:accumulator-rule match="b" select="$value + 1"/>
        </xsl:accumulator>
        <xsl:variable name="v"><a><b/><b/><b/></a></xsl:variable>
        <xsl:template name="xsl:initial-template">
          <out><xsl:for-each select="$v">{accumulator-after('n')}</xsl:for-each></out>
        </xsl:template>"#;
    assert_eq!(run(temporary, ""), "<out>3</out>");
}

#[test]
fn circularities_are_errors_not_endless_recursion() {
    // An accumulator rule that needs its own accumulator is XTDE3400,
    // also through another accumulator.
    let own = r##"
        <xsl:mode use-accumulators="#all"/>
        <xsl:accumulator name="a" initial-value="0">
          <xsl:accumulator-rule match="b" select="$value + accumulator-before('a')"/>
        </xsl:accumulator>
        <xsl:template match="b"><xsl:value-of select="accumulator-after('a')"/></xsl:template>"##;
    assert_eq!(error(own, "<a><b/></a>"), "XTDE3400");
    let through = r##"
        <xsl:mode use-accumulators="#all"/>
        <xsl:accumulator name="a" initial-value="0">
          <xsl:accumulator-rule match="b" select="accumulator-after('c')"/>
        </xsl:accumulator>
        <xsl:accumulator name="c" initial-value="0">
          <xsl:accumulator-rule match="b" select="accumulator-after('a')"/>
        </xsl:accumulator>
        <xsl:template match="b"><xsl:value-of select="accumulator-after('a')"/></xsl:template>"##;
    assert_eq!(error(through, "<a><b/></a>"), "XTDE3400");
    // A key whose pattern uses the key is XTDE0640, though an error in a
    // pattern otherwise means no match.
    let key = r#"
        <xsl:key name="k" match="key('k', '1')" use="."/>
        <xsl:template match="/"><out><xsl:value-of select="key('k', '2')"/></out></xsl:template>"#;
    assert_eq!(error(key, "<a>1</a>"), "XTDE0640");
    // Accumulators that read each other's values on other nodes are fine.
    let fine = r##"
        <xsl:mode use-accumulators="#all"/>
        <xsl:accumulator name="a" initial-value="0">
          <xsl:accumulator-rule match="b" select="$value + 1"/>
        </xsl:accumulator>
        <xsl:accumulator name="c" initial-value="0">
          <xsl:accumulator-rule match="b" select="accumulator-before('a') * 10"/>
        </xsl:accumulator>
        <xsl:template match="/"><out><xsl:apply-templates select="//b"/></out></xsl:template>
        <xsl:template match="b"><xsl:value-of select="accumulator-after('c')"/>,</xsl:template>"##;
    assert_eq!(run(fine, "<a><b/><b/></a>"), "<out>10,20,</out>");
    // A variable nothing refers to is not evaluated, so a circularity
    // through it is no error.
    let unused = r#"
        <xsl:variable name="x" select="f:f(1)" xmlns:f="urn:f"/>
        <xsl:function name="f:f" xmlns:f="urn:f">
          <xsl:param name="a"/>
          <xsl:variable name="b" select="$x"/>
          <xsl:sequence select="$a + 2"/>
        </xsl:function>
        <xsl:template match="/"><out><xsl:value-of select="$x"/></out></xsl:template>"#;
    assert_eq!(run(unused, "<a/>"), "<out>3</out>");
}

#[test]
fn copies_keep_the_accumulator_values_of_their_originals() {
    // `fn:copy-of` and `fn:snapshot` copy the accumulator values: the
    // copy of the second `b` has the value of the original, not 1 as the
    // root of a tree of its own would.
    let body = r#"
        <xsl:accumulator name="n" initial-value="0">
          <xsl:accumulator-rule match="b" select="$value + 1"/>
        </xsl:accumulator>
        <xsl:variable name="v"><a><b/><b><c/></b></a></xsl:variable>
        <xsl:template name="xsl:initial-template">
          <xsl:variable name="copy" as="element()" select="copy-of($v//b[2])"/>
          <xsl:variable name="snap" as="element()" select="snapshot($v//b[2])"/>
          <out>
            <xsl:value-of select="$copy/accumulator-before('n'), $copy/c/accumulator-after('n'),
                                  $snap/accumulator-before('n')"/>
          </out>
        </xsl:template>"#;
    assert_eq!(run(body, ""), "<out>2 2 2</out>");
}

#[test]
fn next_match_needs_a_current_rule_after_copy_select() {
    // `xsl:copy select` changes the focus, which clears the current
    // template rule: `xsl:next-match` inside it is XTDE0560.
    let body = r#"
        <xsl:template match="b" priority="1"><x/></xsl:template>
        <xsl:template match="b" priority="2">
          <xsl:copy select=".."><xsl:next-match/></xsl:copy>
        </xsl:template>
        <xsl:template match="/"><out><xsl:apply-templates select="//b"/></out></xsl:template>"#;
    assert_eq!(error(body, "<a><b/></a>"), "XTDE0560");
    let without_select = r#"
        <xsl:template match="b" priority="1"><x/></xsl:template>
        <xsl:template match="b" priority="2"><xsl:copy><xsl:next-match/></xsl:copy></xsl:template>
        <xsl:template match="/"><out><xsl:apply-templates select="//b"/></out></xsl:template>"#;
    assert_eq!(run(without_select, "<a><b/></a>"), "<out><b><x/></b></out>");
}

#[test]
fn many_rules_by_element_name_keep_their_order() {
    // Eight or more rules that each name one element are picked by the
    // element's name; rules that name no element still rank among them.
    let body = r#"
        <xsl:template match="/"><out><xsl:for-each select="r/node()"><xsl:apply-templates select="."/>,</xsl:for-each></out></xsl:template>
        <xsl:template match="n:a[@k]" xmlns:n="urn:n">A!</xsl:template>
        <xsl:template match="n:a" xmlns:n="urn:n">A</xsl:template>
        <xsl:template match="n:b" xmlns:n="urn:n">B<xsl:next-match/></xsl:template>
        <xsl:template match="n:c" xmlns:n="urn:n">c</xsl:template>
        <xsl:template match="n:d" xmlns:n="urn:n">d</xsl:template>
        <xsl:template match="n:e" xmlns:n="urn:n">e</xsl:template>
        <xsl:template match="n:f" xmlns:n="urn:n">f</xsl:template>
        <xsl:template match="n:g" xmlns:n="urn:n">g</xsl:template>
        <xsl:template match="n:h" xmlns:n="urn:n">h</xsl:template>
        <xsl:template match="x">X</xsl:template>
        <xsl:template match="*[@hi]" priority="5">H</xsl:template>
        <xsl:template match="*[@mid]" priority="0.25">M</xsl:template>
        <xsl:template match="*" priority="-1">?</xsl:template>
        <xsl:template match="text()">t</xsl:template>
    "#;
    let source = r#"<r xmlns:n="urn:n"><n:a k="1"/><n:a/><n:a mid="1"/><n:a k="1" mid="1"/><n:b/><n:c hi="1"/><n:h/><x/><x mid="1"/><y/><m:a xmlns:m="urn:m"/>txt</r>"#;
    assert_eq!(run(body, source), "<out>A!,A,M,A!,B?,H,h,X,M,?,?,t,</out>");
    // A namespace that cannot be written in `Q{}` as it is: the names
    // are then keys of a map of functions, with the same result.
    let odd = |text: &str| text.replace("urn:n", "urn:n&amp;{x}");
    assert_eq!(
        run(&odd(body), &odd(source)),
        "<out>A!,A,M,A!,B?,H,h,X,M,?,?,t,</out>"
    );
}

#[test]
fn text_nodes_try_only_the_rules_that_can_match_them() {
    // In a mode whose rules are picked by element name, a text node tries
    // the rules whose patterns can match one (`text()`, `node()`, a
    // predicate pattern, in a path or not), in their order, and then the
    // built-in rule. Other nodes go the general way.
    let rules = |mode: &str| {
        let mut body = String::from(mode);
        body.push_str(
            r#"<xsl:template match="/"><out><xsl:apply-templates select="r/@* | r/node()"/></out></xsl:template>
            <xsl:template match="*[. = 'T']" priority="9">E</xsl:template>
            <xsl:template match="text()[. = 'T']" priority="5">[T<xsl:next-match/>]</xsl:template>
            <xsl:template match="node()[. = 'N']" priority="4">[N]</xsl:template>
            <xsl:template match=".[. instance of text()][. = 'D']" priority="3">[D]</xsl:template>
            <xsl:template match="r/text()[. = 'P']" priority="2">[P]</xsl:template>
            <xsl:template match="/r/node()[. = 'Q']" priority="1">[Q]</xsl:template>
            <xsl:template match="@*">@</xsl:template>
            <xsl:template match="comment()">!</xsl:template>
            <xsl:template match="processing-instruction()">?</xsl:template>"#,
        );
        for n in ["a", "b", "c", "d", "e", "f", "g", "h"] {
            body.push_str(&format!(r#"<xsl:template match="{n}">{n}</xsl:template>"#));
        }
        body
    };
    let source = "<r k='1'>T<a/>N<b/>D<c/>P<d/>Q<e/>x<!--c--><?p?><z>T</z><f>N</f></r>";
    for (mode, unmatched) in [
        ("", "x"),
        (r#"<xsl:mode on-no-match="text-only-copy"/>"#, "x"),
        (r#"<xsl:mode on-no-match="shallow-copy"/>"#, "x"),
        (r#"<xsl:mode on-no-match="deep-copy"/>"#, "x"),
        (r#"<xsl:mode on-no-match="shallow-skip"/>"#, ""),
        (r#"<xsl:mode on-no-match="deep-skip"/>"#, ""),
        (r#"<xsl:mode warning-on-no-match="yes"/>"#, "x"),
    ] {
        // `next-match` from the rule for `T` reaches the built-in rule.
        assert_eq!(
            run(&rules(mode), source),
            format!(
                "<out>@[T{t}]a[N]b[D]c[P]d[Q]e{unmatched}!?E[N]</out>",
                t = if unmatched.is_empty() { "" } else { "T" }
            ),
            "{mode}"
        );
    }
    assert_eq!(
        error(&rules(r#"<xsl:mode on-no-match="fail"/>"#), source),
        "XTDE0555"
    );
}

#[test]
fn numbers_in_a_mode_picked_by_element_name() {
    // `xsl:number` indexes sit beside the name dispatch of many rules.
    let mut body = String::from(
        r#"<xsl:template match="/"><out><xsl:apply-templates select="//*"/></out></xsl:template>
        <xsl:template match="p">[<xsl:number level="any"/>:<xsl:number level="multiple" count="d|p"/>]</xsl:template>"#,
    );
    for n in ["a", "b", "c", "e", "f", "g", "h", "i"] {
        body.push_str(&format!(r#"<xsl:template match="{n}">{n}</xsl:template>"#));
    }
    body.push_str(r#"<xsl:template match="*"/>"#);
    let source = "<r><d><p/><a/><p/></d><d><b/><p/><p/><p/></d></r>";
    assert_eq!(
        run(&body, source),
        "<out>[1:1.1]a[2:1.2]b[3:2.1][4:2.2][5:2.3]</out>"
    );
}

#[test]
fn number_single_and_multiple_place_among_counted_siblings() {
    // The place among siblings comes from one index per parent.
    let body = r#"<xsl:template match="/"><out><xsl:apply-templates select="//a"/><xsl:apply-templates select="//@x"/></out></xsl:template>
        <xsl:template match="a">[<xsl:number/>|<xsl:number level="multiple" count="a"/>|<xsl:number count="a|b"/>]</xsl:template>
        <xsl:template match="@x">(<xsl:number/>|<xsl:number count="a"/>)</xsl:template>"#;
    let source = "<r><a/><b/><a/>t<a x='1'><a/><b/><a/></a></r>";
    assert_eq!(
        run(body, source),
        "<out>[1|1|1][2|2|3][3|3|4][1|3.1|1][2|3.2|3](1|3)</out>"
    );
}

#[test]
fn number_without_from_climbs_from_the_node_numbered() {
    // Without `from`, the nodes counted are found from the node numbered
    // upwards. With the default count, an element is numbered with its
    // ancestors of the same name, and any other node alone. With a count
    // pattern, the nearest counted node (`level="single"`) or every
    // counted ancestor (`level="multiple"`) is taken, also from an
    // attribute and in a tree whose top is an element; a pattern that
    // matches nothing gives no number. With `from`, the numbers start
    // below the nearest node it matches, and it changes nothing when it
    // matches no ancestor.
    let body = r#"<xsl:template match="/">
  <xsl:variable name="v" as="element()"><s><p/><p><i/></p></s></xsl:variable>
  <out>
    <xsl:for-each select="//a | //a/text() | //a/comment() | //@x"><m><xsl:number level="multiple" format="1.1"/></m></xsl:for-each>
    <d><xsl:number level="multiple"/></d>
    <xsl:for-each select="//i | //@y"><s><xsl:number count="p"/>,<xsl:number count="s | p" level="multiple" format="1.1"/>,<xsl:number count="q"/>,<xsl:number count="q" level="multiple"/></s></xsl:for-each>
    <xsl:for-each select="$v//i, $v"><v><xsl:number count="s | p" level="multiple" format="1.1"/>,<xsl:number count="p"/></v></xsl:for-each>
    <xsl:for-each select="//i"><f><xsl:number from="s" count="p"/>,<xsl:number from="s" level="multiple" count="s | p | i" format="1.1"/>,<xsl:number from="p"/>,<xsl:number from="p" level="multiple"/>,<xsl:number from="q" level="multiple" count="p | i" format="1.1"/></f></xsl:for-each>
  </out>
</xsl:template>"#;
    let source = r#"<r><a x="1">t<a><!--c--><a/></a><b/><a/></a><s><p/><p><i y="2"/>u<i/></p><s><p><i/></p></s></s></r>"#;
    assert_eq!(
        run(body, source),
        "<out><m>1</m><m>1</m><m>1</m><m>1.1</m><m>1</m><m>1.1.1</m><m>1.2</m>\
         <d>1</d>\
         <s>2,1.2,,</s><s>2,1.2,,</s><s>2,1.2,,</s><s>1,1.3.1,,</s>\
         <v>1.2,2</v><v>1,</v>\
         <f>2,1.2.1,1,1,2.1</f><f>2,1.2.2,2,2,2.2</f><f>1,3.1.1,1,1,1.1</f></out>"
    );
}

#[test]
fn keys_on_named_elements_read_only_those_elements() {
    // Keys whose patterns each name their elements index only those
    // elements; the patterns still decide (`n:b[@n]`), and a subtree
    // given as the third argument includes its own top.
    let body = r#"<xsl:key name="k" match="a | n:b[@n]" use="@n" xmlns:n="urn:n"/>
<xsl:key name="g" match="*[@n]" use="@n"/>
<xsl:template match="/">
  <out>{key('k', ('1', '2', '3'))/name()} | {key('g', '2')/name()} | {key('k', '1', (//a)[1])/@x}</out>
</xsl:template>"#;
    let source = r#"<d xmlns:n="urn:n"><a n="1" x="top"><a n="1" x="in"/></a><n:b n="2"/><n:b/><c n="3"/><b n="2"/></d>"#;
    assert_eq!(run(body, source), "<out>a a n:b | n:b b | top in</out>");
}

#[test]
fn keys_on_named_attributes_read_only_those_attributes() {
    // Keys whose patterns each name their attributes (or elements) index
    // only those nodes. The patterns still decide (`@r[. != 'x']`,
    // `a/@n:s`), an attribute in a namespace is told from one in none,
    // and a top given as the third argument is included when it is such
    // an attribute itself.
    let body = r#"<xsl:key name="k" match="@r[. != 'x'] | a/@n:s" use="string(.)" xmlns:n="urn:n"/>
<xsl:key name="m" match="@r | b" use="string(.)"/>
<xsl:key name="g" match="@*" use="string(.)"/>
<xsl:template match="/">
  <out>{key('k', ('1', '2', 'x', '9'))/concat(name(..), '/', name())} | {key('m', ('1', 'B'))/name()} | {key('g', '1')/name()} | {key('k', '1', (//@r)[1])/name()} | {key('k', '2', //b)/name(..)}</out>
</xsl:template>"#;
    let source = r#"<d xmlns:n="urn:n"><a r="1" n:s="2" s="2"><a r="x" n:r="9"/></a><b r="2" n:s="2">B</b><c r="1"/></d>"#;
    assert_eq!(
        run(body, source),
        "<out>a/r a/n:s b/r c/r | r b r | r r | r | b</out>"
    );
}

#[test]
fn named_templates_see_the_callers_mode_through_other_named_templates() {
    // Only templates that read the caller's mode or rule get it passed;
    // `outer` reads neither itself but calls `inner`, which does.
    let body = r##"<xsl:template match="/"><out><xsl:apply-templates select="r/a" mode="m"><xsl:with-param name="t" select="'T'" tunnel="yes"/></xsl:apply-templates></out></xsl:template>
        <xsl:template match="a" mode="m" priority="2"><xsl:call-template name="outer"/><xsl:call-template name="plain"/></xsl:template>
        <xsl:template match="a" mode="m">next</xsl:template>
        <xsl:template match="b" mode="m">m:b</xsl:template>
        <xsl:template match="b">default:b</xsl:template>
        <xsl:template name="outer">[<xsl:call-template name="inner"/>]</xsl:template>
        <xsl:template name="inner"><xsl:apply-templates select="b" mode="#current"/>,<xsl:next-match/></xsl:template>
        <xsl:template name="plain"><xsl:param name="t" tunnel="yes"/>(<xsl:value-of select="$t"/>)</xsl:template>"##;
    assert_eq!(run(body, "<r><a><b/></a></r>"), "<out>[m:b,next](T)</out>");
}

#[test]
fn fixed_names_of_computed_elements_and_attributes() {
    // A name without a value template is worked out when the stylesheet
    // is compiled; it gives what the same name computed at run time does.
    let body = r##"<xsl:template match="/"><out xmlns:p="urn:p">
          <xsl:element name="a"><xsl:attribute name="b">1</xsl:attribute><xsl:attribute name=" p:c " select="2"/></xsl:element>
          <xsl:element name="p:d"/>
          <xsl:element name="e" namespace="urn:e"><xsl:attribute name="q:f" namespace="urn:f">3</xsl:attribute></xsl:element>
          <xsl:element name="{'a'}"><xsl:attribute name="{'p:c'}" select="2"/></xsl:element>
        </out></xsl:template>"##;
    assert_eq!(
        run(body, "<r/>"),
        r#"<out xmlns:p="urn:p"><a b="1" p:c="2"/><p:d/><e xmlns="urn:e" xmlns:q="urn:f" q:f="3"/><a p:c="2"/></out>"#
    );
    // A wrong fixed name is an error only when its instruction runs.
    let wrong = |test: &str| {
        format!(
            r##"<xsl:template match="/"><out><xsl:if test="{test}"><xsl:attribute name="u:x">1</xsl:attribute><xsl:element name="1a"/></xsl:if></out></xsl:template>"##
        )
    };
    assert_eq!(run(&wrong("false()"), "<r/>"), "<out/>");
    assert_eq!(error(&wrong("true()"), "<r/>"), "XTDE0860");
    assert_eq!(
        error(
            r##"<xsl:template match="/"><out><xsl:element name="1a"/></out></xsl:template>"##,
            "<r/>"
        ),
        "XTDE0820"
    );
    assert_eq!(
        error(
            r##"<xsl:template match="/"><out><xsl:attribute name="xmlns">1</xsl:attribute></out></xsl:template>"##,
            "<r/>"
        ),
        "XTDE0855"
    );
}

#[test]
fn names_computed_at_run_time_with_and_without_a_prefix() {
    // A name read from the source. Without a prefix it is in the
    // namespace the `namespace` attribute gives, otherwise for an element
    // in the default namespace and for an attribute in none; space around
    // it is dropped. With a prefix it is in the namespace of the prefix,
    // or in the one given.
    let body = r##"<xsl:template match="/"><out xmlns="urn:d" xmlns:p="urn:p">
      <xsl:for-each select="//n">
        <xsl:element name="{@e}"><xsl:attribute name="{@a}">1</xsl:attribute></xsl:element>
        <xsl:element name="{@e}" namespace="{@u}"><xsl:attribute name="{@a}" namespace="{@u}">2</xsl:attribute></xsl:element>
      </xsl:for-each>
    </out></xsl:template>"##;
    let source = r#"<r><n e="a" a="b" u="urn:u"/><n e=" c " a=" d " u=""/><n e="p:e" a="p:f" u="urn:v"/><n e="xmlns" a="xml" u="urn:w"/></r>"#;
    assert_eq!(
        run(body, source),
        "<out xmlns=\"urn:d\" xmlns:p=\"urn:p\">\
         <a b=\"1\"/><a xmlns=\"urn:u\" xmlns:ns0=\"urn:u\" ns0:b=\"2\"/>\
         <c d=\"1\"/><c xmlns=\"\" d=\"2\"/>\
         <p:e p:f=\"1\"/><p:e xmlns:p=\"urn:v\" p:f=\"2\"/>\
         <xmlns xml=\"1\"/><xmlns xmlns=\"urn:w\" xmlns:ns0=\"urn:w\" ns0:xml=\"2\"/></out>"
    );
    // The errors of a name that is wrong, by instruction.
    let wrong = |instruction: &str, n: &str| {
        let body = format!(
            r##"<xsl:template match="/"><out xmlns:p="urn:p"><xsl:for-each select="//n">{instruction}</xsl:for-each></out></xsl:template>"##
        );
        error(&body, &format!("<r>{n}</r>"))
    };
    let element = r#"<xsl:element name="{@e}"/>"#;
    let attribute = r#"<e><xsl:attribute name="{@e}">1</xsl:attribute></e>"#;
    let xmlns = r#"<n e="a" u="http://www.w3.org/2000/xmlns/"/>"#;
    assert_eq!(wrong(element, r#"<n e="1a"/>"#), "XTDE0820");
    assert_eq!(wrong(element, r#"<n e=""/>"#), "XTDE0820");
    assert_eq!(wrong(element, r#"<n e=":a"/>"#), "XTDE0820");
    assert_eq!(wrong(element, r#"<n e="u:a"/>"#), "XTDE0830");
    assert_eq!(
        wrong(r#"<xsl:element name="{@e}" namespace="{@u}"/>"#, xmlns),
        "XTDE0835"
    );
    assert_eq!(wrong(attribute, r#"<n e="1a"/>"#), "XTDE0850");
    assert_eq!(wrong(attribute, r#"<n e="xmlns"/>"#), "XTDE0855");
    assert_eq!(wrong(attribute, r#"<n e="u:a"/>"#), "XTDE0860");
    assert_eq!(
        wrong(
            r#"<e><xsl:attribute name="{@e}" namespace="{@u}">1</xsl:attribute></e>"#,
            xmlns
        ),
        "XTDE0865"
    );
}

#[test]
fn simple_content_of_attributes_text_comments_and_instructions() {
    // The content of an attribute, text node, comment or processing
    // instruction as one string (section 5.7.2): the items of `select`
    // joined with a space or the separator; in a sequence constructor,
    // text nodes next to one another merged, and the separator (none by
    // default) between the values. Content of text only (literal text,
    // xsl:text, xsl:value-of, under xsl:if and xsl:choose) gives the
    // same string without its nodes being made.
    let body = r##"<xsl:template match="/">
  <out>
    <a><xsl:attribute name="lit">x</xsl:attribute><xsl:attribute name="sel" select="//i/@n"/><xsl:attribute name="sep" select="//i/@n" separator="+"/><xsl:attribute name="none" select="()"/></a>
    <b><xsl:attribute name="mix">a<xsl:value-of select="//i/@n"/><xsl:if test="r/i">b</xsl:if><xsl:if test="r/none">c</xsl:if><xsl:choose><xsl:when test="r/i[3]">d</xsl:when><xsl:otherwise><xsl:text>e</xsl:text></xsl:otherwise></xsl:choose></xsl:attribute></b>
    <c><xsl:attribute name="nodes" separator="-"><xsl:sequence select="1, 2"/>a<xsl:text>b</xsl:text><xsl:sequence select="3"/><xsl:copy-of select="r/i[1]"/>c</xsl:attribute></c>
    <d><xsl:value-of separator="-">a<xsl:value-of select="(1, 2)"/>b</xsl:value-of>|<xsl:value-of select="//i/@n" separator=""/>|<xsl:value-of separator="-"><xsl:sequence select="1, 2"/>a<xsl:text>b</xsl:text><xsl:sequence select="3"/></xsl:value-of>|<xsl:value-of select="//i"/></d>
    <xsl:comment>a<xsl:value-of select="//i/@n"/> <xsl:sequence select="1, 2"/></xsl:comment>
    <xsl:processing-instruction name="p">a<xsl:sequence select="1, 2"/>b</xsl:processing-instruction>
    <e a="{//i/@n}-{()}-{'x', 'y'}">{//i/@n}-{1, 2}</e>
  </out>
</xsl:template>"##;
    assert_eq!(
        run(body, r#"<r><i n="1">p</i><i n="2">q</i></r>"#),
        "<out><a lit=\"x\" sel=\"1 2\" sep=\"1+2\" none=\"\"/>\
         <b mix=\"a1 2be\"/>\
         <c nodes=\"1-2-ab-3-p-c\"/>\
         <d>a1 2b|12|1-2-ab-3|p q</d>\
         <!--a1 2 1 2--><?p a 1 2 b?>\
         <e a=\"1 2--x y\">1 2-1 2</e></out>"
    );
    // A function item cannot be content.
    assert_eq!(
        error(
            r##"<xsl:template match="/"><out><xsl:attribute name="a" select="true#0"/></out></xsl:template>"##,
            "<r/>"
        ),
        "FOTY0013"
    );
}

#[test]
fn attributes_in_element_content_follow_the_xslt_rules() {
    // A later attribute of the same name wins; one after other content is
    // an error.
    let body = r##"<xsl:template match="/"><out a="0"><xsl:attribute name="a">1</xsl:attribute><xsl:attribute name="b">2</xsl:attribute><xsl:if test="true()"><xsl:attribute name="a">3</xsl:attribute></xsl:if><c/></out></xsl:template>"##;
    assert_eq!(run(body, "<r/>"), r#"<out b="2" a="3"><c/></out>"#);
    assert_eq!(
        error(
            r##"<xsl:template match="/"><out><c/><xsl:attribute name="a">1</xsl:attribute></out></xsl:template>"##,
            "<r/>"
        ),
        "XTDE0410"
    );
    // The element is built as its content comes, and the rules hold for
    // attributes that are copied, that come from a template or from an
    // attribute set, and for the elements inside.
    let body = r##"<xsl:attribute-set name="s"><xsl:attribute name="a">S</xsl:attribute><xsl:attribute name="d">S</xsl:attribute></xsl:attribute-set>
<xsl:template match="/"><out a="0" b="0"><xsl:copy-of select="r/@*"/><xsl:attribute name="c">9</xsl:attribute><in a="i"><xsl:attribute name="a">j</xsl:attribute><xsl:apply-templates select="r/@b"/>t</in><xsl:apply-templates select="r"/><xsl:element name="e" use-attribute-sets="s"><xsl:attribute name="a">E</xsl:attribute></xsl:element><xsl:value-of select="'x'"/></out></xsl:template>
<xsl:template match="@b"><xsl:attribute name="b" select=". * 2"/><xsl:attribute name="e" select="."/></xsl:template>
<xsl:template match="r"><xsl:copy><xsl:attribute name="a">z</xsl:attribute><xsl:copy-of select="@b, @a"/><k/></xsl:copy></xsl:template>"##;
    assert_eq!(
        run(body, r#"<r a="1" b="2" c="3"/>"#),
        r#"<out a="1" b="2" c="9"><in a="j" b="4" e="2">t</in><r b="2" a="1"><k/></r><e d="S" a="E"/>x</out>"#
    );
    // The attribute that is replaced leaves nothing, not the namespace
    // its prefix would have declared.
    let body = r##"<xsl:template match="/"><out><xsl:attribute name="p:a" namespace="urn:n">1</xsl:attribute><xsl:attribute name="q:a" namespace="urn:n">2</xsl:attribute></out></xsl:template>"##;
    assert_eq!(run(body, "<r/>"), r#"<out xmlns:q="urn:n" q:a="2"/>"#);
    // An attribute after content that a template gave, and after none.
    let body = r##"<xsl:template match="/"><out><xsl:apply-templates select="r/node()"/><xsl:attribute name="a">1</xsl:attribute></out></xsl:template>"##;
    assert_eq!(error(body, "<r>t</r>"), "XTDE0410");
    assert_eq!(error(body, "<r><c>t</c></r>"), "XTDE0410");
    assert_eq!(run(body, "<r><c/></r>"), r#"<out a="1"/>"#);
    assert_eq!(run(body, "<r/>"), r#"<out a="1"/>"#);
    // Inside an element of the content, too.
    let body = r##"<xsl:template match="/"><out><xsl:attribute name="a">1</xsl:attribute><in><c/><xsl:copy-of select="r/@a"/></in></out></xsl:template>"##;
    assert_eq!(error(body, r#"<r a="1"/>"#), "XTDE0410");
}

#[test]
fn deep_skip_still_processes_a_document_nodes_children() {
    // The deep-skip built-in rule skips elements and their subtrees, but
    // a document node applies templates to its children.
    let body = r#"<xsl:mode on-no-match="deep-skip"/>
<xsl:template match="b">[{.}]</xsl:template>"#;
    assert_eq!(run(body, "<b>x<c>y</c></b>"), "[xy]");
    assert_eq!(run(body, "<a><b>x</b></a>"), "");
}

#[test]
fn default_priorities_of_steps_on_other_forward_axes() {
    // A single step on any forward axis takes its node test's priority
    // (`descendant::*` is -0.5), and `document-node(element(*))` takes
    // that of `element(*)`, so a rule at -0.25 beats both.
    let body = r#"<xsl:template match="/"><out><xsl:apply-templates select="//c"/>|<xsl:apply-templates select="." mode="d"/></out></xsl:template>
<xsl:template match="descendant::*">desc</xsl:template>
<xsl:template match="node()" priority="-0.25">node</xsl:template>
<xsl:template match="document-node(element(*))" mode="d">doc(element)</xsl:template>
<xsl:template match="document-node()" mode="d" priority="-0.25">doc</xsl:template>"#;
    assert_eq!(run(body, "<a><b><c/></b></a>"), "<out>node|doc</out>");
}

#[test]
fn deterministic_and_cached_functions_keep_their_results() {
    // `new-each-time="no"` returns the same nodes for the same
    // arguments, which must have the same type as well as value.
    // `cache="yes"` alone keeps a result only when reusing it cannot be
    // told from running the body again: not a new node, and not after a
    // message. Without kept results `f:fib(80)` would not end.
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0" expand-text="yes" xmlns:f="urn:f"
    xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="f xs">
<xsl:function name="f:same" new-each-time="no">
  <xsl:param name="n"/>
  <e>{{$n instance of xs:integer}}</e>
</xsl:function>
<xsl:function name="f:new" cache="yes">
  <xsl:param name="n"/>
  <e>{{$n}}</e>
</xsl:function>
<xsl:function name="f:loud" cache="yes" as="xs:integer">
  <xsl:param name="n" as="xs:integer"/>
  <xsl:message>loud {{$n}}</xsl:message>
  <xsl:sequence select="$n"/>
</xsl:function>
<xsl:function name="f:fib" cache="yes" as="xs:integer">
  <xsl:param name="n" as="xs:integer"/>
  <xsl:sequence select="if ($n le 2) then 1 else f:fib($n - 1) + f:fib($n - 2)"/>
</xsl:function>
<xsl:template name="xsl:initial-template">
  <out same="{{count((f:same(1), f:same(1), f:same(2)) | ())}} {{f:same(1.0)}} {{f:same(1)}}"
       new="{{count((f:new(1), f:new(1)) | ())}}"
       loud="{{f:loud(1) + f:loud(1)}}"
       fib="{{f:fib(80)}}"/>
</xsl:template>
</xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
    let sink = std::sync::Arc::new(urdr_xslt::Messages::default());
    let messages = sink.clone();
    // The recursion is 80 calls deep, which needs more stack than a
    // test thread has in a debug build. The options are made on the
    // thread that runs: they hold values, which belong to one thread.
    let run = move || {
        let options = TransformOptions {
            messages: Some(messages),
            ..TransformOptions::default()
        };
        let result = transform(&s, options).unwrap().principal;
        let params = urdr_xml_serialize::Params {
            omit_xml_declaration: true,
            ..urdr_xml_serialize::Params::default()
        };
        urdr_xml_serialize::serialize(&result, &params).unwrap()
    };
    let out = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(
        out,
        r#"<out same="2 false true" new="2" loud="2" fib="23416728348467685"/>"#
    );
    assert_eq!(sink.take().len(), 2);
}

#[test]
fn attribute_value_templates_are_simple_content() {
    // Adjacent text nodes join without a space and empty ones drop out;
    // other items take a space between them.
    let body = r#"<xsl:function name="f:t" as="text()*" xmlns:f="urn:f">
  <xsl:param name="p"/>
  <xsl:text/>[<xsl:value-of select="$p"/>]<xsl:text/>
</xsl:function>
<xsl:template match="/" xmlns:f="urn:f">
  <out xsl:exclude-result-prefixes="f" text="{f:t(0)}{f:t(1)}" nodes="{a/text()}" items="{1, 2}{a/b}" mixed="{a/node()}"/>
</xsl:template>"#;
    assert_eq!(
        run(body, "<a>x<b>y</b><b>z</b>w<!--c-->v</a>"),
        r#"<out text="[0][1]" nodes="xwv" items="1 2y z" mixed="x y z w c v"/>"#
    );
}

#[test]
fn attribute_value_templates_with_xslt_1_behaviour_take_the_first_item() {
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="1.0">
  <xsl:template match="/"><out first="{{1, 2, 3}}" empty="{{()}}" node="{{a/b}}"><in xsl:version="3.0" all="{{1, 2, 3}}"/></out></xsl:template>
</xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
    let tree = parse_source(
        b"<a><b>y</b><b>z</b></a>",
        ParseOptions::default(),
        &SpaceRules::of(&s),
    )
    .unwrap();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        ..TransformOptions::default()
    };
    let result = transform(&s, options).unwrap().principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    assert_eq!(
        urdr_xml_serialize::serialize(&result, &params).unwrap(),
        r#"<out first="1" empty="" node="y"><in all="1 2 3"/></out>"#
    );
}

/// Serves imported modules from memory, by URI.
struct Modules(HashMap<&'static str, String>);

impl urdr_xslt::ModuleLoader for Modules {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        self.0
            .get(uri)
            .map(|t| t.as_bytes().to_vec())
            .ok_or_else(|| format!("no module {uri}"))
    }
}

#[test]
fn a_static_variable_keeps_its_compile_time_value() {
    // `$q` is computed when the stylesheet is compiled, from the static
    // `$p` of the imported module. At run time `$p` is the variable of
    // higher precedence, which is not static; `$q` does not follow it.
    let module =
        |body: &str| format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
    let loader = Modules(HashMap::from([(
        "file:///s/a.xsl",
        module(r#"<xsl:variable name="p" static="yes" select="1"/>"#),
    )]));
    let options = CompileOptions {
        loader: Some(&loader),
        ..CompileOptions::default()
    };
    let text = module(
        r#"<xsl:import href="a.xsl"/>
           <xsl:variable name="p" select="0"/>
           <xsl:variable name="q" static="yes" select="$p + 10"/>
           <xsl:template name="xsl:initial-template"><out p="{$p}" q="{$q}"/></xsl:template>"#,
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let result = transform(&s, TransformOptions::default())
        .unwrap()
        .principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    assert_eq!(
        urdr_xml_serialize::serialize(&result, &params).unwrap(),
        r#"<out p="0" q="11"/>"#
    );
}

#[test]
fn modules_embedded_in_documents_and_written_in_external_entities() {
    let module =
        |body: &str| format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
    let loader = Modules(HashMap::from([
        // A stylesheet embedded in another document, named by its ID.
        (
            "file:///s/doc.xml",
            format!(
                r#"<doc><xsl:stylesheet {XSL} version="3.0" xml:id="inner"><xsl:variable name="e" select="'embedded'"/></xsl:stylesheet></doc>"#
            ),
        ),
        // Declarations written in an external entity: its location is
        // their base URI, so `d.xsl` is the one beside it.
        (
            "file:///s/x/c.ent",
            r#"<xsl:import href="d.xsl"/><xsl:variable name="base" select="static-base-uri()"/>"#
                .to_owned(),
        ),
        (
            "file:///s/x/d.xsl",
            module(r#"<xsl:variable name="d" select="'beside the entity'"/>"#),
        ),
    ]));
    let options = CompileOptions {
        loader: Some(&loader),
        ..CompileOptions::default()
    };
    let text = format!(
        r#"<!DOCTYPE xsl:stylesheet [<!ENTITY c SYSTEM "x/c.ent">]>
           <xsl:stylesheet {XSL} version="3.0">&c;<xsl:include href="doc.xml#inner"/>
           <xsl:template name="xsl:initial-template"><out e="{{$e}}" d="{{$d}}" base="{{$base}}" here="{{static-base-uri()}}"/></xsl:template>
           </xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let result = transform(&s, TransformOptions::default())
        .unwrap()
        .principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    assert_eq!(
        urdr_xml_serialize::serialize(&result, &params).unwrap(),
        r#"<out e="embedded" d="beside the entity" base="file:///s/x/c.ent" here="file:///s/main.xsl"/>"#
    );
    // A fragment that names no stylesheet of the document.
    let text = module(r#"<xsl:include href="doc.xml#other"/>"#);
    let e = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap_err();
    assert_eq!(e.code(), "XTSE0165");
}

#[test]
fn apply_imports_looks_only_at_modules_imported_into_the_current_level() {
    // `b` is imported after `a`, so it has higher precedence, but `a` is
    // not imported into `b`: `xsl:apply-imports` in a rule of `b` goes
    // to the built-in rule, not to `a`'s rule. From the importing module
    // both are reached, the higher precedence first.
    let module =
        |body: &str| format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
    let loader = Modules(HashMap::from([
        (
            "file:///s/a.xsl",
            module(r#"<xsl:template match="x">A<xsl:apply-imports/></xsl:template>"#),
        ),
        (
            "file:///s/b.xsl",
            module(
                r#"<xsl:template match="x">B<xsl:apply-imports/></xsl:template>
                   <xsl:template match="y">b<xsl:next-match/></xsl:template>"#,
            ),
        ),
    ]));
    let options = CompileOptions {
        loader: Some(&loader),
        ..CompileOptions::default()
    };
    let text = module(
        r#"<xsl:import href="a.xsl"/><xsl:import href="b.xsl"/>
           <xsl:template match="/"><out><xsl:apply-templates select="r/*"/></out></xsl:template>
           <xsl:template match="x">M<xsl:apply-imports/></xsl:template>
           <xsl:template match="y">m<xsl:apply-imports/></xsl:template>"#,
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let tree = parse_source(
        b"<r><x>1</x><y>2</y></r>",
        ParseOptions::default(),
        &SpaceRules::of(&s),
    )
    .unwrap();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        ..TransformOptions::default()
    };
    let result = transform(&s, options).unwrap().principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    assert_eq!(
        urdr_xml_serialize::serialize(&result, &params).unwrap(),
        "<out>MB1mb2</out>"
    );
}

#[test]
fn copies_declare_namespaces_in_the_order_of_the_original() {
    let body = r##"<xsl:template match="@*|node()"><xsl:copy><xsl:apply-templates select="@*|node()"/></xsl:copy></xsl:template>"##;
    // Not sorted by prefix: as the source declares them, and an inner
    // element declares only what its parent does not.
    let source = r#"<r xmlns:z="urn:z" xmlns:b="urn:b" xmlns:m="urn:m" xml:lang="en"><x xmlns:a="urn:a" xmlns:b="urn:b2" b:k="1"><y/></x></r>"#;
    assert_eq!(run(body, source), source);
    // `copy-namespaces="no"` keeps only what the names need.
    let body = r##"<xsl:template match="@*|node()"><xsl:copy copy-namespaces="no"><xsl:apply-templates select="@*|node()"/></xsl:copy></xsl:template>"##;
    assert_eq!(
        run(body, source),
        r#"<r xml:lang="en"><x xmlns:b="urn:b2" b:k="1"><y/></x></r>"#
    );
}

#[test]
fn an_error_in_a_pattern_predicate_is_no_match() {
    // The first `a` cannot be tested by the first rule (its `n` is no
    // integer), so that rule does not match it (section 5.5.4).
    let body = r#"<xsl:template match="/"><out><xsl:apply-templates select="r/a"/></out></xsl:template>
        <xsl:template match="a[xs:integer(@n) gt 1]" xmlns:xs="http://www.w3.org/2001/XMLSchema">big </xsl:template>
        <xsl:template match="a">any </xsl:template>"#;
    assert_eq!(
        run(body, r#"<r><a n="x"/><a n="2"/></r>"#),
        "<out>any big </out>"
    );
}

#[test]
fn catch_tells_where_the_error_was_raised() {
    // What the catch reports of an error in `content`, which starts line 3
    // of the stylesheet; line 5 has a template to call.
    let caught = |content: &str| {
        run(
            &format!(
                "\n<xsl:template name=\"xsl:initial-template\" xmlns:err=\"http://www.w3.org/2005/xqt-errors\" xmlns:xs=\"http://www.w3.org/2001/XMLSchema\"><xsl:try>\n\
                 {content}\n\
                 <xsl:catch errors=\"*\" select=\"$err:module, $err:line-number, $err:column-number\"/></xsl:try></xsl:template>\n\
                 <xsl:template name=\"t\"><xsl:param name=\"p\" as=\"xs:integer\" select=\"'x'\" xmlns:xs=\"http://www.w3.org/2001/XMLSchema\"/><xsl:message terminate=\"yes\"/></xsl:template>"
            ),
            "",
        )
    };
    // An expression: where it is written.
    assert_eq!(caught(r#"<a b="{1 div 0}"/>"#), "file:///s/main.xsl 3 8");
    assert_eq!(
        caught(
            "<xsl:for-each select=\"1 to 2\">\n<xsl:value-of select=\"1,  xs:date(.)\"/></xsl:for-each>"
        ),
        "file:///s/main.xsl 4 27"
    );
    // Under an `xml:base`, which gives the code a scope of its own.
    assert_eq!(
        caught(r#"<e xml:base="http://x/"><xsl:sequence select="1 div 0"/></e>"#),
        "file:///s/main.xsl 3 47"
    );
    // An instruction's own error: its start tag.
    assert_eq!(
        caught(r#"<e><xsl:message terminate="yes"/></e>"#),
        "file:///s/main.xsl 3 4"
    );
    assert_eq!(
        caught(
            r#"<xsl:variable name="v" as="xs:integer" select="'x'"/><xsl:sequence select="$v"/>"#
        ),
        "file:///s/main.xsl 3 1"
    );
    assert_eq!(
        caught(r#" <xsl:element name="{'a b'}"/>"#),
        "file:///s/main.xsl 3 2"
    );
    // An engine error raised again under its XSLT code (`XTDE0420`)
    // keeps its place.
    assert_eq!(
        caught(r#"<e/><xsl:document><xsl:attribute name="a"/></xsl:document>"#),
        "file:///s/main.xsl 3 19"
    );
    // In a template that is called: the place in that template.
    assert_eq!(
        caught(r#"<xsl:call-template name="t"/>"#),
        "file:///s/main.xsl 5 24"
    );
    assert_eq!(
        caught(
            r#"<xsl:call-template name="t"><xsl:with-param name="p" select="1"/></xsl:call-template>"#
        ),
        "file:///s/main.xsl 5 118"
    );
}

#[test]
fn catch_names_the_xslt_codes_of_engine_errors() {
    let caught = |content: &str, code: &str| {
        run(
            &format!(
                r#"<xsl:template name="xsl:initial-template">
                     <out><xsl:try>{content}<xsl:catch errors="err:{code}" xmlns:err="http://www.w3.org/2005/xqt-errors">caught</xsl:catch></xsl:try></out>
                   </xsl:template>"#
            ),
            "",
        )
    };
    // An attribute in a document node.
    assert_eq!(
        caught(
            r#"<xsl:document><xsl:attribute name="a"/></xsl:document>"#,
            "XTDE0420"
        ),
        "<out>caught</out>"
    );
    // A function item in the content of an element.
    assert_eq!(
        caught(r#"<e><xsl:sequence select="abs#1"/></e>"#, "XTDE0450"),
        "<out>caught</out>"
    );
}

#[test]
fn accumulator_values_of_a_tree() {
    let acc = |rule: &str| {
        format!(
            r#"<xsl:accumulator name="n" initial-value="0">{rule}</xsl:accumulator>
               <xsl:mode use-accumulators="n"/>"#
        )
    };
    let count = acc(r#"<xsl:accumulator-rule match="a" select="$value + 1"/>"#);
    // Before and after each node, also when many nodes ask.
    assert_eq!(
        run(
            &format!(
                r#"{count}<xsl:template match="/"><out><xsl:value-of select="r/a ! (accumulator-before('n') || '/' || accumulator-after('n'))"/></out></xsl:template>"#
            ),
            "<r><a><a/></a><a/></r>"
        ),
        "<out>1/2 3/3</out>"
    );
    // A rule that fails at one node leaves the values before it.
    let failing = acc(r#"<xsl:accumulator-rule match="a" select="$value + 1"/>
                         <xsl:accumulator-rule match="b" select="1 idiv 0"/>"#);
    let ask = |which: &str| {
        format!(
            r#"{failing}<xsl:template match="/"><out><xsl:value-of select="r/a[{which}]/accumulator-before('n')"/></out></xsl:template>"#
        )
    };
    assert_eq!(run(&ask("1"), "<r><a/><b/><a/></r>"), "<out>1</out>");
    assert_eq!(error(&ask("2"), "<r><a/><b/><a/></r>"), "FOAR0001");
    // A rule may ask for its own accumulator at an earlier node, not at
    // its own (XTDE3400).
    let earlier = acc(
        r#"<xsl:accumulator-rule match="a" select="$value + count(preceding-sibling::a[1]/accumulator-after('n'))"/>"#,
    );
    assert_eq!(
        run(
            &format!(
                r#"{earlier}<xsl:template match="/"><out><xsl:value-of select="r/a ! accumulator-before('n')"/></out></xsl:template>"#
            ),
            "<r><a/><a/><a/></r>"
        ),
        "<out>0 1 2</out>"
    );
    let own = acc(r#"<xsl:accumulator-rule match="a" select="accumulator-before('n')"/>"#);
    assert_eq!(
        error(
            &format!(
                r#"{own}<xsl:template match="/"><out><xsl:value-of select="r/a/accumulator-before('n')"/></out></xsl:template>"#
            ),
            "<r><a/></r>"
        ),
        "XTDE3400"
    );
    // Without a context item: XTDE3350.
    assert_eq!(
        error(
            &format!(
                r#"{count}<xsl:function name="f:f" xmlns:f="urn:f"><xsl:sequence select="accumulator-before('n')"/></xsl:function>
                   <xsl:template match="/"><out><xsl:value-of select="f:f()" xmlns:f="urn:f"/></out></xsl:template>"#
            ),
            "<r><a/></r>"
        ),
        "XTDE3350"
    );
    // A value of the wrong type is a type error of the rule.
    let typed = r#"<xsl:accumulator name="n" as="xs:integer" initial-value="0" xmlns:xs="http://www.w3.org/2001/XMLSchema">
                     <xsl:accumulator-rule match="a" select="'x'"/></xsl:accumulator>
                   <xsl:mode use-accumulators="n"/>
                   <xsl:template match="/"><out><xsl:value-of select="r/a/accumulator-before('n')"/></out></xsl:template>"#;
    assert_eq!(error(typed, "<r><a/></r>"), "XPTY0004");
}

#[test]
fn merge_reports_an_unsorted_input_where_it_reaches_it() {
    let merge = |items: &str| {
        format!(
            r#"<xsl:template name="xsl:initial-template"><out><xsl:merge>
                 <xsl:merge-source select="{items}"><xsl:merge-key select="."/></xsl:merge-source>
                 <xsl:merge-action><g><xsl:sequence select="6 idiv (current-merge-key() - 1)"/></g></xsl:merge-action>
               </xsl:merge></out></xsl:template>"#
        )
    };
    assert_eq!(
        run(&merge("2, 3, 4"), ""),
        "<out><g>6</g><g>3</g><g>2</g></out>"
    );
    // The group of 1 fails before the merge reads as far as the item
    // that is out of order.
    assert_eq!(error(&merge("1, 3, 2"), ""), "FOAR0001");
    // Here the merge reaches it first: the group of 3 cannot be closed.
    assert_eq!(error(&merge("2, 3, 1"), ""), "XTDE2220");
    // `for-each-source` takes strings.
    let sources = r#"<xsl:template name="xsl:initial-template"><out><xsl:merge>
                 <xsl:merge-source for-each-source="1 to 2" select="*"><xsl:merge-key select="."/></xsl:merge-source>
                 <xsl:merge-action><g/></xsl:merge-action>
               </xsl:merge></out></xsl:template>"#;
    assert_eq!(error(sources, ""), "XPTY0004");
    // A name no merge source has.
    let named = r#"<xsl:template name="xsl:initial-template"><out><xsl:merge>
                 <xsl:merge-source name="a" select="1, 2"><xsl:merge-key select="."/></xsl:merge-source>
                 <xsl:merge-action><xsl:sequence select="current-merge-group('b')"/></xsl:merge-action>
               </xsl:merge></out></xsl:template>"#;
    assert_eq!(error(named, ""), "XTDE3490");
}

/// Documents in memory, by URI.
#[derive(Debug)]
struct Documents(HashMap<&'static str, &'static str>);

impl urdr_xq_exec::AvailableDocuments for Documents {
    fn doc(&self, uri: &str) -> Result<urdr_xdm::NodeHandle, urdr_xq_exec::DynamicError> {
        let missing = || {
            urdr_xq_exec::DynamicError::w3c(
                "FODC0002",
                format!("no document {uri}"),
                urdr_xq_plan::Span::default(),
            )
        };
        let text = self.0.get(uri).ok_or_else(missing)?;
        let options = ParseOptions {
            base_uri: Some(uri),
            ..ParseOptions::default()
        };
        urdr_xml_parse::parse_tree(text.as_bytes(), options)
            .map(|t| t.root_handle())
            .map_err(|_| missing())
    }
    fn collection(
        &self,
        _: Option<&str>,
    ) -> Result<Vec<urdr_xdm::NodeHandle>, urdr_xq_exec::DynamicError> {
        Ok(Vec::new())
    }
    fn uri_collection(&self, _: Option<&str>) -> Result<Vec<String>, urdr_xq_exec::DynamicError> {
        Ok(Vec::new())
    }
    fn unparsed_text(
        &self,
        uri: &str,
        _: Option<&str>,
    ) -> Result<String, urdr_xq_exec::DynamicError> {
        self.0.get(uri).map(|t| (*t).to_owned()).ok_or_else(|| {
            urdr_xq_exec::DynamicError::w3c(
                "FOUT1170",
                format!("no text {uri}"),
                urdr_xq_plan::Span::default(),
            )
        })
    }
}

fn run_with_documents(body: &str, documents: Documents) -> Result<String, String> {
    let options = TransformOptions {
        documents: Some(std::sync::Arc::new(documents)),
        ..TransformOptions::default()
    };
    run_with(body, "", options)
}

#[test]
fn a_streamable_merge_source_merges_snapshots() {
    // The items of a source declared streamable are snapshots: the
    // ancestors are there, their other children are not (section 15.4).
    let merge = |streamable: &str| {
        format!(
            r#"<xsl:template name="xsl:initial-template"><out><xsl:merge>
                 <xsl:merge-source for-each-source="'a.xml'" streamable="{streamable}" select="r/g/i"><xsl:merge-key select="@k"/></xsl:merge-source>
                 <xsl:merge-action><i g="{{../@n}}" h="{{count(/r/head)}}"/></xsl:merge-action>
               </xsl:merge></out></xsl:template>"#
        )
    };
    let documents = || {
        Documents(HashMap::from([(
            "file:///s/a.xml",
            r#"<r><head/><g n="1"><i k="a"/><i k="b"/></g></r>"#,
        )]))
    };
    assert_eq!(
        run_with_documents(&merge("yes"), documents()).unwrap(),
        r#"<out><i g="1" h="0"/><i g="1" h="0"/></out>"#
    );
    assert_eq!(
        run_with_documents(&merge("no"), documents()).unwrap(),
        r#"<out><i g="1" h="1"/><i g="1" h="1"/></out>"#
    );
}

#[test]
fn stream_available_needs_the_start_of_an_xml_document() {
    let body = r#"<xsl:template name="xsl:initial-template"><out>{stream-available('a.xml')} {stream-available('late.xml')} {stream-available('text.txt')} {stream-available('none.xml')}</out></xsl:template>"#;
    let documents = Documents(HashMap::from([
        ("file:///s/a.xml", "<r/>"),
        // Not well-formed later on: a streamed read would start.
        ("file:///s/late.xml", "<r><a></r>"),
        ("file:///s/text.txt", "no markup"),
    ]));
    assert_eq!(
        run_with_documents(body, documents).unwrap(),
        "<out>true true false false</out>"
    );
}

#[test]
fn attribute_sets_keep_the_callers_focus_mode_and_rule() {
    // The focus of the instruction that uses the set (section 10.2.2).
    let body = r##"<xsl:attribute-set name="s">
          <xsl:attribute name="p" select="position()"/><xsl:attribute name="of" select="last()"/>
          <xsl:attribute name="m"><xsl:apply-templates select="@n" mode="#current"/></xsl:attribute>
        </xsl:attribute-set>
        <xsl:template match="/"><out><xsl:apply-templates select="r/a" mode="m"/></out></xsl:template>
        <xsl:template match="a" mode="m"><a xsl:use-attribute-sets="s"/></xsl:template>
        <xsl:template match="@n" mode="m">in m</xsl:template>
        <xsl:template match="@n">unnamed</xsl:template>"##;
    assert_eq!(
        run(body, r#"<r><a n="1"/><a n="2"/></r>"#),
        r#"<out><a p="1" of="2" m="in m"/><a p="2" of="2" m="in m"/></out>"#
    );
    // The current template rule is the caller's, also through a named
    // template and a set that uses another.
    let body = r#"<xsl:attribute-set name="outer" use-attribute-sets="inner"/>
        <xsl:attribute-set name="inner"><xsl:attribute name="x"><xsl:next-match/></xsl:attribute></xsl:attribute-set>
        <xsl:template match="a" priority="2"><xsl:call-template name="t"/></xsl:template>
        <xsl:template name="t"><b xsl:use-attribute-sets="outer"/></xsl:template>
        <xsl:template match="a" priority="1">low</xsl:template>"#;
    assert_eq!(run(body, "<a/>"), r#"<b x="low"/>"#);
    // Tunnel parameters do not pass through an attribute set (section
    // 10.1.3).
    let body = r#"<xsl:attribute-set name="s"><xsl:attribute name="x"><xsl:call-template name="t"/></xsl:attribute></xsl:attribute-set>
        <xsl:template match="/"><xsl:call-template name="e"><xsl:with-param name="p" tunnel="yes" select="'passed'"/></xsl:call-template></xsl:template>
        <xsl:template name="e"><b xsl:use-attribute-sets="s"/></xsl:template>
        <xsl:template name="t"><xsl:param name="p" tunnel="yes" select="'default'"/>{$p}</xsl:template>"#;
    assert_eq!(run(body, "<a/>"), r#"<b x="default"/>"#);
}

#[test]
fn a_pattern_has_no_captured_substrings() {
    // In the pattern `regex-group(1)` is empty, so no item but the first
    // starts a group (section 5.5.4).
    let body = r#"<xsl:template name="xsl:initial-template"><out>
          <xsl:analyze-string select="'ab'" regex="(a)">
            <xsl:matching-substring><xsl:for-each-group select="1 to 3" group-starting-with=".[regex-group(1) = 'a']"><g n="{regex-group(1)}"/></xsl:for-each-group></xsl:matching-substring>
          </xsl:analyze-string></out></xsl:template>"#;
    assert_eq!(
        run(body, "").replace(['\n', ' '], ""),
        r#"<out><gn="a"/></out>"#
    );
}

#[test]
fn element_available_uses_the_default_namespace_in_scope() {
    let body = r#"<xsl:template name="xsl:initial-template">
          <xsl:variable name="n" select="'value-of'"/>
          <variable xmlns="http://www.w3.org/1999/XSL/Transform" name="v" select="element-available($n), element-available('value-of'), element-available('nope')"/>
          <out>{$v} {element-available($n)} {element-available('value-of')}</out></xsl:template>"#;
    assert_eq!(run(body, ""), "<out>true true false false false</out>");
}

#[test]
fn a_bad_source_document_href_is_a_document_error() {
    let body = r#"<xsl:template name="xsl:initial-template"><xsl:variable name="h" select="'%gg'"/>
          <xsl:source-document href="{$h}"><out/></xsl:source-document></xsl:template>"#;
    assert_eq!(error(body, ""), "FODC0005");
}

#[test]
fn aliased_attributes_of_one_name_are_an_error() {
    let body = r#"<xsl:namespace-alias stylesheet-prefix="a" result-prefix="b" xmlns:a="urn:a" xmlns:b="urn:b"/>
        <xsl:template name="xsl:initial-template"><e a:x="1" b:x="2" xmlns:a="urn:a" xmlns:b="urn:b"/></xsl:template>"#;
    assert_eq!(error(body, ""), "XTSE0813");
}

#[test]
fn copies_keep_the_base_uri_of_the_original() {
    // xsl:copy, xsl:copy-of, the built-in copy rules and fn:snapshot
    // (section 11.9.1): not the base URI of the instruction.
    let body = r#"
        <xsl:mode name="s" on-no-match="shallow-copy"/>
        <xsl:mode name="d" on-no-match="deep-copy"/>
        <xsl:template match="/">
          <xsl:variable name="b" select="a/b"/>
          <xsl:variable name="copies" as="item()*">
            <xsl:copy select="$b"><z/></xsl:copy>
            <xsl:copy-of select="$b"/>
            <xsl:apply-templates select="$b" mode="s"/>
            <xsl:apply-templates select="$b" mode="d"/>
            <xsl:sequence select="snapshot($b)"/>
            <xsl:copy select="/"><z/></xsl:copy>
            <xsl:copy-of select="/"/>
          </xsl:variable>
          <out here="{base-uri($b)}" made="{base-uri(parse-xml('&lt;e/&gt;')/e)}">
            <xsl:for-each select="$copies"><c u="{base-uri(.)}" child="{base-uri(*[1])}"/></xsl:for-each>
          </out>
        </xsl:template>"#;
    let out = run(
        body,
        r#"<a xml:base="http://example.com/x/"><b><i/></b></a>"#,
    );
    assert!(
        out.starts_with(r#"<out here="http://example.com/x/" made="file:///s/main.xsl">"#),
        "{out}"
    );
    assert_eq!(
        out.matches(r#"<c u="http://example.com/x/" child="http://example.com/x/"/>"#)
            .count(),
        5,
        "{out}"
    );
    // A document without a base URI of its own gives its copies none to
    // keep: they have the instruction's, as before.
    assert_eq!(
        out.matches(r#"<c u="file:///s/main.xsl" child=""#).count(),
        2,
        "{out}"
    );
    // An element given its own xml:base resolves it against the base
    // URI of the instruction.
    let body = r#"
        <xsl:template match="/">
          <xsl:variable name="c" as="element()">
            <xsl:copy select="a/b"><xsl:attribute name="xml:base">sub/</xsl:attribute></xsl:copy>
          </xsl:variable>
          <out u="{base-uri($c)}"/>
        </xsl:template>"#;
    assert_eq!(
        run(body, r#"<a xml:base="http://example.com/x/"><b/></a>"#),
        r#"<out u="file:///s/sub/"/>"#
    );
}

#[test]
fn a_copy_of_a_text_node_is_a_new_node() {
    // xsl:copy and the built-in copy rules make a node, also from a text
    // node: not the original, and without its parent.
    let body = r#"
        <xsl:mode name="s" on-no-match="shallow-copy"/>
        <xsl:mode name="d" on-no-match="deep-copy"/>
        <xsl:template match="/">
          <xsl:variable name="t" select="a/text()"/>
          <xsl:variable name="copies" as="node()*">
            <xsl:copy select="$t"/>
            <xsl:apply-templates select="$t" mode="s"/>
            <xsl:apply-templates select="$t" mode="d"/>
            <xsl:apply-templates select="a/@k" mode="s"/>
          </xsl:variable>
          <out same="{$copies ! (. is $t)}" parents="{count($copies/..)}" text="{$copies}"/>
        </xsl:template>"#;
    assert_eq!(
        run(body, r#"<a k="v">x</a>"#),
        // Adjacent text nodes are merged in an attribute value template.
        r#"<out same="false false false false" parents="0" text="xxx v"/>"#
    );
}

#[test]
fn a_result_document_has_its_uri_as_base_uri() {
    let body = r#"
        <xsl:template name="xsl:initial-template">
          <one/>
          <xsl:result-document href="sub/two.xml"><two><l xml:base="in/three.xml"/></two></xsl:result-document>
        </xsl:template>"#;
    let text = format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let base = |v: &Sequence, path: &[usize]| {
        let Some(Item::Node(n)) = v.iter().next() else {
            panic!("not a node");
        };
        let mut n = n.clone();
        for i in path {
            let child = n.children().nth(*i).unwrap();
            n = child;
        }
        n.tree().base_uri(n.key()).map(|b| b.to_string())
    };
    let options = TransformOptions {
        base_output_uri: Some("file:///out/main.xml".into()),
        ..TransformOptions::default()
    };
    let result = transform(&s, options).unwrap();
    assert_eq!(
        base(&result.principal, &[]).as_deref(),
        Some("file:///out/main.xml")
    );
    let two = &result.result_documents[0].value;
    assert_eq!(base(two, &[]).as_deref(), Some("file:///out/sub/two.xml"));
    assert_eq!(base(two, &[0]).as_deref(), Some("file:///out/sub/two.xml"));
    assert_eq!(
        base(two, &[0, 0]).as_deref(),
        Some("file:///out/sub/in/three.xml")
    );
    // Without a base output URI the principal result has none, and a
    // secondary one has its `href` as written.
    let result = transform(&s, TransformOptions::default()).unwrap();
    assert_eq!(base(&result.principal, &[]), None);
    assert_eq!(
        base(&result.result_documents[0].value, &[]).as_deref(),
        Some("sub/two.xml")
    );
}

#[test]
fn an_untyped_value_compared_with_a_qname_uses_the_namespaces_of_its_expression() {
    // The same comparison under the namespaces of each element it is
    // written on (XPath 3.1, section 3.7.2: the untyped operand is cast to
    // the type of the other, here with the expression's namespaces).
    let body = r#"
        <xsl:param name="u" select="xs:untypedAtomic('my:n')" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>
        <xsl:param name="plain" select="xs:untypedAtomic('n')" xmlns:xs="http://www.w3.org/2001/XMLSchema"/>
        <xsl:param name="q" select="QName('urn:two', 'n')"/>
        <xsl:template name="xsl:initial-template" xmlns:err="http://www.w3.org/2005/xqt-errors">
            <xsl:value-of select="$u = $q" xmlns:my="urn:one"/>
            <xsl:value-of select="'', $u = $q" xmlns:my="urn:two"/>
            <xsl:if test="$u = $q" xmlns:my="urn:two"> if</xsl:if>
            <xsl:if test="$u = $q" xmlns:my="urn:one"> not</xsl:if>
            <xsl:for-each select="1 to 3" xmlns:my="urn:two">
                <xsl:text expand-text="yes" xmlns:my="urn:one"> {$u != $q}</xsl:text>
            </xsl:for-each>
            <xsl:value-of select="'', $plain = $q, $plain = QName('', 'n')" xpath-default-namespace="urn:two"/>
            <xsl:text> </xsl:text>
            <xsl:value-of select="$u = $q" xmlns:my="urn:two" version="1.0"/>
            <xsl:try>
                <xsl:value-of select="$u = $q"/>
                <xsl:catch errors="*" select="'', local-name-from-QName($err:code)"/>
            </xsl:try>
        </xsl:template>
    "#;
    assert_eq!(
        run(body, ""),
        "false true if true true true true false true FONS0004"
    );
}

#[test]
fn number_keeps_the_digits_of_large_integers_and_decimals() {
    // As a double, 1234567890 cubed plus 1 would lose its last digits.
    let body = r#"<xsl:template name="xsl:initial-template" xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xsl:variable name="huge" select="1234567890 * 1234567890 * 1234567890"/>
        <xsl:number value="$huge + 1, $huge + 2.5, 2.5, xs:double('3.5'), '7'" format="1"/>
    </xsl:template>"#;
    assert_eq!(
        run(body, ""),
        "1881676371789154860897069001.1881676371789154860897069003.3.4.7"
    );
    let negative = |v: &str| {
        error(
            &format!(
                r#"<xsl:template name="xsl:initial-template"><xsl:number value="{v}"/></xsl:template>"#
            ),
            "",
        )
    };
    assert_eq!(negative("-1"), "XTDE0980");
    assert_eq!(negative("-1.5"), "XTDE0980");
    assert_eq!(negative("-1e0"), "XTDE0980");
}

#[test]
fn an_accumulator_rule_that_needs_its_own_value_is_an_error() {
    // The rule never fires here and the accumulator is never asked for:
    // the cycle is in the rule as it is written (section 18.2.1).
    let with_rule = |rule: &str| {
        format!(
            r#"<xsl:accumulator name="a" initial-value="0">{rule}</xsl:accumulator>
               <xsl:template name="xsl:initial-template"><out/></xsl:template>"#
        )
    };
    for rule in [
        r#"<xsl:accumulator-rule match="x" select="$value + accumulator-before('a')"/>"#,
        r#"<xsl:accumulator-rule match="x" select="1, -accumulator-after('a')"/>"#,
        r#"<xsl:accumulator-rule match="x" phase="end" select="accumulator-after('a') * 2"/>"#,
    ] {
        assert_eq!(error(&with_rule(rule), ""), "XTDE3400", "{rule}");
    }
    // No cycle, or none that is certain: the value before the node in a
    // rule of the end phase, another node's value, a call that may not
    // run, and another accumulator's value.
    for rule in [
        r#"<xsl:accumulator-rule match="x" phase="end" select="$value + accumulator-before('a')"/>"#,
        r#"<xsl:accumulator-rule match="x" select="$value + ../accumulator-before('a')"/>"#,
        r#"<xsl:accumulator-rule match="x" select="if (@stop) then accumulator-before('a') else 1"/>"#,
        r#"<xsl:accumulator-rule match="x" select="$value + accumulator-before('b')"/>"#,
    ] {
        assert_eq!(run(&with_rule(rule), ""), "<out/>", "{rule}");
    }
}

#[test]
fn a_result_document_written_to_a_document_read_is_an_error() {
    let documents = || {
        Documents(HashMap::from([
            ("file:///s/a.xml", "<a/>"),
            ("file:///s/t.txt", "t"),
        ]))
    };
    let with = |content: &str, base_output: Option<&str>| {
        let options = TransformOptions {
            documents: Some(std::sync::Arc::new(documents())),
            base_output_uri: base_output.map(str::to_owned),
            ..TransformOptions::default()
        };
        run_with(
            &format!(
                r#"<xsl:template name="xsl:initial-template"><out>{content}</out></xsl:template>"#
            ),
            "",
            options,
        )
    };
    // The same absolute URI read and written (section 25.1).
    let read_and_written = r#"<xsl:variable name="d" select="doc('a.xml')"/>
        <xsl:result-document href="{document-uri($d)}"><b/></xsl:result-document>"#;
    assert_eq!(with(read_and_written, None), Err("XTDE1500".into()));
    // Whichever comes first, and for text too.
    assert_eq!(
        with(
            r#"<xsl:result-document href="a.xml"><b/></xsl:result-document><xsl:copy-of select="doc('a.xml')"/>"#,
            Some("file:///s/out.xml")
        ),
        Err("XTDE1500".into())
    );
    assert_eq!(
        with(
            r#"<xsl:result-document href="t.txt"><b/></xsl:result-document><xsl:value-of select="unparsed-text('t.txt')"/>"#,
            Some("file:///s/out.xml")
        ),
        Err("XTDE1500".into())
    );
    // Another URI, and a document that could not be read, are fine.
    assert_eq!(
        with(
            r#"<xsl:copy-of select="doc('a.xml')"/><xsl:result-document href="b.xml"><b/></xsl:result-document><xsl:value-of select="doc-available('c.xml')"/><xsl:result-document href="c.xml"><c/></xsl:result-document>"#,
            Some("file:///s/out.xml")
        ),
        Ok("<out><a/>false</out>".into())
    );
}

#[test]
fn a_template_with_a_declared_type_may_write_result_documents() {
    // The result documents written in the body are not part of the
    // template's result, which alone has to match `as`.
    let r = result(
        r#"
        <xsl:template name="xsl:initial-template" as="element(a)">
          <xsl:result-document href="one.xml"><one/></xsl:result-document>
          <xsl:call-template name="inner"/>
        </xsl:template>
        <xsl:template name="inner" as="element()+">
          <a><xsl:result-document href="two.xml"><two/></xsl:result-document>892</a>
        </xsl:template>
    "#,
    );
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    assert_eq!(
        urdr_xml_serialize::serialize(&r.principal, &params).unwrap(),
        "<a>892</a>"
    );
    let mut written: Vec<&str> = r.result_documents.iter().map(|d| d.href.as_str()).collect();
    written.sort_unstable();
    assert_eq!(written, ["one.xml", "two.xml"]);
    // The type is still checked, on what is left.
    let wrong = r#"<xsl:template name="xsl:initial-template" as="element(b)">
          <xsl:result-document href="one.xml"><one/></xsl:result-document><a/>
        </xsl:template>"#;
    assert_eq!(error(wrong, ""), "XTTE0505");
    let none = r#"<xsl:template name="xsl:initial-template" as="element(a)">
          <xsl:result-document href="one.xml"><one/></xsl:result-document>
        </xsl:template>"#;
    assert_eq!(error(none, ""), "XTTE0505");
}

/// XQuery library modules by their namespace, for `fn:load-xquery-module`.
#[derive(Debug)]
struct QueryModules(Vec<(&'static str, &'static str)>);

impl urdr_xq_exec::ModuleSource for QueryModules {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.0
            .iter()
            .filter(|(ns, _)| *ns == namespace)
            .map(|(_, text)| (*text).to_owned())
            .collect()
    }
}

fn query_modules() -> std::sync::Arc<dyn urdr_xq_exec::ModuleSource> {
    std::sync::Arc::new(QueryModules(vec![(
        "urn:m",
        "module namespace m = 'urn:m';
         declare variable $m:v := 'v';
         declare function m:twice($n as xs:integer) as xs:integer { 2 * $n };",
    )]))
}

#[test]
fn a_stylesheet_loads_the_query_modules_its_host_offers() {
    let body = r#"<xsl:template name="xsl:initial-template">
          <xsl:variable name="m" select="load-xquery-module('urn:m')"/>
          <out>{$m?functions(QName('urn:m', 'twice'))?1(21)} {$m?variables(QName('urn:m', 'v'))}</out>
        </xsl:template>"#;
    let options = TransformOptions {
        modules: Some(query_modules()),
        ..TransformOptions::default()
    };
    assert_eq!(run_with(body, "", options).unwrap(), "<out>42 v</out>");
    // For a host that offers no modules the function is switched off.
    assert_eq!(error(body, ""), "FOQM0006");
}

/// The secondary results as `href content`, sorted.
fn written(r: &urdr_xslt::TransformResult) -> Vec<String> {
    let mut all: Vec<String> = r
        .result_documents
        .iter()
        .map(|d| format!("{} {}", d.href, serialized(&d.value, &d.output)))
        .collect();
    all.sort_unstable();
    all
}

#[test]
fn a_result_document_finished_before_a_caught_error_stays() {
    // Decision `result-documents-in-try`. The first two documents of the
    // loop are finished, one of them with a document nested in it, when
    // the third fails: they stay, the third is not written, and the
    // `xsl:catch` sees the error where it was raised.
    let r = result(
        r#"<xsl:output omit-xml-declaration="yes"/>
<xsl:template name="xsl:initial-template" xmlns:err="http://www.w3.org/2005/xqt-errors" exclude-result-prefixes="err">
<out>
<xsl:try>
<xsl:for-each select="1 to 3">
<xsl:result-document href="d{.}.xml">
<d n="{.}"><xsl:if test=". eq 2"><xsl:result-document href="in.xml"><in/></xsl:result-document></xsl:if>
<xsl:if test=". eq 3"><xsl:value-of select="1 div 0"/></xsl:if></d>
</xsl:result-document>
</xsl:for-each>
<xsl:catch><caught code="{local-name-from-QName($err:code)}" line="{$err:line-number}"/></xsl:catch>
</xsl:try>
<xsl:result-document href="after.xml"><after/></xsl:result-document>
</out>
</xsl:template>"#,
    );
    assert_eq!(
        serialized(&r.principal, &r.output),
        r#"<out><caught code="FOAR0001" line="8"/></out>"#
    );
    assert_eq!(
        written(&r),
        [
            "after.xml <after/>",
            r#"d1.xml <d n="1"/>"#,
            r#"d2.xml <d n="2"/>"#,
            "in.xml <in/>"
        ]
    );
}

#[test]
fn a_result_document_with_a_taken_uri_fails_where_it_stands() {
    // In a stylesheet with `xsl:try` the second result document of a URI
    // is refused at its instruction, so an `xsl:catch` sees `XTDE1490`
    // with the line of that instruction. The first one stays.
    let r = result(
        r#"<xsl:output omit-xml-declaration="yes"/>
<xsl:template name="xsl:initial-template" xmlns:err="http://www.w3.org/2005/xqt-errors" exclude-result-prefixes="err">
<xsl:try>
<xsl:for-each select="1 to 2">
<xsl:result-document href="same.xml"><d n="{.}"/></xsl:result-document>
</xsl:for-each>
<xsl:catch errors="err:XTDE1490"><caught line="{$err:line-number}"/></xsl:catch>
</xsl:try>
</xsl:template>"#,
    );
    assert_eq!(serialized(&r.principal, &r.output), r#"<caught line="5"/>"#);
    assert_eq!(written(&r), [r#"same.xml <d n="1"/>"#]);
    // The URI of a finished document stays taken after the error: the
    // `xsl:catch` cannot write it again.
    let again = r#"<xsl:template name="xsl:initial-template">
          <xsl:try>
            <xsl:result-document href="a.xml"><a/></xsl:result-document>
            <xsl:sequence select="error()"/>
            <xsl:catch><xsl:result-document href="a.xml"><b/></xsl:result-document></xsl:catch>
          </xsl:try>
        </xsl:template>"#;
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0" expand-text="yes">{again}</xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
    let e = transform(&s, TransformOptions::default()).unwrap_err();
    assert_eq!(e.code(), "XTDE1490");
    // The URI of the document that was being written when the error came
    // is free: that document was never finished.
    let r = result(
        r#"<xsl:output omit-xml-declaration="yes"/>
        <xsl:template name="xsl:initial-template">
          <xsl:try>
            <xsl:result-document href="a.xml"><a><xsl:sequence select="error()"/></a></xsl:result-document>
            <xsl:catch><xsl:result-document href="a.xml"><b/></xsl:result-document></xsl:catch>
          </xsl:try>
        </xsl:template>"#,
    );
    assert_eq!(written(&r), ["a.xml <b/>"]);
}

#[test]
fn result_documents_beside_an_xsl_try_are_written_once() {
    // Without an error a stylesheet with `xsl:try` writes what it wrote
    // before, each document once and in the order of the instructions.
    let r = result(
        r#"<xsl:output omit-xml-declaration="yes"/>
        <xsl:template name="xsl:initial-template">
          <main/>
          <xsl:try>
            <xsl:result-document href="a.xml"><a><xsl:result-document href="b.xml"><b/></xsl:result-document></a></xsl:result-document>
            <xsl:catch/>
          </xsl:try>
          <xsl:result-document href="c.xml"><c/></xsl:result-document>
        </xsl:template>"#,
    );
    assert_eq!(serialized(&r.principal, &r.output), "<main/>");
    let hrefs: Vec<&str> = r.result_documents.iter().map(|d| d.href.as_str()).collect();
    assert_eq!(hrefs, ["a.xml", "b.xml", "c.xml"]);
    assert_eq!(written(&r), ["a.xml <a/>", "b.xml <b/>", "c.xml <c/>"]);
    // The principal result written by an `xsl:result-document`, with a
    // base output URI and without one.
    let body = r#"<xsl:output omit-xml-declaration="yes"/>
        <xsl:template name="xsl:initial-template">
          <xsl:result-document><r>
            <xsl:try>
              <xsl:result-document href="one.xml"><one/></xsl:result-document>
              <xsl:sequence select="error()"/>
              <xsl:catch><c/></xsl:catch>
            </xsl:try>
          </r></xsl:result-document>
        </xsl:template>"#;
    for base in [None, Some("file:///out/main.xml")] {
        let text = format!(
            r#"<xsl:stylesheet {XSL} version="3.0" expand-text="yes">{body}</xsl:stylesheet>"#
        );
        let s =
            read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
        let options = TransformOptions {
            base_output_uri: base.map(str::to_owned),
            ..TransformOptions::default()
        };
        let r = transform(&s, options).unwrap();
        assert_eq!(serialized(&r.principal, &r.output), "<r><c/></r>");
        assert_eq!(written(&r), ["one.xml <one/>"]);
    }
    // Two documents with one URI outside any `xsl:try` are still an
    // error of the transformation.
    let twice = r#"<xsl:template name="xsl:initial-template">
          <xsl:try><a/><xsl:catch/></xsl:try>
          <xsl:result-document href="a"/><xsl:result-document href="a"/>
        </xsl:template>"#;
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0" expand-text="yes">{twice}</xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
    let e = transform(&s, TransformOptions::default()).unwrap_err();
    assert_eq!(e.code(), "XTDE1490");
}

#[test]
fn copies_are_new_nodes_where_a_template_result_is_kept() {
    // `xsl:copy-of` and `xsl:copy` make new nodes (sections 11.9.1 and
    // 11.9.2). In final output state the result tree copies what a
    // template delivers, so the instruction may hand over the node
    // itself; a template called for the value of a variable or function
    // with `as` has no tree around its result, and must not.
    const KEPT: &str = r#"<r parent="{exists($v/..)}" same="{some $n in $v satisfies $n is (a/b, a/b/text())[1]}"/>"#;
    const RULES: &str = r#"
        <xsl:template match="b"><xsl:copy-of select="."/></xsl:template>
        <xsl:template match="text()"><xsl:copy/></xsl:template>
        <xsl:template name="named"><xsl:copy-of select="a/b"/></xsl:template>"#;
    for value in [
        r#"<xsl:variable name="v" as="node()*"><xsl:apply-templates select="a/b"/></xsl:variable>"#,
        r#"<xsl:variable name="v" as="node()*"><xsl:apply-templates select="a/b/text()"/></xsl:variable>"#,
        r#"<xsl:variable name="v" as="node()*"><xsl:call-template name="named"/></xsl:variable>"#,
        r#"<xsl:variable name="v" select="f:applied(a/b)"/>"#,
    ] {
        let body = format!(
            r#"<xsl:function name="f:applied" as="node()*" xmlns:f="urn:f">
                 <xsl:param name="nodes"/><xsl:apply-templates select="$nodes"/>
               </xsl:function>
               <xsl:template match="/" xmlns:f="urn:f" exclude-result-prefixes="f">{value}{KEPT}</xsl:template>{RULES}"#
        );
        assert_eq!(
            run(&body, "<a><b>t</b><b>u</b></a>"),
            r#"<r parent="false" same="false"/>"#,
            "{value}"
        );
    }
    // In a tree the copies are as before, and `xsl:sequence` still
    // gives the nodes themselves.
    assert_eq!(
        run(
            r#"<xsl:template match="/"><o><xsl:apply-templates select="a/b"/></o>
                 <xsl:variable name="v" as="node()*"><xsl:sequence select="a/b"/></xsl:variable>
                 <same>{$v[1] is a/b[1]}</same></xsl:template>
               <xsl:template match="b"><xsl:copy-of select="."/></xsl:template>"#,
            "<a><b>t</b><b>u</b></a>"
        ),
        "<o><b>t</b><b>u</b></o><same>true</same>"
    );
}

/// The nodes of the principal result of `body` run on `<a><b>t</b></a>`:
/// for each, its string value and whether it is a node of the source.
fn delivered(body: &str, raw: bool) -> Vec<(String, bool)> {
    let text = format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
    let s = read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
    let source = parse_source(
        b"<a><b>t</b></a>",
        ParseOptions::default(),
        &SpaceRules::of(&s),
    )
    .unwrap()
    .root_handle();
    let options = TransformOptions {
        context_item: Some(Item::Node(source.clone())),
        raw,
        ..TransformOptions::default()
    };
    transform(&s, options)
        .unwrap()
        .principal
        .iter()
        .map(|i| match i {
            Item::Node(n) => (
                n.string_value(),
                n.parent().is_some() || n.tree().tree_id() == source.tree().tree_id(),
            ),
            other => panic!("not a node: {other:?}"),
        })
        .collect()
}

#[test]
fn a_raw_result_holds_copies_where_the_stylesheet_copies() {
    // No result tree copies the nodes of a raw result, so the copying
    // instructions and the built-in rules that copy do it themselves.
    let copy = [("t".to_owned(), false)];
    for body in [
        r#"<xsl:template match="/"><xsl:copy-of select="a/b"/></xsl:template>"#,
        r#"<xsl:template match="/"><xsl:apply-templates select="a/b"/></xsl:template>
           <xsl:template match="b"><xsl:copy-of select="."/></xsl:template>"#,
        r#"<xsl:mode on-no-match="deep-copy"/>
           <xsl:template match="/"><xsl:apply-templates select="a/b"/></xsl:template>"#,
        r#"<xsl:mode on-no-match="shallow-copy"/>
           <xsl:template match="/"><xsl:apply-templates select="a/b/text()"/></xsl:template>"#,
        r#"<xsl:template match="/"><xsl:apply-templates select="a/b/text()"/></xsl:template>
           <xsl:template match="text()"><xsl:copy/></xsl:template>"#,
    ] {
        assert_eq!(delivered(body, true), copy, "{body}");
        // An output definition that builds no tree gives a raw result too.
        let unbuilt = format!(r#"<xsl:output build-tree="no"/>{body}"#);
        assert_eq!(delivered(&unbuilt, false), copy, "{body}");
    }
    // `xsl:sequence` delivers the node it selects.
    assert_eq!(
        delivered(
            r#"<xsl:template match="/"><xsl:sequence select="a/b"/></xsl:template>"#,
            true
        ),
        [("t".to_owned(), true)]
    );
}

/// The literal addresses of `document()`, alone or against the module
/// itself, are `fn:doc` calls with a literal in the plan, so a host can
/// read them before the run (decision `late-reads`).
#[test]
fn literal_document_addresses_are_resolved_when_compiling() {
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
          <xsl:template match="/">
            <xsl:sequence select="document('../i18n.xml', document('')), document('a b.xml'),
              document(string(.))"/>
          </xsl:template>
        </xsl:stylesheet>"#
    );
    let s = read_stylesheet(
        text.as_bytes(),
        "urdr:/db/xsl/common/f.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let prepared = urdr_xslt::prepare(&s, None).unwrap();
    let literal = |op: &urdr_xq_plan::Op| match &op.kind {
        urdr_xq_plan::OpKind::Literal(v) => v.as_str().map(str::to_owned),
        _ => None,
    };
    let mut named: Vec<Option<String>> = urdr_xq_plan::document_calls(&prepared.plan)
        .into_iter()
        .filter(|c| c.function == "doc")
        .map(|c| c.uri.and_then(literal))
        .collect();
    named.sort();
    named.dedup();
    // The computed one stays a computed call, which the host reads when
    // the run asks for it.
    assert_eq!(
        named,
        [
            None,
            Some("urdr:/db/xsl/common/a%20b.xml".to_owned()),
            Some("urdr:/db/xsl/i18n.xml".to_owned()),
        ]
    );
}

/// Gives one document for every URI, has it at hand once it has given
/// it, and counts how often it was asked each way.
#[derive(Debug)]
struct AtHand {
    doc: urdr_xdm::SentNode,
    read: std::sync::atomic::AtomicBool,
    asked: std::sync::atomic::AtomicUsize,
    found: std::sync::atomic::AtomicUsize,
}

impl urdr_xq_exec::AvailableDocuments for AtHand {
    fn doc(&self, _: &str) -> Result<urdr_xdm::NodeHandle, urdr_xq_exec::DynamicError> {
        use std::sync::atomic::Ordering::SeqCst;
        let calls = self.asked.fetch_add(1, SeqCst) + 1;
        let node = self.doc.to_local();
        self.read.store(true, SeqCst);
        // The first calls stay a moment until a turn of another thread
        // has found the document at hand: a helper that was just started
        // may not be given a core at once where all of them are busy, as
        // on Windows when the other tests run.
        if calls <= 64 {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(5);
            while self.found.load(SeqCst) == 0 && std::time::Instant::now() < until {
                std::thread::yield_now();
            }
        }
        Ok(node)
    }
    fn doc_at_hand(&self, _: &str) -> Option<urdr_xdm::NodeHandle> {
        use std::sync::atomic::Ordering::SeqCst;
        if !self.read.load(SeqCst) {
            return None;
        }
        self.found.fetch_add(1, SeqCst);
        Some(self.doc.to_local())
    }
    fn collection(
        &self,
        _: Option<&str>,
    ) -> Result<Vec<urdr_xdm::NodeHandle>, urdr_xq_exec::DynamicError> {
        Ok(Vec::new())
    }
    fn uri_collection(&self, _: Option<&str>) -> Result<Vec<String>, urdr_xq_exec::DynamicError> {
        Ok(Vec::new())
    }
}

#[test]
fn a_document_at_hand_is_given_through_the_stylesheets_own_document_sets() {
    // The processor puts its own document sets around the host's: one
    // that notes what was read (a stylesheet with `xsl:result-document`),
    // one that strips type annotations, one that builds each document
    // again with the whitespace rules. A turn of a divided loop is given
    // a document through each of them without waiting for its turn, once
    // the set has made or noted it (`AvailableDocuments::doc_at_hand`),
    // and the result is what one thread gives.
    //
    // Three hundred turns, each long enough to be divided, each asking
    // for the document twice at an address it computes.
    const TURNS: &str = r#"<xsl:template name="xsl:initial-template"><out>
          <xsl:for-each select="1 to 300">
            <xsl:variable name="d" select="doc(concat('file:///s/d', substring('x', 2 + . mod 1), '.xml'))"/>
            <t n="{. * number($d/d/v)}" texts="{count($d/d/text())}"
               same="{$d is doc(concat('file:///s/d', substring('x', 2 + . mod 1), '.xml'))}"
               work="{sum(for $i in 1 to 300 return ($i * .) mod 7)}"/>
          </xsl:for-each>
        </out></xsl:template>"#;
    let run = |attributes: &str, more: &str, rebuild: bool, cores: usize| {
        let text = format!(
            r#"<xsl:stylesheet {XSL} version="3.0" {attributes}>{more}{TURNS}</xsl:stylesheet>"#
        );
        let s = read_stylesheet(
            text.as_bytes(),
            "file:///s/main.xsl",
            &CompileOptions::default(),
        )
        .unwrap();
        let doc = urdr_xml_parse::parse_tree(b"<d> <v>7</v> </d>", ParseOptions::default())
            .unwrap()
            .root_handle();
        let host = std::sync::Arc::new(AtHand {
            doc: doc.to_sent(),
            read: false.into(),
            asked: 0.into(),
            found: 0.into(),
        });
        let mut options = TransformOptions {
            documents: Some(std::sync::Arc::clone(&host)
                as std::sync::Arc<dyn urdr_xq_exec::AvailableDocuments>),
            cores: std::num::NonZeroUsize::new(cores),
            ..TransformOptions::default()
        };
        if rebuild {
            urdr_xslt::rebuild_documents(&s, &mut options);
        }
        let result = transform(&s, options).unwrap().principal;
        let params = urdr_xml_serialize::Params {
            omit_xml_declaration: true,
            ..urdr_xml_serialize::Params::default()
        };
        let asked = host.asked.load(std::sync::atomic::Ordering::SeqCst);
        let found = host.found.load(std::sync::atomic::Ordering::SeqCst);
        (
            urdr_xml_serialize::serialize(&result, &params).unwrap(),
            asked,
            found,
        )
    };
    let noting = r#"<xsl:template name="never"><xsl:result-document href="other.xml"><x/></xsl:result-document></xsl:template>"#;
    let stripping = r#"<xsl:strip-space elements="*"/>"#;
    for (what, attributes, more, rebuild, texts) in [
        ("as the host gives them", "", "", false, 2),
        ("noted", "", noting, false, 2),
        ("untyped", r#"input-type-annotations="strip""#, "", false, 2),
        ("built again", "", stripping, true, 0),
        (
            "all three",
            r#"input-type-annotations="strip""#,
            &format!("{noting}{stripping}"),
            true,
            0,
        ),
    ] {
        let (one, asked, found) = run(attributes, more, rebuild, 1);
        assert_eq!(one.matches("<t ").count(), 300, "{what}");
        assert!(
            one.contains(&format!(r#"<t n="2100" texts="{texts}" same="true""#)),
            "{what}: {one}"
        );
        // One thread asks the plain way every time.
        assert_eq!((asked, found), (600, 0), "{what}");
        for cores in [2, 4] {
            let (several, asked, found) = run(attributes, more, rebuild, cores);
            assert_eq!(several, one, "{what}, {cores} threads");
            assert!(
                found > 0 && asked < 600,
                "{what}, {cores} threads: no turn was given the document at hand \
                 ({asked} asked, {found} found)"
            );
        }
    }
}

#[test]
fn greek_letters_count_the_final_sigma_unless_the_language_is_greek() {
    // Decision `greek-numbering-final-sigma`: `format="α"` runs through
    // the 25 code points from α to ω, the final sigma among them, as the
    // other processors number; with a Greek `lang` it is the alphabet of
    // 24 letters. Upper case has no final sigma either way.
    let number = |attributes: &str| {
        run(
            &format!(
                r#"<xsl:template match="/"><out><xsl:number value="17, 18, 19, 25, 26" {attributes}/></out></xsl:template>"#
            ),
            "<a/>",
        )
    };
    assert_eq!(number(r#"format="α""#), "<out>ρ.ς.σ.ω.αα</out>");
    assert_eq!(number(r#"format="α" lang="en""#), "<out>ρ.ς.σ.ω.αα</out>");
    assert_eq!(number(r#"format="α" lang="el""#), "<out>ρ.σ.τ.αα.αβ</out>");
    assert_eq!(
        number(r#"format="α" lang="el-GR""#),
        "<out>ρ.σ.τ.αα.αβ</out>"
    );
    assert_eq!(number(r#"format="Α""#), "<out>Ρ.Σ.Τ.ΑΑ.ΑΒ</out>");
    assert_eq!(
        run(
            r#"<xsl:template match="/"><out>{format-integer(18, 'α')} {format-integer(18, 'α', 'el')} {format-integer(0, 'α')}</out></xsl:template>"#,
            "<a/>",
        ),
        "<out>ς σ 0</out>"
    );
}

#[test]
fn try_without_rollback_cannot_take_back_what_it_wrote() {
    // Decision `try-without-rollback`: with `rollback-output="no"`, in
    // final output state, what an instruction of the `xsl:try` delivers
    // is written when the instruction ends. An error after that, which
    // an `xsl:catch` of this `xsl:try` would catch, is `XTDE3530`.
    let one = |content: &str| {
        let fails = r#"<xsl:try rollback-output="no"><a/><xsl:sequence select="1 div 0"/><xsl:catch>caught {local-name-from-QName($err:code)}</xsl:catch></xsl:try>"#;
        run(
            &format!(
                r#"<xsl:function name="f:fn" xmlns:f="urn:f" xmlns:err="http://www.w3.org/2005/xqt-errors">{fails}</xsl:function>
                   <xsl:template name="t" xmlns:err="http://www.w3.org/2005/xqt-errors">{fails}</xsl:template>
                   <xsl:template match="/" xmlns:err="http://www.w3.org/2005/xqt-errors" xmlns:f="urn:f">
                     <out xsl:exclude-result-prefixes="err f"><xsl:try>{content}<xsl:catch>outer {{local-name-from-QName($err:code)}}</xsl:catch></xsl:try></out>
                   </xsl:template>"#
            ),
            "<a/>",
        )
    };
    let code = "{local-name-from-QName($err:code)}";
    let inner = |attributes: &str, body: &str, catch: &str| {
        format!(
            r#"<xsl:try rollback-output="no" {attributes}>{body}<xsl:catch {catch}>caught {code}</xsl:catch></xsl:try>"#
        )
    };
    let cases = [
        // Nothing written yet: caught as with rollback.
        (
            "nothing written",
            inner("", r#"<xsl:sequence select="1 div 0"/>"#, ""),
            "caught FOAR0001",
        ),
        (
            "instructions that deliver nothing",
            inner(
                "",
                r#"<xsl:if test="false()"><a/></xsl:if><xsl:sequence select="()"/><xsl:sequence select="1 div 0"/>"#,
                "",
            ),
            "caught FOAR0001",
        ),
        (
            "a variable that fails first",
            inner(
                "",
                r#"<xsl:variable name="z" select="1 div 0"/><c>{$z}</c><d/>"#,
                "",
            ),
            "caught FOAR0001",
        ),
        // An error inside the first instruction that delivers anything:
        // the instruction has not ended, so nothing of it is written.
        (
            "inside one instruction",
            inner(
                "",
                r#"<xsl:for-each select="1 to 3"><i>{1 div (2 - .)}</i></xsl:for-each>"#,
                "",
            ),
            "caught FOAR0001",
        ),
        // Written, then an error: it cannot be taken back.
        (
            "after an element",
            inner("", r#"<a/><xsl:sequence select="1 div 0"/>"#, ""),
            "outer XTDE3530",
        ),
        (
            "after an element, the code named",
            inner(
                "",
                r#"<a/><xsl:sequence select="1 div 0"/>"#,
                r#"errors="err:FOAR0001""#,
            ),
            "outer XTDE3530",
        ),
        (
            "a variable that fails after output",
            inner(
                "",
                r#"<xsl:variable name="a" select="1"/><b>{$a}</b><xsl:variable name="z" select="$a div 0"/><c>{$z}</c>"#,
                "",
            ),
            "outer XTDE3530",
        ),
        (
            "a called template is in final output state too",
            r#"<xsl:call-template name="t"/>"#.to_owned(),
            "outer XTDE3530",
        ),
        // An error no clause of this xsl:try names passes as it is.
        (
            "a code the clause does not name",
            inner(
                "",
                r#"<a/><xsl:sequence select="1 div 0"/>"#,
                r#"errors="err:FODC0002""#,
            ),
            "outer FOAR0001",
        ),
        // An xsl:try inside catches its own errors first.
        (
            "an inner xsl:try",
            inner(
                "",
                r#"<a/><xsl:try><b/><xsl:sequence select="1 div 0"/><xsl:catch>inner</xsl:catch></xsl:try>"#,
                "",
            ),
            "<a/>inner",
        ),
        // Temporary output state, the select form and conditional
        // content deliver the result whole, so the error is caught.
        (
            "in a variable",
            format!(
                r#"<xsl:variable name="v">{}</xsl:variable><xsl:copy-of select="$v"/>"#,
                inner("", r#"<a/><xsl:sequence select="1 div 0"/>"#, "")
            ),
            "caught FOAR0001",
        ),
        (
            "in a function",
            r#"<xsl:copy-of select="f:fn()"/>"#.to_owned(),
            "caught FOAR0001",
        ),
        (
            "a template called from a variable",
            r#"<xsl:variable name="v"><xsl:call-template name="t"/></xsl:variable><xsl:copy-of select="$v"/>"#
                .to_owned(),
            "caught FOAR0001",
        ),
        (
            "the select form",
            inner(r#"select="1, 2, 1 div 0""#, "", ""),
            "caught FOAR0001",
        ),
        (
            "with xsl:on-empty",
            inner(
                "",
                r#"<a/><xsl:sequence select="1 div 0"/><xsl:on-empty>none</xsl:on-empty>"#,
                "",
            ),
            "caught FOAR0001",
        ),
        // Without an error everything is delivered in order.
        (
            "no error",
            inner(
                "",
                r#"<xsl:variable name="a" select="1"/><b>{$a}</b><c/>text<xsl:for-each select="1 to 3"><i>{.}</i></xsl:for-each>"#,
                "",
            ),
            "<b>1</b><c/>text<i>1</i><i>2</i><i>3</i>",
        ),
    ];
    for (what, content, expected) in cases {
        assert_eq!(one(&content), format!("<out>{expected}</out>"), "{what}");
    }
    // With rollback, the default, the same error is caught.
    assert_eq!(
        one(
            r#"<xsl:try><a/><xsl:sequence select="1 div 0"/><xsl:catch>caught {local-name-from-QName($err:code)}</xsl:catch></xsl:try>"#
        ),
        "<out>caught FOAR0001</out>"
    );
    // XTDE3530 says which error it could not recover from, and where.
    assert_eq!(
        run(
            r#"<xsl:template match="/" xmlns:err="http://www.w3.org/2005/xqt-errors"><out xsl:exclude-result-prefixes="err"><xsl:try>
<xsl:try rollback-output="no"><a/><xsl:sequence select="1 div 0"/><xsl:catch/></xsl:try>
<xsl:catch errors="err:XTDE3530"><caught line="{$err:line-number}" names="{contains($err:description, 'FOAR0001')}"/></xsl:catch></xsl:try></out></xsl:template>"#,
            "<a/>",
        ),
        r#"<out><caught line="2" names="true"/></out>"#
    );
    // Uncaught, it is the transformation's error.
    assert_eq!(
        error(
            r#"<xsl:template match="/"><out><xsl:try rollback-output="no"><a/><xsl:sequence select="1 div 0"/><xsl:catch/></xsl:try></out></xsl:template>"#,
            "<a/>",
        ),
        "XTDE3530"
    );
}

#[test]
fn exsl_document_writes_a_result_document() {
    // Decision `exsl-document`: EXSLT's `exsl:document` is
    // `xsl:result-document` under its older name. `version` is the
    // version of the output method, and `xsl:fallback` is not run.
    let stylesheet = |version: &str| {
        format!(
            r#"<xsl:stylesheet {XSL} version="{version}" xmlns:exsl="http://exslt.org/common" extension-element-prefixes="exsl">
                 <xsl:template name="xsl:initial-template">
                   <main><xsl:value-of select="element-available('exsl:document')"/></main>
                   <exsl:document href="{{concat('a', '.html')}}" method="html" version="4.01" indent="no" doctype-public="-//W3C//DTD HTML 4.01//EN">
                     <html><body><br/></body></html>
                     <xsl:fallback><xsl:message terminate="yes">no exsl:document</xsl:message></xsl:fallback>
                   </exsl:document>
                   <exsl:document href="b.txt" method="text" xsl:use-when="true()">two</exsl:document>
                   <exsl:document href="c.txt" method="text" xsl:use-when="false()">three</exsl:document>
                 </xsl:template>
               </xsl:stylesheet>"#
        )
    };
    for version in ["1.0", "3.0"] {
        let s = read_stylesheet(
            stylesheet(version).as_bytes(),
            "file:///s/main.xsl",
            &CompileOptions::default(),
        )
        .unwrap();
        let options = TransformOptions {
            entry: Some(Entry::Template((
                "http://www.w3.org/1999/XSL/Transform".to_owned(),
                "initial-template".to_owned(),
            ))),
            ..TransformOptions::default()
        };
        let r = transform(&s, options).unwrap();
        assert!(serialized(&r.principal, &r.output).contains("<main>true</main>"));
        assert_eq!(r.result_documents.len(), 2, "version {version}");
        let a = &r.result_documents[0];
        assert_eq!(a.href, "a.html");
        let html = serialized(&a.value, &a.output);
        assert!(
            html.contains("-//W3C//DTD HTML 4.01//EN") && html.contains("<br>"),
            "{html}"
        );
        let b = &r.result_documents[1];
        assert_eq!(
            (b.href.as_str(), serialized(&b.value, &b.output)),
            ("b.txt", "two".to_owned())
        );
    }
    // An attribute xsl:result-document does not have is an error, as on
    // the instruction itself.
    assert_eq!(
        error(
            r#"<xsl:template match="/"><exsl:document xmlns:exsl="http://exslt.org/common" xsl:extension-element-prefixes="exsl" href="a" nope="1"/></xsl:template>"#,
            "<a/>"
        ),
        "XTSE0090"
    );
    // Without the namespace among the extension namespaces it is a
    // literal result element.
    assert_eq!(
        run(
            r#"<xsl:template match="/"><exsl:document xmlns:exsl="http://exslt.org/common" href="a"/></xsl:template>"#,
            "<a/>"
        ),
        r#"<exsl:document xmlns:exsl="http://exslt.org/common" href="a"/>"#
    );
    // The same name in another namespace is unknown and runs its fallback.
    assert_eq!(
        run(
            r#"<xsl:template match="/"><r><e:document xmlns:e="urn:e" xsl:extension-element-prefixes="e" href="a"><xsl:fallback>fell back</xsl:fallback></e:document></r></xsl:template>"#,
            "<a/>"
        ),
        "<r>fell back</r>"
    );
}
