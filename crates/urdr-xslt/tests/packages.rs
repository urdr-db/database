//! Stylesheet packages: `xsl:use-package`, `xsl:expose`, `xsl:accept` and
//! `xsl:override` (work package X-04).
#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap.

use urdr_xslt::{
    CompileOptions, Entry, PackageLoader, TransformOptions, read_stylesheet, transform,
};

const XSL: &str = r#"xmlns:xsl="http://www.w3.org/1999/XSL/Transform""#;

/// Packages in memory: (name, version, text).
struct Library(Vec<(&'static str, &'static str, String)>);

impl PackageLoader for Library {
    fn versions(&self, name: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|(n, _, _)| *n == name)
            .map(|(_, v, _)| (*v).to_owned())
            .collect()
    }

    fn load(&self, name: &str, version: &str) -> Result<(String, Vec<u8>), String> {
        self.0
            .iter()
            .find(|(n, v, _)| *n == name && *v == version)
            .map(|(_, v, t)| (format!("file:///lib/{v}.xsl"), t.clone().into_bytes()))
            .ok_or_else(|| format!("no {name} {version}"))
    }
}

/// A library package `urn:lib` with the given version and declarations.
fn lib(version: &'static str, body: &str) -> (&'static str, &'static str, String) {
    (
        "urn:lib",
        version,
        format!(
            r#"<xsl:package {XSL} xmlns:l="urn:l" name="urn:lib" package-version="{version}" version="3.0">{body}</xsl:package>"#
        ),
    )
}

/// Runs `xsl:initial-template` of a package whose body is `body`, with
/// `library` available, and serializes the result or returns the error code.
fn run(library: &Library, body: &str) -> Result<String, String> {
    let text = format!(
        r#"<xsl:package {XSL} xmlns:l="urn:l" name="urn:main" version="3.0">{body}
             </xsl:package>"#
    );
    let options = CompileOptions {
        packages: Some(library),
        ..CompileOptions::default()
    };
    let s = read_stylesheet(text.as_bytes(), "file:///main.xsl", &options)
        .map_err(|e| e.code().to_owned())?;
    let result = transform(
        &s,
        TransformOptions {
            entry: Some(Entry::Template((
                "http://www.w3.org/1999/XSL/Transform".into(),
                "initial-template".into(),
            ))),
            ..TransformOptions::default()
        },
    )
    .map_err(|e| e.code().to_owned())?
    .principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    Ok(urdr_xml_serialize::serialize(&result, &params).unwrap())
}

const MAIN: &str = r#"<xsl:template name="xsl:initial-template" visibility="public">"#;

#[test]
fn public_components_are_used_and_private_ones_are_not_seen() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:function name="l:double" visibility="public">
             <xsl:param name="x"/><xsl:sequence select="l:twice($x)"/>
           </xsl:function>
           <xsl:function name="l:twice"><xsl:param name="x"/><xsl:sequence select="$x * 2"/></xsl:function>
           <xsl:variable name="l:v" select="'lib'" visibility="final"/>"#,
    )]);
    let body = format!(
        r#"<xsl:use-package name="urn:lib"/>
           {MAIN}<out>{{l:double(21)}} {{$l:v}}</out></xsl:template>"#
    );
    assert_eq!(
        run(
            &library,
            &body.replace("<out>", "<out xsl:expand-text='yes'>")
        )
        .unwrap(),
        r#"<out xmlns:l="urn:l">42 lib</out>"#
    );
    // l:twice is private to the library.
    let body = format!(
        r#"<xsl:use-package name="urn:lib"/>
           {MAIN}<out><xsl:sequence select="l:twice(1)"/></out></xsl:template>"#
    );
    assert_eq!(run(&library, &body).unwrap_err(), "XPST0017");
}

#[test]
fn the_highest_matching_version_is_used() {
    let library = Library(vec![
        lib(
            "1.0",
            r#"<xsl:variable name="l:v" select="1" visibility="public"/>"#,
        ),
        lib(
            "1.5",
            r#"<xsl:variable name="l:v" select="15" visibility="public"/>"#,
        ),
        lib(
            "2.0-beta",
            r#"<xsl:variable name="l:v" select="2" visibility="public"/>"#,
        ),
    ]);
    let get = |range: &str| {
        run(
            &library,
            &format!(
                r#"<xsl:use-package name="urn:lib" package-version="{range}"/>
                   {MAIN}<xsl:sequence select="$l:v"/></xsl:template>"#
            ),
        )
    };
    assert_eq!(get("*").unwrap(), "2");
    assert_eq!(get("1.*").unwrap(), "15");
    assert_eq!(get("to 1.2").unwrap(), "1");
    assert_eq!(get("2+").unwrap_err(), "XTSE3000");
}

