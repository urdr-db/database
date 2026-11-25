//! `import schema` in queries the server runs (package SA-08, audit item
//! 1 of 23 Nov 2026, decision `query-schema-import`).
//!
//! A query names its schema with location hints:
//!
//! ```xquery
//! import schema namespace t = "urn:letters" at "/archive/schemas/letters.xsd";
//! ```
//!
//! Each hint is a stored document (`/database/collection/name`, or a path
//! relative to the query's context document) or the address of a schema
//! on a schema site. They are read through [`Sources`], with the same
//! checks as validation: `read` permission on a stored schema's
//! collection, and for one on the web the list of schema sites, the
//! address checks and the store's limits. A query never agrees to plain
//! `http:` itself: such a schema is used only when the server already
//! keeps a copy, downloaded when someone agreed while validating.
//!
//! Compiled schemas are kept in [`crate::schema_cache`], so a schema is
//! compiled once, not on every query.
//!
//! Library modules (`import module`) are found by
//! [`crate::query_modules`].

use std::sync::Arc;

use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_validate::xsd::{self, Schema};
use urdr_xq_analyze::{ModuleResolver, SchemaImportError};

use crate::error::{EngineError, ErrorCode};
use crate::schemas::{Sources, resolve, split};

/// The namespace of XML Schema documents.
const XS: &str = "http://www.w3.org/2001/XMLSchema";

/// Finds the schemas a query imports, as one user may read them.
pub(crate) struct QuerySchemas<'a> {
    sources: Sources<'a>,
    /// What relative hints resolve against: the context document's path,
    /// if the query has one.
    base: Option<String>,
}

impl<'a> QuerySchemas<'a> {
    /// The schemas `sources` can read, with relative hints resolving
    /// against `base`, a path such as `/archive/letters/1.xml`.
    pub(crate) fn new(sources: Sources<'a>, base: Option<String>) -> Self {
        Self {
            sources: sources.fingerprinting(),
            base,
        }
    }

    /// The hint `location` as a path in the server (`Ok`) or an address
    /// (`Err`).
    fn place(&self, location: &str) -> Result<Result<String, String>, String> {
        let location = location.trim();
        match &self.base {
            Some(base) => Ok(resolve(location, base)),
            None => match resolve(location, "/") {
                Ok(path) if location.starts_with('/') => Ok(Ok(path)),
                Ok(_) => Err(format!(
                    "the location {location:?} is relative, and the query has no context \
                     document to resolve it against; write it as /database/collection/name"
                )),
                Err(uri) => Ok(Err(uri)),
            },
        }
    }

    fn compile(
        &self,
        namespace: &str,
        places: &[Result<String, String>],
    ) -> Result<Arc<Schema>, SchemaImportError> {
        let mut roots = Vec::new();
        for place in places {
            let root = match place {
                Ok(path) => self.sources.stored(path).map_err(|e| match e.code {
                    ErrorCode::RES0001 if split(path).is_some() => {
                        SchemaImportError::NotFound(format!("{path} is not stored"))
                    }
                    _ => SchemaImportError::NotFound(e.message),
                })?,
                Err(uri) => self.sources.web(uri).map_err(|e| not_found(&e))?,
            };
            roots.push(root);
        }
        if !roots
            .iter()
            .any(|r| target_namespace(r).as_deref() == Some(namespace))
        {
            let shown: Vec<String> = places
                .iter()
                .map(|p| p.clone().unwrap_or_else(|u| u))
                .collect();
            return Err(SchemaImportError::NotFound(format!(
                "{} {} no XML Schema document with target namespace {namespace:?}",
                shown.join(", "),
                if shown.len() == 1 { "is" } else { "are" },
            )));
        }
        let compiled =
            xsd::load_with_xpath(&roots, &self.sources, Arc::new(urdr_xq_exec::SchemaXPath));
        // A refused or failed download of an include or import is
        // reported as itself.
        if let Some(e) = self.sources.failure.take() {
            return Err(not_found(&e));
        }
        compiled
            .map(Arc::new)
            .map_err(|e| SchemaImportError::Invalid(e.to_string()))
    }
}

fn not_found(e: &EngineError) -> SchemaImportError {
    SchemaImportError::NotFound(e.message.clone())
}

/// The `targetNamespace` of a schema document, empty for none; `None` if
/// it is not an XML Schema document.
fn target_namespace(root: &NodeHandle) -> Option<String> {
    let element = match root.kind() {
        NodeKind::Document => root.children().find(|c| c.kind() == NodeKind::Element)?,
        _ => root.clone(),
    };
    let name = element.name()?;
    if name.namespace() != Some(XS) || name.local_name() != "schema" {
        return None;
    }
    let target = element
        .attributes()
        .find(|a| {
            a.name()
                .is_some_and(|n| n.namespace().is_none() && n.local_name() == "targetNamespace")
        })
        .map(|a| a.string_value())
        .unwrap_or_default();
    Some(target)
}

