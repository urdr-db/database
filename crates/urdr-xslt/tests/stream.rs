//! The streaming executor (work package X-05): streamed runs give the
//! result of the run on the whole document, and write it while they read.
#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap.

use std::io::{Read, Write};

use urdr_xdm::Item;
use urdr_xml_parse::ParseOptions;
use urdr_xslt::stream::{StreamStats, Streamer};
use urdr_xslt::{
    CompileOptions, SpaceRules, Stylesheet, TransformOptions, parse_source, read_stylesheet,
    transform,
};

const XSL: &str = r#"xmlns:xsl="http://www.w3.org/1999/XSL/Transform""#;

fn compile(body: &str) -> Stylesheet {
    let text =
        format!(r#"<xsl:stylesheet {XSL} version="3.0" expand-text="yes">{body}</xsl:stylesheet>"#);
    read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap()
}

/// The result of the run on the whole document, serialized.
fn whole(s: &Stylesheet, source: &str) -> String {
    let tree = parse_source(
        source.as_bytes(),
        ParseOptions::default(),
        &SpaceRules::of(s),
    )
    .unwrap();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        ..TransformOptions::default()
    };
    let result = transform(s, options).unwrap();
    let params = result.output.unwrap();
    String::from_utf8(urdr_xml_serialize::serialize_to_bytes(&result.principal, &params).unwrap())
        .unwrap()
}

/// The streamed result, or the error code.
fn streamed(s: &Stylesheet, source: &str) -> Result<(String, StreamStats), String> {
    let streamer = Streamer::new(s, None).unwrap().expect("streamable");
    let mut out = Vec::new();
    let stats = streamer
        .run(
            s,
            &mut source.as_bytes(),
            ParseOptions {
                base_uri: Some("file:///in.xml"),
                ..ParseOptions::default()
            },
            &mut out,
            &TransformOptions::default(),
        )
        .map_err(|e| e.code().to_owned())?;
    Ok((String::from_utf8(out).unwrap(), stats))
}

/// Streams `source` through `body` and checks that the result is the one
/// of the run on the whole document.
fn same(body: &str, source: &str) -> (String, StreamStats) {
    let s = compile(body);
    let (out, stats) = streamed(&s, source).unwrap();
    assert_eq!(out, whole(&s, source), "streamed and whole runs differ");
    (out, stats)
}

const FILTER: &str = r#"
  <xsl:output omit-xml-declaration="yes"/>
  <xsl:mode streamable="yes" on-no-match="shallow-skip"/>
  <xsl:template match="/orders"><out><xsl:apply-templates/></out></xsl:template>
  <xsl:template match="order[@region='r3']"><o id="{@id}"><xsl:value-of select="item/price"/></o></xsl:template>
"#;

