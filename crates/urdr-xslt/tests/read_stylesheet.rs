//! Reading stylesheets: static processing, imports and static errors
//! (work package X-01).
#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xslt::static_eval::StaticHost;
use urdr_xslt::{
    CompileOptions, ModuleLoader, Stylesheet, StylesheetCache, XsltError, read_stylesheet,
};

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
fn use_when_drops_a_top_level_element_in_no_namespace() {
    let sheet = |data: &str| {
        format!(
            r#"<xsl:stylesheet {XSL} version="3.0">
                 <xsl:param name="debug" static="yes" select="false()"/>
                 {data}
                 <xsl:template name="a"/>
               </xsl:stylesheet>"#
        )
    };
    // Switched off, the element is not there, so its missing namespace is
    // no error (XSLT 3.0, section 3.13.1).
    let s = read(&sheet(r#"<data xsl:use-when="$debug"><item/></data>"#)).unwrap();
    assert_eq!(names(&s), vec![("param", 0), ("template", 0)]);
    // Kept, it is the error it was.
    assert_eq!(
        code(&sheet(r#"<data xsl:use-when="not($debug)"/>"#)),
        "XTSE0130"
    );
    assert_eq!(code(&sheet("<data/>")), "XTSE0130");
    // `use-when` in no namespace is the attribute of XSLT elements only.
    assert_eq!(code(&sheet(r#"<data use-when="false()"/>"#)), "XTSE0130");
    // An error in the attribute itself is still reported.
    assert_eq!(
        code(&sheet(r#"<data xsl:use-when="$nothing"/>"#)),
        "XPST0008"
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
fn static_errors_of_expressions_have_places() {
    // The errors found when the expressions are analyzed (`prepare`) say
    // where the expression is written, as the ones of reading do.
    let prepared = |text: &str| {
        let s = read(text).unwrap();
        urdr_xslt::prepare(&s, None).unwrap_err()
    };
    // An undeclared variable, in a template nothing calls: the place is
    // the name.
    let err = prepared(&format!(
        "<xsl:stylesheet {XSL} version=\"3.0\">\n  <xsl:template name=\"t\">\n    <xsl:value-of select=\"1,\n      $nope\"/>\n  </xsl:template>\n</xsl:stylesheet>"
    ));
    assert_eq!(err.code(), "XPST0008");
    assert_eq!(
        err.message(),
        "the variable $nope is not declared. Declare it with xsl:variable or xsl:param before it is used, or bind it with let or for in the expression"
    );
    let at = err.location().unwrap();
    assert_eq!(
        (at.uri.as_str(), at.line, at.column),
        ("file:///s/main.xsl", 4, 8)
    );
    assert!(err.to_string().ends_with("(file:///s/main.xsl:4:8)"));
    // In an attribute value template, and with the prefix as written.
    let err = prepared(&format!(
        "<xsl:stylesheet {XSL} version=\"3.0\" xmlns:err=\"http://www.w3.org/2005/xqt-errors\">\n  <xsl:template match=\"/\">\n    <a b=\"x{{$err:code}}\"/>\n  </xsl:template>\n</xsl:stylesheet>"
    ));
    assert_eq!(err.code(), "XPST0008");
    assert_eq!(
        err.message(),
        "the variable $err:code is not declared. Declare it with xsl:variable or xsl:param before it is used, or bind it with let or for in the expression"
    );
    assert_eq!(err.location().unwrap().line, 3);
    // In a pattern.
    let err = prepared(&format!(
        "<xsl:stylesheet {XSL} version=\"3.0\">\n\n  <xsl:template match=\"a[$p]\">\n    <xsl:param name=\"p\"/>\n  </xsl:template>\n</xsl:stylesheet>"
    ));
    assert_eq!(err.code(), "XPST0008");
    assert_eq!(err.location().unwrap().line, 3);
    // A function that does not exist.
    let err = prepared(&format!(
        "<xsl:stylesheet {XSL} version=\"3.0\">\n  <xsl:variable name=\"v\"\n    select=\"nope(1)\"/>\n</xsl:stylesheet>"
    ));
    assert_eq!(err.code(), "XPST0017");
    assert_eq!(err.location().unwrap().line, 3);
    // In an included module, the place names that module.
    let loader = Modules(HashMap::from([(
        "file:///s/part.xsl",
        "<xsl:stylesheet xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\" version=\"3.0\">\n  <xsl:function name=\"f:f\" xmlns:f=\"urn:f\">\n    <xsl:sequence select=\"$nope\"/>\n  </xsl:function>\n</xsl:stylesheet>",
    )]));
    let options = CompileOptions {
        loader: Some(&loader),
        ..CompileOptions::default()
    };
    let text = format!(
        "<xsl:stylesheet {XSL} version=\"3.0\">\n  <xsl:include href=\"part.xsl\"/>\n</xsl:stylesheet>"
    );
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let err = urdr_xslt::prepare(&s, None).unwrap_err();
    assert_eq!(err.code(), "XPST0008");
    let at = err.location().unwrap();
    assert_eq!((at.uri.as_str(), at.line), ("file:///s/part.xsl", 3));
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

/// A host that runs `fn:transform` for the static expressions of a
/// stylesheet: it reads the called stylesheet as it reads modules.
#[derive(Debug)]
struct Runs(std::sync::Mutex<HashMap<&'static str, String>>);

impl ModuleLoader for Runs {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        self.0
            .lock()
            .unwrap()
            .get(uri)
            .map(|t| t.as_bytes().to_vec())
            .ok_or_else(|| format!("no module {uri}"))
    }
}

impl urdr_xslt::TransformHost for Runs {
    fn documents(
        &self,
        _prepared: &urdr_xslt::Prepared,
        _base: &str,
    ) -> Result<Option<Arc<dyn urdr_xq_exec::AvailableDocuments>>, urdr_xq_exec::DynamicError> {
        Ok(None)
    }

    fn static_transformer(&self) -> Option<Arc<dyn urdr_xq_exec::Transformer>> {
        Some(Arc::new(Runs(std::sync::Mutex::new(
            self.0.lock().unwrap().clone(),
        ))))
    }
}

impl urdr_xq_exec::Transformer for Runs {
    fn transform(
        &self,
        options: &urdr_xdm::XdmMap,
        base_uri: Option<&str>,
        interrupt: &urdr_xq_exec::Interrupt,
    ) -> Result<urdr_xdm::XdmMap, urdr_xq_exec::DynamicError> {
        urdr_xslt::call_transform(options, base_uri, self, interrupt)
    }

    fn transform_kept(
        &self,
        options: &urdr_xdm::XdmMap,
        base_uri: Option<&str>,
        interrupt: &urdr_xq_exec::Interrupt,
    ) -> Result<(urdr_xdm::XdmMap, Vec<urdr_xq_exec::KeptRun>), urdr_xq_exec::DynamicError> {
        urdr_xslt::call_transform_kept(options, base_uri, self, interrupt)
    }
}

#[test]
fn a_static_expression_runs_a_transformation() {
    // Decision `static-expressions-transform`.
    let answer = |n: u32| {
        format!(
            r#"<xsl:stylesheet {XSL} version="3.0">
                 <xsl:template name="n"><xsl:sequence select="{n}"/></xsl:template>
               </xsl:stylesheet>"#
        )
    };
    let host = Arc::new(Runs(std::sync::Mutex::new(HashMap::from([(
        "file:///s/answer.xsl",
        answer(42),
    )]))));
    let main = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:variable name="n" static="yes" select="transform(map {{
                 'stylesheet-location': 'answer.xsl', 'initial-template': QName('', 'n'),
                 'delivery-format': 'raw' }})?output"/>
             <xsl:template name="yes" use-when="$n = 42"/>
             <xsl:output use-when="$n != 42"/>
           </xsl:stylesheet>"#
    );
    let options = || CompileOptions {
        loader: Some(&*host),
        static_host: StaticHost {
            transformer: Some(Arc::clone(&host) as Arc<dyn urdr_xq_exec::Transformer>),
            ..StaticHost::default()
        },
        ..CompileOptions::default()
    };
    // Which of the two declarations with a `use-when` is there.
    let kept = |s: &Stylesheet| {
        names(s)
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| *name != "variable")
            .collect::<Vec<_>>()
    };
    let s = read_stylesheet(main.as_bytes(), "file:///s/main.xsl", &options()).unwrap();
    assert_eq!(kept(&s), ["template"]);
    // A host without a processor does not offer the function.
    assert_eq!(code(&main), "NIMP0001");
    // Such a stylesheet is not kept: the cache does not see what the
    // transformation read.
    let cache = StylesheetCache::new(4);
    let first = cache
        .compile(main.as_bytes(), "file:///s/main.xsl", &options())
        .unwrap();
    assert_eq!(kept(&first.stylesheet), ["template"]);
    assert!(cache.is_empty());
    host.0
        .lock()
        .unwrap()
        .insert("file:///s/answer.xsl", answer(7));
    let second = cache
        .compile(main.as_bytes(), "file:///s/main.xsl", &options())
        .unwrap();
    assert_eq!(kept(&second.stylesheet), ["output"]);
    // One that runs none is kept as before.
    let plain =
        format!(r#"<xsl:stylesheet {XSL} version="3.0"><xsl:template name="t"/></xsl:stylesheet>"#);
    cache
        .compile(plain.as_bytes(), "file:///s/plain.xsl", &options())
        .unwrap();
    assert_eq!(cache.len(), 1);
}

#[test]
fn a_function_a_transformation_returned_can_be_called() {
    // Decision `static-expressions-transform`: the run behind such a
    // function is kept for as long as its caller needs it.
    const GET: &str = "transform(map { 'stylesheet-location': 'functions.xsl', \
        'initial-template': QName('', 'get'), 'delivery-format': 'raw' })?output";
    let functions = format!(
        r#"<xsl:stylesheet {XSL} xmlns:f="f" version="3.0">
             <xsl:variable name="limit" select="10"/>
             <xsl:template name="get"><xsl:sequence select="f:below#1"/></xsl:template>
             <xsl:function name="f:below">
               <xsl:param name="n"/>
               <xsl:sequence select="$n lt $limit"/>
             </xsl:function>
           </xsl:stylesheet>"#
    );
    let host = Arc::new(Runs(std::sync::Mutex::new(HashMap::from([(
        "file:///s/functions.xsl",
        functions,
    )]))));
    // A later static expression calls the function, through a function
    // of another static variable too.
    let main = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:variable name="below" static="yes" select="{GET}"/>
             <xsl:variable name="both" static="yes"
                 select="function($n) {{ $below($n) and $below(2 * $n) }}"/>
             <xsl:template name="yes" use-when="$both(4)"/>
             <xsl:output use-when="$both(6)"/>
             <xsl:template name="later"><xsl:sequence select="$below(1)"/></xsl:template>
             <xsl:template name="now"><xsl:sequence select="{GET}(1), {GET}(11)"/></xsl:template>
           </xsl:stylesheet>"#
    );
    let options = CompileOptions {
        loader: Some(&*host),
        static_host: StaticHost {
            transformer: Some(Arc::clone(&host) as Arc<dyn urdr_xq_exec::Transformer>),
            ..StaticHost::default()
        },
        ..CompileOptions::default()
    };
    let s = read_stylesheet(main.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let declared: Vec<&str> = names(&s).into_iter().map(|(name, _)| name).collect();
    assert_eq!(
        declared,
        ["variable", "variable", "template", "template", "template"]
    );

    let run = |template: &str| {
        urdr_xslt::transform(
            &s,
            urdr_xslt::TransformOptions {
                entry: Some(urdr_xslt::Entry::Template((
                    String::new(),
                    template.to_owned(),
                ))),
                raw: true,
                transformer: Some(Arc::clone(&host) as Arc<dyn urdr_xq_exec::Transformer>),
                ..urdr_xslt::TransformOptions::default()
            },
        )
        .map(|r| {
            let params = urdr_xml_serialize::Params {
                method: urdr_xml_serialize::Method::Adaptive,
                ..urdr_xml_serialize::Params::default()
            };
            urdr_xml_serialize::serialize(&r.principal, &params).unwrap()
        })
        .map_err(|e| e.code().to_owned())
    };
    // The transformation calls a function it gets from another one.
    assert_eq!(run("now").unwrap(), "true()\nfalse()");
    // The compiled stylesheet keeps the runs behind its static values,
    // so the function a static variable holds answers at run time too.
    assert_eq!(run("later").unwrap(), "true()");
}

/// A package that gets a function from a transformation in a static
/// variable and offers a function that calls it at run time.
struct BelowPackage(String);

impl urdr_xslt::PackageLoader for BelowPackage {
    fn versions(&self, name: &str) -> Vec<String> {
        if name == "urn:below" {
            vec!["1".to_owned()]
        } else {
            Vec::new()
        }
    }

    fn load(&self, name: &str, _version: &str) -> Result<(String, Vec<u8>), String> {
        if name == "urn:below" {
            Ok((
                "file:///s/below.xsl".to_owned(),
                self.0.clone().into_bytes(),
            ))
        } else {
            Err(format!("no package {name}"))
        }
    }
}

#[test]
fn a_static_variable_s_function_answers_wherever_the_stylesheet_runs() {
    const GET: &str = "transform(map { 'stylesheet-location': 'functions.xsl', \
        'initial-template': QName('', 'get'), 'delivery-format': 'raw' })?output";
    let functions = format!(
        r#"<xsl:stylesheet {XSL} xmlns:f="f" version="3.0">
             <xsl:variable name="limit" select="10"/>
             <xsl:template name="get"><xsl:sequence select="f:below#1"/></xsl:template>
             <xsl:function name="f:below">
               <xsl:param name="n"/>
               <xsl:sequence select="$n lt $limit"/>
             </xsl:function>
           </xsl:stylesheet>"#
    );
    let host = Arc::new(Runs(std::sync::Mutex::new(HashMap::from([(
        "file:///s/functions.xsl",
        functions,
    )]))));
    let package = BelowPackage(format!(
        r#"<xsl:package {XSL} xmlns:p="urn:p" name="urn:below" package-version="1" version="3.0">
             <xsl:variable name="below" static="yes" select="{GET}"/>
             <xsl:function name="p:below" visibility="public">
               <xsl:param name="n"/>
               <xsl:sequence select="$below($n)"/>
             </xsl:function>
           </xsl:package>"#
    ));
    // A static variable's own inline function, one that calls the
    // transformation's, and the function of a used package, whose static
    // variable is evaluated again when the stylesheet runs.
    let main = format!(
        r#"<xsl:stylesheet {XSL} xmlns:p="urn:p" version="3.0">
             <xsl:use-package name="urn:below"/>
             <xsl:variable name="below" static="yes" select="{GET}"/>
             <xsl:variable name="twice" static="yes" select="function($n) {{ 2 * $n }}"/>
             <xsl:variable name="both" static="yes"
                 select="function($n) {{ $below($n) and $below($twice($n)) }}"/>
             <xsl:template name="main">
               <xsl:sequence select="$below(9), $below(10), $twice(4), $both(4), $both(6),
                   p:below(1), p:below(11)"/>
             </xsl:template>
           </xsl:stylesheet>"#
    );
    let options = CompileOptions {
        loader: Some(&*host),
        packages: Some(&package),
        static_host: StaticHost {
            transformer: Some(Arc::clone(&host) as Arc<dyn urdr_xq_exec::Transformer>),
            ..StaticHost::default()
        },
        ..CompileOptions::default()
    };
    let s = read_stylesheet(main.as_bytes(), "file:///s/main.xsl", &options).unwrap();
    let run = |s: &urdr_xslt::Stylesheet| {
        let r = urdr_xslt::transform(
            s,
            urdr_xslt::TransformOptions {
                entry: Some(urdr_xslt::Entry::Template((
                    String::new(),
                    "main".to_owned(),
                ))),
                raw: true,
                transformer: Some(Arc::clone(&host) as Arc<dyn urdr_xq_exec::Transformer>),
                ..urdr_xslt::TransformOptions::default()
            },
        )
        .map_err(|e| e.code().to_owned())?;
        let params = urdr_xml_serialize::Params {
            method: urdr_xml_serialize::Method::Adaptive,
            item_separator: Some(" ".to_owned()),
            ..urdr_xml_serialize::Params::default()
        };
        Ok::<_, String>(urdr_xml_serialize::serialize(&r.principal, &params).unwrap())
    };
    const EXPECTED: &str = "true() false() 8 true() false() true() false()";
    assert_eq!(run(&s).unwrap(), EXPECTED);
    // On another thread, and on two at once.
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..2).map(|_| scope.spawn(|| run(&s))).collect();
        for t in threads {
            assert_eq!(t.join().unwrap().unwrap(), EXPECTED);
        }
    });
    // A copy keeps the runs when the stylesheet it was made of is gone.
    let copy = s.clone();
    drop(s);
    assert_eq!(run(&copy).unwrap(), EXPECTED);
}

#[test]
fn static_transformations_nest_only_so_deep() {
    // A stylesheet whose static expression transforms the stylesheet
    // itself would never be compiled.
    let itself = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:variable name="again" static="yes" select="transform(map {{
                 'stylesheet-location': 'itself.xsl', 'initial-template': QName('', 't'),
                 'delivery-format': 'raw' }})?output"/>
             <xsl:template name="t"/>
           </xsl:stylesheet>"#
    );
    let host = Arc::new(Runs(std::sync::Mutex::new(HashMap::from([(
        "file:///s/itself.xsl",
        itself.clone(),
    )]))));
    let options = CompileOptions {
        loader: Some(&*host),
        static_host: StaticHost {
            transformer: Some(Arc::clone(&host) as Arc<dyn urdr_xq_exec::Transformer>),
            ..StaticHost::default()
        },
        ..CompileOptions::default()
    };
    let error = read_stylesheet(itself.as_bytes(), "file:///s/itself.xsl", &options).unwrap_err();
    assert_eq!(error.code(), "LIMT0002", "{error:?}");
}

#[test]
fn every_thread_reads_the_static_values_of_a_compiled_stylesheet() {
    // A compiled stylesheet is kept for other requests, which run on
    // other threads: the values its static variables were given are the
    // same there, whatever they hold.
    let main = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:variable name="factor" static="yes" select="3"/>
             <xsl:variable name="many" static="yes" select="(1 to 300) ! string(.)"/>
             <xsl:variable name="held" static="yes"
                 select="map {{ 'many': $many, 'pair': [$many, $factor] }}"/>
             <xsl:variable name="module" static="yes" select="doc('')/*"/>
             <xsl:variable name="times" static="yes" select="function($n) {{ $n * $factor }}"/>
             <xsl:template name="main">
               <xsl:sequence select="$factor, count($many), $many[300],
                   count($held?many), $held?pair?1[7], $held?pair?2,
                   count($module/*:variable), $module/*:variable[1]/@name/string(),
                   $module/*:variable[1] is $module/*[1],
                   $times(14)"/>
             </xsl:template>
           </xsl:stylesheet>"#
    );
    let run = |s: &urdr_xslt::Stylesheet| {
        let r = urdr_xslt::transform(
            s,
            urdr_xslt::TransformOptions {
                entry: Some(urdr_xslt::Entry::Template((
                    String::new(),
                    "main".to_owned(),
                ))),
                raw: true,
                ..urdr_xslt::TransformOptions::default()
            },
        )
        .unwrap();
        let params = urdr_xml_serialize::Params {
            method: urdr_xml_serialize::Method::Adaptive,
            item_separator: Some(" ".to_owned()),
            ..urdr_xml_serialize::Params::default()
        };
        urdr_xml_serialize::serialize(&r.principal, &params).unwrap()
    };
    let s = read_stylesheet(
        main.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let expected = r#"3 300 "300" 300 "7" 3 5 "factor" true() 42"#;
    assert_eq!(run(&s), expected);
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(|| run(&s))).collect();
        for t in threads {
            assert_eq!(t.join().unwrap(), expected);
        }
    });
    // And of a copy of the stylesheet, as the cache hands out.
    let copy = s.clone();
    drop(s);
    assert_eq!(
        std::thread::spawn(move || run(&copy)).join().unwrap(),
        expected
    );
}

#[test]
fn a_static_variable_s_function_reads_other_static_variables() {
    // No transformation here: the functions belong to the runs of the
    // static expressions, which the compiled stylesheet keeps.
    let main = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:variable name="factor" static="yes" select="3"/>
             <xsl:variable name="times" static="yes" select="function($n) {{ $n * $factor }}"/>
             <xsl:variable name="twice" static="yes" select="function($n) {{ 2 * $n }}"/>
             <xsl:variable name="both" static="yes" select="function($n) {{ $twice($times($n)) }}"/>
             <xsl:template name="main">
               <xsl:sequence select="$twice(4), $times(4), $both(4)"/>
             </xsl:template>
           </xsl:stylesheet>"#
    );
    let run = |s: &urdr_xslt::Stylesheet| {
        let r = urdr_xslt::transform(
            s,
            urdr_xslt::TransformOptions {
                entry: Some(urdr_xslt::Entry::Template((
                    String::new(),
                    "main".to_owned(),
                ))),
                raw: true,
                ..urdr_xslt::TransformOptions::default()
            },
        )
        .unwrap();
        let params = urdr_xml_serialize::Params {
            method: urdr_xml_serialize::Method::Adaptive,
            item_separator: Some(" ".to_owned()),
            ..urdr_xml_serialize::Params::default()
        };
        urdr_xml_serialize::serialize(&r.principal, &params).unwrap()
    };
    let s = read_stylesheet(
        main.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    assert_eq!(run(&s), "8 12 24");

    // Such a stylesheet is not kept for the next run: a call into its
    // runs reads and stops as the request that compiled it does. One
    // whose static variables hold no function is kept as before.
    let cache = StylesheetCache::new(4);
    let compiled = cache
        .compile(
            main.as_bytes(),
            "file:///s/main.xsl",
            &CompileOptions::default(),
        )
        .unwrap();
    assert_eq!(run(&compiled.stylesheet), "8 12 24");
    assert!(cache.is_empty());
    let plain = format!(
        r#"<xsl:stylesheet {XSL} version="3.0">
             <xsl:variable name="factor" static="yes" select="3"/>
             <xsl:template name="main"><xsl:sequence select="$factor"/></xsl:template>
           </xsl:stylesheet>"#
    );
    cache
        .compile(
            plain.as_bytes(),
            "file:///s/plain.xsl",
            &CompileOptions::default(),
        )
        .unwrap();
    assert_eq!(cache.len(), 1);
}

/// Static errors say how to fix the mistake: "did you mean" for a
/// misspelt element, attribute, template or variable, where an element
/// belongs, and how to declare a prefix; a module that is not
/// well-formed XML has a place.
#[test]
fn static_errors_say_how_to_fix_them() {
    let error = |body: &str| {
        let text = format!("<xsl:stylesheet {XSL} version=\"3.0\">{body}</xsl:stylesheet>");
        let e = match read(&text) {
            Err(e) => e,
            Ok(s) => urdr_xslt::prepare(&s, None).expect_err("expected a static error"),
        };
        (e.code().to_owned(), e.message().to_owned())
    };
    let message = |body: &str| error(body).1;
    assert_eq!(
        error(r#"<xsl:template match="/"><xsl:valueof select="1"/></xsl:template>"#),
        (
            "XTSE0010".to_owned(),
            "xsl:valueof is not an XSLT instruction. Did you mean xsl:value-of?".to_owned()
        )
    );
    assert_eq!(
        message(r#"<xsl:templat match="/"/>"#),
        "xsl:templat is not an XSLT element. Did you mean xsl:template?"
    );
    assert_eq!(
        message(r#"<xsl:value-of select="1"/>"#),
        "xsl:value-of is not allowed at the top level: it is an instruction, so it belongs \
         inside a template or function"
    );
    assert_eq!(
        message(r#"<xsl:template match="/"><xsl:output method="xml"/></xsl:template>"#),
        "xsl:output is not allowed here, in xsl:template: it is a top-level declaration, so \
         it belongs directly in xsl:stylesheet"
    );
    assert_eq!(
        message(r#"<xsl:template match="/"><xsl:value-of selec="1"/></xsl:template>"#),
        "xsl:value-of cannot have the attribute selec. Did you mean select?"
    );
    assert_eq!(
        message(r#"<xsl:template><xsl:value-of select="1"/></xsl:template>"#),
        "xsl:template needs a match attribute (to apply it to nodes) or a name attribute \
         (to call it with xsl:call-template)"
    );
    assert_eq!(
        message(
            r#"<xsl:template name="header"/><xsl:template match="/"><xsl:call-template name="haeder"/></xsl:template>"#
        ),
        "no template is named haeder. Did you mean header?"
    );
    assert_eq!(
        message(
            r#"<xsl:variable name="title" select="1"/><xsl:template match="/"><xsl:value-of select="$titel"/></xsl:template>"#
        ),
        "the variable $titel is not declared. Did you mean $title?"
    );
    assert_eq!(
        message(r#"<xsl:template match="tei:p"/>"#),
        "namespace prefix 'tei' is not declared. Declare it on xsl:stylesheet, or on an \
         element around this one: xmlns:tei=\"http://www.tei-c.org/ns/1.0\""
    );
    assert_eq!(
        message(r#"<xsl:template match="/"><xsl:value-of select="tei:p"/></xsl:template>"#),
        "namespace prefix 'tei' is not declared. Declare it on xsl:stylesheet, or on an \
         element around this one: xmlns:tei=\"http://www.tei-c.org/ns/1.0\""
    );
    // An expression in a stylesheet is no query.
    assert_eq!(
        message(r#"<xsl:template match="/"><xsl:value-of select="1 +"/></xsl:template>"#),
        "expected an expression, found end of expression. The expression ends too early: \
         something is missing at its end"
    );
    let e = read(&format!(
        "<xsl:stylesheet {XSL} version=\"3.0\">\n<xsl:template match=\"/\">\n  <p>\n</xsl:template>\n</xsl:stylesheet>"
    ))
    .unwrap_err();
    assert_eq!(e.code(), "XTSE0165");
    let at = e.location().expect("a place");
    assert_eq!((at.uri.as_str(), at.line), ("file:///s/main.xsl", 4));
    assert_eq!(code(&format!("<xsl:stylesheet {XSL}/>")), "XTSE0010");
    assert_eq!(
        read(&format!("<xsl:stylesheet {XSL}/>"))
            .unwrap_err()
            .message(),
        "xsl:stylesheet must have a version attribute: add version=\"3.0\""
    );
}
