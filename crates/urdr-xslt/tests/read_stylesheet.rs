//! Reading stylesheets: static processing, imports and static errors
//! (work package X-01).
#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap.

use std::collections::HashMap;

use urdr_xslt::{CompileOptions, ModuleLoader, Stylesheet, XsltError, read_stylesheet};

/// Serves modules from memory, by URI.
struct Modules(HashMap<&'static str, &'static str>);

impl ModuleLoader for Modules {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        self.0
            .get(uri)
            .map(|t| t.as_bytes().to_vec())
            .ok_or_else(|| format!("no module {uri}"))
    }
}

fn read(text: &str) -> Result<Stylesheet, XsltError> {
    read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
}

fn code(text: &str) -> String {
    read(text)
        .expect_err("expected a static error")
        .code()
        .to_owned()
}

fn names(s: &Stylesheet) -> Vec<(&'static str, u32)> {
    s.declarations
        .iter()
        .map(|d| (d.element.name, d.precedence))
        .collect()
}

const XSL: &str = r#"xmlns:xsl="http://www.w3.org/1999/XSL/Transform""#;

#[test]
fn reads_a_simple_stylesheet() {
    let s = read(&format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:template match="/"><out>{{1 + 1}}</out></xsl:template>
           </xsl:stylesheet>"#
    ))
    .unwrap();
    assert_eq!(names(&s), vec![("template", 0)]);
    assert!(!s.is_package);
}

#[test]
fn use_when_drops_declarations() {
    let s = read(&format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:param name="debug" static="yes" select="false()"/>
             <xsl:template name="a" use-when="$debug"/>
             <xsl:template name="b" use-when="not($debug)"/>
             <xsl:template name="c" use-when="system-property('xsl:version') = '3.0'"/>
           </xsl:stylesheet>"#
    ))
    .unwrap();
    assert_eq!(
        names(&s),
        vec![("param", 0), ("template", 0), ("template", 0)]
    );
}

#[test]
fn shadow_attributes_take_static_values() {
    // The shadow attribute `_name` names the template from a static variable.
    let s = read(&format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:variable name="n" static="yes" select="'main'"/>
             <xsl:template _name="{{$n}}"/>
           </xsl:stylesheet>"#
    ))
    .unwrap();
    let template = &s.declarations[1].element;
    let name = template.attrs.iter().find(|a| a.name == "name").unwrap();
    assert!(matches!(&name.value, urdr_xslt::compile::Value::Text(t) if t == "main"));
}

#[test]
fn imports_have_lower_precedence() {
    let loader = Modules(HashMap::from([(
        "file:///s/lib.xsl",
        r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="3.0">
             <xsl:template name="lib"/>
           </xsl:stylesheet>"#,
    )]));
    let options = CompileOptions {
        loader: Some(&loader),
        ..CompileOptions::default()
    };
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:import href="lib.xsl"/>
             <xsl:template name="main"/>
           </xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    assert_eq!(names(&s), vec![("template", 0), ("template", 1)]);
}

#[test]
fn a_module_whose_use_when_is_false_is_empty() {
    let loader = Modules(HashMap::from([(
        "file:///s/lib.xsl",
        r#"<xsl:transform xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="3.0"
             use-when="false()">
             <xsl:template name="lib"/>
           </xsl:transform>"#,
    )]));
    let options = CompileOptions {
        loader: Some(&loader),
        ..CompileOptions::default()
    };
    let text = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:include href="lib.xsl"/>
             <xsl:template name="main"/>
           </xsl:stylesheet>"#
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    assert_eq!(names(&s), vec![("template", 0)]);
}

#[test]
fn reads_a_stylesheet_embedded_in_a_document() {
    let text = format!(
        r##"<?xml-stylesheet type="text/xsl" href="#s"?>
           <doc xmlns:p="urn:p" xsl:version="1.0" {XSL}>
             <head>
               <xsl:stylesheet id="s" version="3.0">
                 <xsl:template match="/" name="main"><out/></xsl:template>
               </xsl:stylesheet>
             </head>
           </doc>"##
    );
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/doc.xml#s",
        &CompileOptions::default(),
    )
    .unwrap();
    assert_eq!(names(&s), vec![("template", 0)]);
    let e = read_stylesheet(
        text.as_bytes(),
        "file:///s/doc.xml#t",
        &CompileOptions::default(),
    )
    .unwrap_err();
    assert_eq!(e.code(), "XTSE0165");
}

