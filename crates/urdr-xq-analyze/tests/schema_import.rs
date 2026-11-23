//! SA-05: in-scope schema definitions, from the host and from
//! `import schema`.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd::{self, Schema};
use urdr_xq_analyze::{ModuleResolver, NoModules, SchemaImportError, StaticContext, analyze_query};
use urdr_xq_syntax::{Language, Version};

const SCHEMA: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:t" xmlns:t="urn:t">
  <xs:simpleType name="small">
    <xs:restriction base="xs:integer"><xs:maxInclusive value="9"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="smalls"><xs:list itemType="t:small"/></xs:simpleType>
  <xs:simpleType name="either"><xs:union memberTypes="xs:date t:small"/></xs:simpleType>
  <xs:complexType name="pair">
    <xs:sequence><xs:element name="a"/><xs:element name="b"/></xs:sequence>
  </xs:complexType>
  <xs:element name="e" type="t:pair"/>
  <xs:attribute name="at" type="t:small"/>
</xs:schema>"#;

fn schema() -> Arc<Schema> {
    let doc = parse_tree(SCHEMA.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    Arc::new(xsd::load(&[doc]).unwrap())
}

/// Finds the test schema for `urn:t`, an invalid one for `urn:bad`, and
/// says why it cannot read the one for `urn:refused`.
struct Schemas;

impl ModuleResolver for Schemas {
    fn resolve(&self, _: &str, _: &[String]) -> Vec<String> {
        Vec::new()
    }

    fn schema(
        &self,
        namespace: &str,
        _: &[String],
    ) -> Result<Option<Arc<Schema>>, SchemaImportError> {
        match namespace {
            "urn:t" => Ok(Some(schema())),
            "urn:bad" => Err(SchemaImportError::Invalid("it breaks a rule".into())),
            "urn:refused" => Err(SchemaImportError::NotFound("you may not read it".into())),
            _ => Ok(None),
        }
    }
}

fn xquery(q: &str) -> Result<(), &'static str> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    analyze_query(q, &ctx, &Schemas)
        .map(drop)
        .map_err(|e| e.code())
}

fn xpath(q: &str, version: Version) -> Result<(), &'static str> {
    let mut ctx = StaticContext::new(Language::XPath, version);
    ctx.namespaces.push(("t".into(), "urn:t".into()));
    ctx.schema = Some(schema());
    analyze_query(q, &ctx, &Schemas)
        .map(drop)
        .map_err(|e| e.code())
}

const IMPORT: &str = "import schema namespace t = 'urn:t'; ";

#[test]
fn imported_types_and_declarations_can_be_named() {
    for q in [
        "3 instance of t:small",
        "t:small('3')",
        "'1 2' cast as t:smalls",
        "'1' cast as t:either",
        "() instance of t:either?",
        "() instance of element(*, t:pair)?",
        "() instance of schema-element(t:e)?",
        "() instance of schema-attribute(t:at)?",
        "t:small#1",
    ] {
        assert_eq!(xquery(&format!("{IMPORT}{q}")), Ok(()), "{q}");
        assert_eq!(xpath(q, Version::V3_1), Ok(()), "{q}");
    }
}

#[test]
fn names_outside_the_schemas_are_static_errors() {
    assert_eq!(xquery("3 instance of t:small"), Err("XPST0081"));
    let unknown = |q: &str| xquery(&format!("{IMPORT}{q}"));
    assert_eq!(unknown("3 instance of t:big"), Err("XPST0051"));
    assert_eq!(
        unknown("() instance of schema-element(t:f)?"),
        Err("XPST0008")
    );
    assert_eq!(
        unknown("() instance of element(*, t:none)?"),
        Err("XPST0008")
    );
    // A complex type is no cast target, nor an atomic type.
    assert_eq!(unknown("1 cast as t:pair"), Err("XQST0052"));
    assert_eq!(unknown("1 instance of t:pair"), Err("XPST0051"));
    // A list type is a cast target but no item type.
    assert_eq!(unknown("1 instance of t:smalls"), Err("XPST0051"));
    // XPath 2.0 has no union item types.
    assert_eq!(
        xpath("1 instance of t:either", Version::V1_0),
        Err("XPST0051")
    );
}

#[test]
fn schema_imports_must_be_found_valid_and_distinct() {
    assert_eq!(xquery("import schema 'urn:none'; 1"), Err("XQST0059"));
    // A host without schema import.
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let e = analyze_query("import schema 'urn:t'; 1", &ctx, &NoModules).unwrap_err();
    assert_eq!(e.code(), "XQST0009");
    assert_eq!(xquery("import schema 'urn:bad'; 1"), Err("XQST0012"));
    assert_eq!(xquery("import schema 'urn:refused'; 1"), Err("XQST0059"));
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let e = analyze_query("import schema 'urn:refused'; 1", &ctx, &Schemas).unwrap_err();
    assert!(
        e.message().contains("you may not read it"),
        "{}",
        e.message()
    );
    assert_eq!(
        xquery("import schema 'urn:t'; import schema namespace u = 'urn:t'; 1"),
        Err("XQST0058")
    );
    // A schema may give the default element namespace.
    assert_eq!(
        xquery(
            "import schema default element namespace 'urn:t'; () instance of schema-element(e)?"
        ),
        Ok(())
    );
}

/// The test schemas, and a library module `urn:lib` whose functions name
/// the schema's components.
struct WithLibrary(&'static str);

impl ModuleResolver for WithLibrary {
    fn resolve(&self, namespace: &str, _: &[String]) -> Vec<String> {
        if namespace == "urn:lib" {
            vec![format!(
                "module namespace lib = 'urn:lib'; {IMPORT}declare function lib:f($a as {}) {{ $a }};",
                self.0
            )]
        } else {
            Vec::new()
        }
    }

    fn schema(
        &self,
        namespace: &str,
        locations: &[String],
    ) -> Result<Option<Arc<Schema>>, SchemaImportError> {
        Schemas.schema(namespace, locations)
    }
}

#[test]
fn xquery_1_0_imports_need_the_schema_components_of_the_interface() {
    // XQST0036 (XQuery 1.0 only): an importing module must have the types
    // and declarations that the library's function signatures name.
    let run = |param: &'static str, import: bool, version: Version| {
        let ctx = StaticContext::new(Language::XQuery, version);
        let q = format!(
            "{}import module namespace lib = 'urn:lib'; 1",
            if import { IMPORT } else { "" }
        );
        analyze_query(&q, &ctx, &WithLibrary(param))
            .map(drop)
            .map_err(|e| e.code())
    };
    for param in ["t:small", "schema-element(t:e)", "schema-attribute(t:at)?"] {
        assert_eq!(run(param, false, Version::V1_0), Err("XQST0036"), "{param}");
        assert_eq!(run(param, true, Version::V1_0), Ok(()), "{param}");
        assert_eq!(run(param, false, Version::V3_1), Ok(()), "{param}");
    }
}

#[test]
fn functions_may_not_take_the_name_of_a_constructor_function() {
    // XQST0034: t:small#1 is the constructor function of the type.
    let q = "declare function t:small($a) { $a }; 1";
    assert_eq!(xquery(&format!("{IMPORT}{q}")), Err("XQST0034"));
    // Another arity, or a complex type's name, is free.
    for q in [
        "declare function t:small($a, $b) { $a }; 1",
        "declare function t:pair($a) { $a }; 1",
    ] {
        assert_eq!(xquery(&format!("{IMPORT}{q}")), Ok(()), "{q}");
    }
}