#[test]
fn overrides_reach_calls_inside_the_used_package() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:function name="l:name" visibility="public"><xsl:sequence select="'lib'"/></xsl:function>
           <xsl:function name="l:greet" visibility="public">
             <xsl:sequence select="'hello ' || l:name()"/>
           </xsl:function>"#,
    )]);
    let body = format!(
        r#"<xsl:use-package name="urn:lib">
             <xsl:override>
               <xsl:function name="l:name" visibility="public">
                 <xsl:sequence select="'main, not ' || xsl:original()"/>
               </xsl:function>
             </xsl:override>
           </xsl:use-package>
           {MAIN}<xsl:sequence select="l:greet()"/></xsl:template>"#
    );
    assert_eq!(run(&library, &body).unwrap(), "hello main, not lib");
}

#[test]
fn accept_and_expose_control_what_is_seen() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:expose component="function" names="l:*" visibility="public"/>
           <xsl:function name="l:a"><xsl:sequence select="'a'"/></xsl:function>
           <xsl:function name="l:b"><xsl:sequence select="'b'"/></xsl:function>"#,
    )]);
    let run_with = |accept: &str, call: &str| {
        run(
            &library,
            &format!(
                r#"<xsl:use-package name="urn:lib">{accept}</xsl:use-package>
                   {MAIN}<xsl:sequence select="{call}"/></xsl:template>"#
            ),
        )
    };
    assert_eq!(run_with("", "l:a() || l:b()").unwrap(), "ab");
    let hide_b = r#"<xsl:accept component="function" names="l:b#0" visibility="hidden"/>"#;
    assert_eq!(run_with(hide_b, "l:a()").unwrap(), "a");
    assert_eq!(run_with(hide_b, "l:b()").unwrap_err(), "XPST0017");
    // An accepted component cannot be declared again.
    let again = format!(
        r#"<xsl:use-package name="urn:lib"/>
           <xsl:function name="l:a"><xsl:sequence select="'mine'"/></xsl:function>
           {MAIN}<xsl:sequence select="l:a()"/></xsl:template>"#
    );
    assert_eq!(run(&library, &again).unwrap_err(), "XTSE3050");
}

#[test]
fn abstract_components_must_be_overridden() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:function name="l:hook" visibility="abstract"/>
           <xsl:function name="l:run" visibility="public"><xsl:sequence select="l:hook()"/></xsl:function>"#,
    )]);
    let call = format!(r#"{MAIN}<xsl:sequence select="l:run()"/></xsl:template>"#);
    // Hidden by default: calling it is a dynamic error.
    assert_eq!(
        run(
            &library,
            &format!(r#"<xsl:use-package name="urn:lib"/>{call}"#)
        )
        .unwrap_err(),
        "XTDE3052"
    );
    let overridden = format!(
        r#"<xsl:use-package name="urn:lib">
             <xsl:override><xsl:function name="l:hook"><xsl:sequence select="'done'"/></xsl:function></xsl:override>
           </xsl:use-package>{call}"#
    );
    assert_eq!(run(&library, &overridden).unwrap(), "done");
    // Still abstract in a stylesheet that runs: a static error.
    let kept = format!(
        r#"<xsl:use-package name="urn:lib">
             <xsl:accept component="function" names="l:hook#0" visibility="abstract"/>
           </xsl:use-package>{call}"#
    );
    assert_eq!(run(&library, &kept).unwrap_err(), "XTSE3080");
}

#[test]
fn each_package_has_its_own_unnamed_mode_and_keys() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:mode/>
           <xsl:key name="k" match="*" use="@id"/>
           <xsl:template match="*">lib</xsl:template>
           <xsl:function name="l:apply" visibility="public">
             <xsl:param name="n"/><xsl:apply-templates select="$n"/>
           </xsl:function>
           <xsl:function name="l:find" visibility="public">
             <xsl:param name="d"/><xsl:sequence select="key('k', 'x', $d)/name()"/>
           </xsl:function>"#,
    )]);
    let body = format!(
        r#"<xsl:use-package name="urn:lib"/>
           <xsl:mode/>
           <xsl:template match="*">main</xsl:template>
           <xsl:variable name="d"><a id="x"/></xsl:variable>
           {MAIN}<xsl:apply-templates select="$d/*"/>-<xsl:sequence select="l:apply($d/*)"/>-<xsl:sequence select="l:find($d)"/></xsl:template>"#
    );
    assert_eq!(run(&library, &body).unwrap(), "main-lib-a");
    // The library's key is not the using package's.
    let body = format!(
        r#"<xsl:use-package name="urn:lib"/>
           <xsl:variable name="d"><a id="x"/></xsl:variable>
           {MAIN}<xsl:sequence select="key('k', 'x', $d)"/></xsl:template>"#
    );
    assert_eq!(run(&library, &body).unwrap_err(), "XTDE1260");
}