#[test]
fn import_cycles_are_errors() {
    let loader = Modules(HashMap::from([(
        "file:///s/main.xsl",
        r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="3.0">
             <xsl:import href="main.xsl"/>
           </xsl:stylesheet>"#,
    )]));
    let options = CompileOptions {
        loader: Some(&loader),
        ..CompileOptions::default()
    };
    let err = read_stylesheet(
        loader.0["file:///s/main.xsl"].as_bytes(),
        "file:///s/main.xsl",
        &options,
    )
    .unwrap_err();
    assert_eq!(err.code(), "XTSE0210");
}

#[test]
fn static_errors_have_codes_and_places() {
    let err = read(&format!(
        "<xsl:stylesheet {XSL} version=\"3.0\">\n  <xsl:template match=\"/\">\n    <xsl:value-of select=\"1 +\"/>\n  </xsl:template>\n</xsl:stylesheet>"
    ))
    .unwrap_err();
    assert_eq!(err.code(), "XPST0003");
    let at = err.location().unwrap();
    assert_eq!(at.uri, "file:///s/main.xsl");
    assert_eq!(at.line, 3);
}

#[test]
fn element_syntax_errors() {
    // Unknown attribute on an XSLT element.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0"><xsl:template match="/" bogus="1"/></xsl:stylesheet>"#
        )),
        "XTSE0090"
    );
    // Missing required attribute.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0"><xsl:template match="/"><xsl:if/></xsl:template></xsl:stylesheet>"#
        )),
        "XTSE0010"
    );
    // Text at the top level.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0">hello</xsl:stylesheet>"#
        )),
        "XTSE0120"
    );
    // Both select and content.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0"><xsl:variable name="v" select="1">2</xsl:variable></xsl:stylesheet>"#
        )),
        "XTSE0620"
    );
    // An invalid pattern.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0"><xsl:template match="1 + 2"/></xsl:stylesheet>"#
        )),
        "XTSE0340"
    );
    // An attribute value template with an unclosed brace.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0"><xsl:template match="/"><a b="{{1"/></xsl:template></xsl:stylesheet>"#
        )),
        "XTSE0350"
    );
    // default-validation is only preserve or strip.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0" default-validation="strict"/>"#
        )),
        "XTSE0020"
    );
    // A mode cannot be abstract.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0"><xsl:mode name="m" visibility="abstract"/></xsl:stylesheet>"#
        )),
        "XTSE0020"
    );
}

#[test]
fn forwards_compatible_mode_ignores_unknown_elements() {
    let s = read(&format!(
        r#"<xsl:stylesheet {XSL} version="4.0">
             <xsl:future-declaration/>
             <xsl:template match="/">
               <xsl:future-instruction><xsl:fallback>x</xsl:fallback></xsl:future-instruction>
             </xsl:template>
           </xsl:stylesheet>"#
    ))
    .unwrap();
    assert_eq!(names(&s), vec![("template", 0)]);
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0"><xsl:future-declaration/></xsl:stylesheet>"#
        )),
        "XTSE0010"
    );
}

