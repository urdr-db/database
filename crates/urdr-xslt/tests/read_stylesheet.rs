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
    // Urdr is not schema-aware.
    assert_eq!(
        code(&format!(
            r#"<xsl:stylesheet {XSL} version="3.0" default-validation="strict"/>"#
        )),
        "XTSE1660"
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