#[test]
fn filters_with_holes_and_bursts() {
    let source = r#"<orders>
      <order id="1" region="r1"><item><price>1</price></item></order>
      <order id="2" region="r3"><item><price>2</price></item></order>
      <order id="3" region="r3"><item><price>3</price></item></order>
    </orders>"#;
    let (out, stats) = same(FILTER, source);
    assert_eq!(out, r#"<out><o id="2">2</o><o id="3">3</o></out>"#);
    // Only the two matching orders are read whole.
    assert_eq!(stats.bursts, 2);
}

#[test]
fn copies_with_namespaces_comments_and_pis() {
    let body = r#"
      <xsl:output omit-xml-declaration="yes"/>
      <xsl:mode streamable="yes" on-no-match="shallow-copy"/>
      <xsl:template match="*:b"><B><xsl:apply-templates/></B></xsl:template>
    "#;
    let source = r#"<r xmlns="urn:d" xmlns:p="urn:p" p:x="1"><!--c--><?pi data?><a q="&lt;&amp;&quot;">t &amp; u<b>in<p:c/></b></a><e xmlns=""/></r>"#;
    same(body, source);
}

#[test]
fn applies_text_only_copy_by_default() {
    let body = r#"
      <xsl:output omit-xml-declaration="yes"/>
      <xsl:mode streamable="yes"/>
      <xsl:template match="b"><x>{.}</x></xsl:template>
    "#;
    let (out, _) = same(body, "<a>one<b>two</b><c>three<!--no--></c></a>");
    assert_eq!(out, "one<x>two</x>three");
}

#[test]
fn deep_copies_unmatched_elements() {
    let body = r#"
      <xsl:output omit-xml-declaration="yes"/>
      <xsl:mode streamable="yes" on-no-match="deep-copy"/>
      <xsl:template match="/"><doc><xsl:apply-templates/></doc></xsl:template>
    "#;
    let (out, _) = same(body, r#"<a k="v"><b>x</b><?p?><!--c--></a>"#);
    assert_eq!(out, r#"<doc><a k="v"><b>x</b><?p?><!--c--></a></doc>"#);
}

#[test]
fn writes_the_text_method() {
    let body = r#"
      <xsl:output method="text"/>
      <xsl:mode streamable="yes" on-no-match="shallow-skip"/>
      <xsl:template match="v">[{.}]</xsl:template>
    "#;
    let (out, _) = same(body, "<a><v>1 &lt; 2</v><w>no</w><v>3</v></a>");
    assert_eq!(out, "[1 < 2][3]");
}

#[test]
fn leaves_out_whitespace_in_dtd_element_content() {
    let body = r#"
      <xsl:output omit-xml-declaration="yes"/>
      <xsl:mode streamable="yes" on-no-match="shallow-copy"/>
      <xsl:template match="g"><g n="{count(node())}"><xsl:copy-of select="node()"/></g></xsl:template>
    "#;
    // `a` and `g` have element content, in streamed nodes and in nodes
    // read whole; `t` is mixed.
    let source = "<!DOCTYPE a [<!ELEMENT a (g|t)*><!ELEMENT g (i*)><!ELEMENT i EMPTY><!ELEMENT t (#PCDATA)>]>\
                  <a>\n <g>\n <i/> <i/>\n</g>\n <t> </t>\n</a>";
    let (out, stats) = same(body, source);
    assert_eq!(out, r#"<a><g n="2"><i/><i/></g><t> </t></a>"#);
    assert_eq!(stats.bursts, 1);
    // Also when a comment comes before the document type declaration.
    let (out, _) = same(body, &format!("<!--c-->{source}"));
    assert_eq!(out, r#"<!--c--><a><g n="2"><i/><i/></g><t> </t></a>"#);
}

#[test]
fn strips_whitespace_in_nodes_read_whole() {
    let body = r#"
      <xsl:output omit-xml-declaration="yes"/>
      <xsl:strip-space elements="*"/>
      <xsl:preserve-space elements="keep"/>
      <xsl:mode streamable="yes" on-no-match="shallow-copy"/>
      <xsl:template match="g"><g n="{count(node())}"><xsl:copy-of select="node()"/></g></xsl:template>
    "#;
    let source = "<a>\n <g>\n <i/> <keep> </keep>\n</g>\n</a>";
    let (out, stats) = same(body, source);
    assert_eq!(out, r#"<a><g n="2"><i/><keep> </keep></g></a>"#);
    assert_eq!(stats.bursts, 1);
}

#[test]
fn passes_stylesheet_parameters() {
    let body = r#"
      <xsl:output omit-xml-declaration="yes"/>
      <xsl:param name="tag" select="'none'"/>
      <xsl:mode streamable="yes" on-no-match="shallow-skip"/>
      <xsl:template match="v"><xsl:element name="{$tag}">{.}</xsl:element></xsl:template>
    "#;
    let s = compile(body);
    let streamer = Streamer::new(&s, None).unwrap().unwrap();
    let options = TransformOptions {
        params: std::collections::HashMap::from([(
            (String::new(), "tag".to_owned()),
            urdr_xdm::Sequence::one(Item::Atomic(urdr_xdm::AtomicValue::string("t"))),
        )]),
        ..TransformOptions::default()
    };
    let mut out = Vec::new();
    streamer
        .run(
            &s,
            &mut "<a><v>1</v></a>".as_bytes(),
            ParseOptions::default(),
            &mut out,
            &options,
        )
        .unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "<t>1</t>");
}

#[test]
fn declines_what_it_does_not_stream() {
    // A mode that is not declared streamable.
    let s = compile(r#"<xsl:template match="/">x</xsl:template>"#);
    assert!(Streamer::new(&s, None).unwrap().is_none());
    // An accumulator.
    let s = compile(
        r#"<xsl:mode streamable="yes"/>
           <xsl:accumulator name="n" initial-value="0" streamable="yes">
             <xsl:accumulator-rule match="a" select="$value + 1"/>
           </xsl:accumulator>"#,
    );
    assert!(Streamer::new(&s, None).unwrap().is_none());
    // Indented output.
    let s = compile(r#"<xsl:output indent="yes"/><xsl:mode streamable="yes"/>"#);
    assert!(Streamer::new(&s, None).unwrap().is_none());
}

#[test]
fn reports_malformed_input() {
    let s = compile(FILTER);
    assert_eq!(streamed(&s, "<orders><order>").unwrap_err(), "FODC0002");
}

#[test]
fn reports_dynamic_errors() {
    let body = r#"
      <xsl:mode streamable="yes" on-no-match="fail"/>
    "#;
    let s = compile(body);
    assert_eq!(streamed(&s, "<a/>").unwrap_err(), "XTDE0555");
}

/// An input of `n` orders, made as it is read.
struct Orders {
    n: u64,
    i: u64,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
    /// Bytes handed out so far.
    read: std::rc::Rc<std::cell::Cell<u64>>,
}

impl Orders {
    fn new(n: u64) -> Self {
        Self {
            n,
            i: 0,
            buf: b"<orders>\n".to_vec(),
            pos: 0,
            done: false,
            read: std::rc::Rc::default(),
        }
    }
}

impl Read for Orders {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos == self.buf.len() {
            if self.done {
                return Ok(0);
            }
            self.buf.clear();
            self.pos = 0;
            if self.i == self.n {
                self.buf.extend_from_slice(b"</orders>\n");
                self.done = true;
                continue;
            }
            let i = self.i;
            self.i += 1;
            write!(
                self.buf,
                r#"  <order id="{i}" region="r{}"><customer>Customer {i}</customer><item><price>{i}.50</price></item><note>A note on order {i}.</note></order>"#,
                i % 7
            )?;
            if i % 1000 == 999 {
                self.buf.extend_from_slice(b"<special/>");
            }
            self.buf.push(b'\n');
        }
        let k = out.len().min(self.buf.len() - self.pos);
        out[..k].copy_from_slice(&self.buf[self.pos..self.pos + k]);
        self.pos += k;
        self.read.set(self.read.get() + k as u64);
        Ok(k)
    }
}

/// Output that records how much input had been read when the first byte
/// after the start was written.
struct Watch {
    read: std::rc::Rc<std::cell::Cell<u64>>,
    written: u64,
    /// Input read when the output passed 1000 bytes.
    at: Option<u64>,
}

impl Write for Watch {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.written += b.len() as u64;
        if self.written > 1000 && self.at.is_none() {
            self.at = Some(self.read.get());
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn writes_while_it_reads() {
    let s = compile(FILTER);
    let streamer = Streamer::new(&s, None).unwrap().unwrap();
    let mut input = Orders::new(7_000);
    let mut out = Watch {
        read: input.read.clone(),
        written: 0,
        at: None,
    };
    let stats = streamer
        .run(
            &s,
            &mut input,
            ParseOptions::default(),
            &mut out,
            &TransformOptions::default(),
        )
        .unwrap();
    let total = input.read.get();
    // The first kilobyte of output is written long before the input ends.
    assert!(out.at.unwrap() < total / 10, "{:?} of {total}", out.at);
    assert_eq!(
        stats.bursts,
        (0..7_000).filter(|i| i % 7 == 3).count() as u64
    );
}

#[test]
fn applies_templates_to_element_children_only() {
    // `select="*"` leaves the whitespace between the children out, in a
    // rule that the default mode's built-in rule reaches.
    let body = r#"
      <xsl:output omit-xml-declaration="yes"/>
      <xsl:mode streamable="yes"/>
      <xsl:template match="doc"><out><xsl:apply-templates select="*"/></out></xsl:template>
      <xsl:template match="doc/*"><v><xsl:value-of select="."/></v></xsl:template>
    "#;
    let (out, _) = same(body, "<doc>\n <a>1</a>\n <b>2</b>\n</doc>");
    assert_eq!(out, "<out><v>1</v><v>2</v></out>");
    // Another selection is not the children as they come.
    let (out, _) = same(
        &body.replace(r#"select="*""#, r#"select="b""#),
        "<doc>\n <a>1</a>\n <b>2</b>\n</doc>",
    );
    assert_eq!(out, "<out><v>2</v></out>");
}