#[test]
fn checks_across_declarations() {
    let cases = [
        // Two global variables with the same name and precedence.
        (
            r#"<xsl:variable name="v" select="1"/><xsl:variable name="v" select="2"/>"#,
            "XTSE0630",
        ),
        // Two named templates with the same name.
        (
            r#"<xsl:template name="t"/><xsl:template name="t"/>"#,
            "XTSE0660",
        ),
        // A call to a template that does not exist.
        (
            r#"<xsl:template name="main"><xsl:call-template name="nope"/></xsl:template>"#,
            "XTSE0650",
        ),
        // A parameter the called template does not declare.
        (
            r#"<xsl:template name="main"><xsl:call-template name="t"><xsl:with-param name="p" select="1"/></xsl:call-template></xsl:template><xsl:template name="t"/>"#,
            "XTSE0680",
        ),
        // An attribute set that is not declared.
        (
            r#"<xsl:template name="main"><xsl:element name="e" use-attribute-sets="none"/></xsl:template>"#,
            "XTSE0710",
        ),
        // Attribute sets that use each other.
        (
            r#"<xsl:attribute-set name="a" use-attribute-sets="b"/><xsl:attribute-set name="b" use-attribute-sets="a"/>"#,
            "XTSE0720",
        ),
        // A function name without a namespace.
        (r#"<xsl:function name="f"/>"#, "XTSE0740"),
        // Conflicting mode declarations.
        (
            r#"<xsl:mode on-no-match="fail"/><xsl:mode on-no-match="deep-copy"/>"#,
            "XTSE0545",
        ),
        // xsl:break that is not last in its xsl:iterate.
        (
            r#"<xsl:template name="main"><xsl:iterate select="1 to 3"><xsl:break/><x/></xsl:iterate></xsl:template>"#,
            "XTSE3120",
        ),
        // xsl:next-iteration outside xsl:iterate.
        (
            r#"<xsl:template name="main"><xsl:next-iteration/></xsl:template>"#,
            "XTSE0010",
        ),
        // A template name in the XSLT namespace.
        (r#"<xsl:template name="xsl:main"/>"#, "XTSE0080"),
    ];
    for (body, expected) in cases {
        let text = format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#);
        assert_eq!(code(&text), expected, "{body}");
    }
    // A higher precedence declaration overrides; xsl:initial-template is
    // allowed; XSLT 1.0 ignores extra parameters.
    read(&format!(
        r#"<xsl:stylesheet {XSL} version="1.0">
             <xsl:template name="xsl:initial-template"><xsl:call-template name="t"><xsl:with-param name="p" select="1"/></xsl:call-template></xsl:template>
             <xsl:template name="t"/>
           </xsl:stylesheet>"#
    ))
    .unwrap();
}

#[test]
fn declarations_know_the_modules_imported_into_their_level() {
    // `main` imports `a` (which imports `c`) and `b`, and includes `d`
    // (which imports `e`). Precedences count up as modules finish; a
    // level's imports are the precedences from `imports_from` up to its
    // own, so `b`, beside `a`, has none, and `d` shares `main`'s level.
    let module = |body: &str| -> &'static str {
        Box::leak(
            format!(r#"<xsl:stylesheet {XSL} version="3.0">{body}</xsl:stylesheet>"#)
                .into_boxed_str(),
        )
    };
    let loader = Modules(HashMap::from([
        (
            "file:///s/a.xsl",
            module(r#"<xsl:import href="c.xsl"/><xsl:template name="a"/>"#),
        ),
        ("file:///s/b.xsl", module(r#"<xsl:template name="b"/>"#)),
        ("file:///s/c.xsl", module(r#"<xsl:template name="c"/>"#)),
        (
            "file:///s/d.xsl",
            module(r#"<xsl:import href="e.xsl"/><xsl:template name="d"/>"#),
        ),
        ("file:///s/e.xsl", module(r#"<xsl:template name="e"/>"#)),
    ]));
    let options = CompileOptions {
        loader: Some(&loader),
        ..CompileOptions::default()
    };
    let text = module(
        r#"<xsl:import href="a.xsl"/><xsl:import href="b.xsl"/><xsl:include href="d.xsl"/><xsl:template name="main"/>"#,
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let levels: Vec<(String, u32, u32)> = s
        .declarations
        .iter()
        .map(|d| {
            (
                d.element.text("name").unwrap_or_default().to_owned(),
                d.precedence,
                d.imports_from,
            )
        })
        .collect();
    let level = |n: &str, p: u32, from: u32| (n.to_owned(), p, from);
    assert_eq!(
        levels,
        vec![
            level("c", 0, 0),
            level("a", 1, 0),
            level("b", 2, 2),
            level("e", 3, 3),
            level("d", 4, 0),
            level("main", 4, 0),
        ]
    );
}