#[test]
fn package_errors() {
    let library = Library(vec![(
        "urn:loop",
        "1",
        format!(
            r#"<xsl:package {XSL} name="urn:loop" version="3.0"><xsl:use-package name="urn:loop"/></xsl:package>"#
        ),
    )]);
    assert_eq!(
        run(
            &library,
            &format!(r#"<xsl:use-package name="urn:none"/>{MAIN}x</xsl:template>"#)
        )
        .unwrap_err(),
        "XTSE3000"
    );
    assert_eq!(
        run(
            &library,
            &format!(r#"<xsl:use-package name="urn:loop"/>{MAIN}x</xsl:template>"#)
        )
        .unwrap_err(),
        "XTSE3005"
    );
    // Without a package loader, no package can be found.
    let s = read_stylesheet(
        format!(
            r#"<xsl:package {XSL} version="3.0"><xsl:use-package name="urn:lib"/></xsl:package>"#
        )
        .as_bytes(),
        "file:///main.xsl",
        &CompileOptions::default(),
    );
    assert_eq!(s.unwrap_err().code(), "XTSE3000");
}

#[test]
fn function_lookup_in_a_used_package_sees_that_package() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:function name="l:twice"><xsl:param name="x"/><xsl:sequence select="$x * 2"/></xsl:function>
           <xsl:template name="l:t" visibility="public">
             <t private="{function-lookup(QName('urn:l', 'twice'), 1)(4)}"
                other="{exists(function-lookup(QName('urn:l', 'own'), 1))}"
                builtin="{function-lookup(QName('http://www.w3.org/2005/xpath-functions', 'abs'), 1)(-2)}"/>
           </xsl:template>"#,
    )]);
    let body = format!(
        r#"<xsl:use-package name="urn:lib"/>
           <xsl:function name="l:own" visibility="public"><xsl:param name="x"/><xsl:sequence select="$x"/></xsl:function>
           {MAIN}<xsl:call-template name="l:t"/></xsl:template>"#
    );
    assert_eq!(
        run(&library, &body).unwrap(),
        r#"<t xmlns:l="urn:l" private="8" other="false" builtin="2"/>"#
    );
}

#[test]
fn a_library_package_has_no_global_context_item() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:global-context-item use="required"/>
           <xsl:variable name="l:v" select="1" visibility="public"/>"#,
    )]);
    let body = format!(
        r#"<xsl:use-package name="urn:lib"/>
           {MAIN}<out><xsl:value-of select="$l:v"/></out></xsl:template>"#
    );
    assert_eq!(run(&library, &body).unwrap_err(), "XTTE0590");
}

#[test]
fn an_overridden_required_parameter_is_not_required() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:param name="l:p" required="yes"/>"#,
    )]);
    let body = format!(
        r#"<xsl:use-package name="urn:lib">
             <xsl:override><xsl:param name="l:p" select="'given'"/></xsl:override>
           </xsl:use-package>
           {MAIN}<out><xsl:value-of select="$l:p"/></out></xsl:template>"#
    );
    assert_eq!(
        run(&library, &body).unwrap(),
        r#"<out xmlns:l="urn:l">given</out>"#
    );
}

#[test]
fn each_package_has_its_own_decimal_formats_and_namespace_aliases() {
    let library = Library(vec![lib(
        "1.0",
        r#"<xsl:decimal-format decimal-separator="," grouping-separator="."/>
           <xsl:decimal-format name="l:f" grouping-separator="'"/>
           <xsl:namespace-alias stylesheet-prefix="a" result-prefix="b" xmlns:a="urn:a" xmlns:b="urn:b"/>
           <xsl:function name="l:format" visibility="public">
             <xsl:param name="n"/>
             <xsl:sequence select="format-number($n, '0,0'), format-number($n, '#''##0.0', 'l:f')"/>
           </xsl:function>
           <xsl:function name="l:element" visibility="public"><a:e xmlns:a="urn:a"/></xsl:function>"#,
    )]);
    // The library's unnamed format and its alias are its own: here `.`
    // is the decimal separator and `urn:a` stays as written.
    let body = format!(
        r#"<xsl:use-package name="urn:lib"/>
           <xsl:variable name="mine" as="element()"><a:e xmlns:a="urn:a"/></xsl:variable>
           {MAIN}<xsl:sequence select="l:format(1234.5), format-number(1234.5, '0.0'), namespace-uri(l:element()), namespace-uri($mine)"/></xsl:template>"#
    );
    assert_eq!(
        run(&library, &body).unwrap(),
        "1234,5 1'234.5 1234.5 urn:b urn:a"
    );
    // The library's named format is not the using package's.
    let body = format!(
        r#"<xsl:use-package name="urn:lib"/>
           {MAIN}<xsl:sequence select="format-number(1, '0', 'l:f')"/></xsl:template>"#
    );
    assert_eq!(run(&library, &body).unwrap_err(), "FODF1280");
}