impl ModuleResolver for QuerySchemas<'_> {
    fn resolve(&self, _namespace: &str, _locations: &[String]) -> Vec<String> {
        Vec::new()
    }

    fn schema(
        &self,
        namespace: &str,
        locations: &[String],
    ) -> Result<Option<Arc<Schema>>, SchemaImportError> {
        if locations.is_empty() {
            return Err(SchemaImportError::NotFound(
                "name the schema with a location: import schema ... at \
                 \"/database/collection/schema.xsd\""
                    .to_owned(),
            ));
        }
        let mut places = Vec::new();
        for l in locations {
            places.push(self.place(l).map_err(SchemaImportError::NotFound)?);
        }
        let mut key = format!("query\n{namespace}");
        for p in &places {
            key.push('\n');
            match p {
                Ok(path) => key.push_str(path),
                Err(uri) => key.push_str(uri),
            }
        }
        let cache = &self.sources.web.compiled;
        if let Some((schema, _)) = cache.get(&key, &self.sources) {
            return Ok(Some(schema));
        }
        self.sources.take_prints();
        let schema = self.compile(namespace, &places)?;
        cache.put(&key, self.sources.take_prints(), Vec::new(), &schema);
        Ok(Some(schema))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::{AccessControl, Engine, ScramCredential, StoreMode};

    const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t" xmlns:t="urn:t">
  <xs:include schemaLocation="types.xsd"/>
  <xs:element name="a" type="t:n"/>
</xs:schema>"#;
    const TYPES: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="n"><xs:restriction base="xs:integer"/></xs:simpleType>
</xs:schema>"#;

    fn import(engine: &Engine, user: &str) -> Result<Option<Arc<Schema>>, SchemaImportError> {
        let sources = Sources::new(&engine.resources, &engine.web, user);
        QuerySchemas::new(sources, None).schema("urn:t", &["/d/s/t.xsd".to_owned()])
    }

    #[test]
    fn a_schema_is_compiled_once_until_a_document_changes() {
        let dir = tempfile::tempdir().unwrap();
        let admin = ScramCredential::new("admin password", 4096).unwrap();
        let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
        let a = e.session("admin");
        a.create_database("d").unwrap();
        a.create_collection("d", "s").unwrap();
        for (p, t) in [("s/t.xsd", SCHEMA), ("s/types.xsd", TYPES)] {
            a.store_document("d", p, StoreMode::Upsert, t.as_bytes().to_vec())
                .unwrap();
        }
        let first = import(&e, "admin").unwrap().unwrap();
        let second = import(&e, "admin").unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(e.web.compiled.len(), 1);

        // Storing another document changes nothing.
        a.store_document(
            "d",
            "s/other.xsd",
            StoreMode::Upsert,
            TYPES.as_bytes().to_vec(),
        )
        .unwrap();
        assert!(Arc::ptr_eq(&first, &import(&e, "admin").unwrap().unwrap()));

        // A database dropped and created again may give its documents the
        // same IDs as before; its schemas are still compiled again.
        a.drop_database("d").unwrap();
        a.create_database("d").unwrap();
        a.create_collection("d", "s").unwrap();
        let narrower = TYPES.replace("xs:integer", "xs:byte");
        for (p, t) in [("s/t.xsd", SCHEMA), ("s/types.xsd", narrower.as_str())] {
            a.store_document("d", p, StoreMode::Upsert, t.as_bytes().to_vec())
                .unwrap();
        }
        let recreated = import(&e, "admin").unwrap().unwrap();
        assert!(!Arc::ptr_eq(&first, &recreated));

        // Another include: compiled again, in place of the old one.
        let other = TYPES.replace("xs:integer", "xs:string");
        a.store_document("d", "s/types.xsd", StoreMode::Upsert, other.into_bytes())
            .unwrap();
        let third = import(&e, "admin").unwrap().unwrap();
        assert!(!Arc::ptr_eq(&recreated, &third));
        assert_eq!(e.web.compiled.len(), 1);

        // A user who may not read the schema does not get the kept one.
        a.create_user("nobody", "nobody password").unwrap();
        assert!(matches!(
            import(&e, "nobody"),
            Err(SchemaImportError::NotFound(_))
        ));
        assert!(Arc::ptr_eq(&third, &import(&e, "admin").unwrap().unwrap()));
    }
}
