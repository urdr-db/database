//! Checking a document's text against its XML Schema before it is stored
//! (work package ST-08, decision `validate-request`): the `Validate`
//! request, which an editor sends as the user types.
//!
//! The schema comes from the database, as decision `schema-sources`
//! describes: named by the request, or found through the document's
//! location hints (`xsi:schemaLocation`, `xsi:noNamespaceSchemaLocation`
//! and `xml-model` processing instructions), resolved against the
//! document's own path. Includes and imports resolve the same way.
//! Schemas on the web are not fetched yet (package SA-08); a hint naming
//! one gives [`ValidationStatus::NoSchema`] with a note saying so.

use urdr_security::access::Action;
use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::uri::{has_scheme, resolve_reference};
use urdr_xml_parse::{ParseOptions, TreeBuilder, parse_tree};
use urdr_xml_validate::xsd::{self, SchemaResolver, ValidationErrorKind};

use crate::available::join;
use crate::error::{EngineError, ErrorCode};
use crate::resources::Resources;

const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
const XS: &str = "http://www.w3.org/2001/XMLSchema";

/// How a [`Session::validate`](crate::Session::validate) check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationStatus {
    /// The document is valid against the schema.
    Valid,
    /// The document breaks the schema; the report lists how.
    Invalid,
    /// No schema was named or found, so nothing was checked; the
    /// report's note says why.
    NoSchema,
}

/// One way the document breaks its schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    /// The XSD constraint broken, such as `cvc-complex-type.2.4`; empty
    /// for what the validator cannot check yet.
    pub constraint: String,
    /// Where: the path of the element or attribute, with the position of
    /// each element among its siblings of the same name, such as
    /// `/letters[1]/letter[2]/@date`. Names in a namespace without a
    /// prefix are written `Q{uri}local`.
    pub path: String,
    /// What is wrong, for people.
    pub message: String,
}

/// The result of checking a document against its schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    pub status: ValidationStatus,
    /// The schema documents used, as paths such as `/archive/letters.xsd`.
    pub schemas: Vec<String>,
    /// Every problem found, in document order as the validator met them.
    pub issues: Vec<ValidationIssue>,
    /// Why nothing was checked, with [`ValidationStatus::NoSchema`].
    pub note: String,
}

impl ValidationReport {
    fn no_schema(note: impl Into<String>) -> Self {
        Self {
            status: ValidationStatus::NoSchema,
            schemas: Vec::new(),
            issues: Vec::new(),
            note: note.into(),
        }
    }
}

/// The locations a document names for its XSD schema, in the order
/// written: `xml-model` processing instructions before the document
/// element, then the document element's `xsi:` hints.
fn hints(doc: &NodeHandle) -> Vec<String> {
    let mut out = Vec::new();
    for child in doc.children() {
        match child.kind() {
            NodeKind::ProcessingInstruction => {
                if child.name().is_some_and(|n| n.local_name() == "xml-model")
                    && let Some(href) = xml_model_xsd(&child.string_value())
                {
                    out.push(href);
                }
            }
            NodeKind::Element => {
                for a in child.attributes() {
                    let Some(n) = a.name() else { continue };
                    if n.namespace() != Some(XSI) {
                        continue;
                    }
                    let value = a.string_value();
                    match n.local_name() {
                        "noNamespaceSchemaLocation" => out.push(value.trim().to_owned()),
                        // Pairs of namespace and location.
                        "schemaLocation" => {
                            let words: Vec<&str> = value.split_whitespace().collect();
                            out.extend(
                                words
                                    .chunks(2)
                                    .filter_map(|p| p.get(1).map(|s| (*s).to_owned())),
                            );
                        }
                        _ => {}
                    }
                }
                break;
            }
            _ => {}
        }
    }
    out.retain(|h| !h.is_empty());
    out
}

/// The `href` of an `xml-model` processing instruction that names an XSD
/// schema: `schematypens` is the XSD namespace, or is missing and `href`
/// ends in `.xsd`.
fn xml_model_xsd(data: &str) -> Option<String> {
    let mut href = None;
    let mut typens = None;
    // Pseudo-attributes: name="value" or name='value'.
    let mut rest = data;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim().to_owned();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let end = after[1..].find(quote)? + 1;
        let value = after[1..end].to_owned();
        match name.as_str() {
            "href" => href = Some(value),
            "schematypens" => typens = Some(value),
            _ => {}
        }
        rest = &after[end + 1..];
    }
    let href = href?;
    match typens.as_deref() {
        Some(XS) => Some(href),
        None if href.to_ascii_lowercase().ends_with(".xsd") => Some(href),
        _ => None,
    }
}

/// Where `location`, written in the document at `base` (a path such as
/// `/archive/letters/one.xml`), points: a path in this server, or `Err`
/// with the absolute URI of a resource elsewhere.
fn resolve(location: &str, base: &str) -> Result<String, String> {
    if has_scheme(location) {
        return Err(location.to_owned());
    }
    // Paths in the server resolve like URIs; the scheme is only there for
    // the resolution and is removed again.
    match resolve_reference(location, &format!("urdr:{base}")) {
        Some(r) => Ok(r.trim_start_matches("urdr:").to_owned()),
        None => Err(location.to_owned()),
    }
}

/// `/database/collection/name` as the database and the document's path in
/// it.
fn split(path: &str) -> Option<(&str, &str)> {
    let path = path.strip_prefix('/')?;
    let (database, rest) = path.split_once('/')?;
    (!database.is_empty() && !rest.is_empty()).then_some((database, rest))
}

/// Schema documents read from the databases, as `user` may read them.
struct Stored<'a> {
    resources: &'a Resources,
    user: &'a str,
    used: std::cell::RefCell<Vec<String>>,
}

impl Stored<'_> {
    /// The stored document at `path` (`/database/…`), as a tree whose base
    /// URI is that path.
    fn read(&self, path: &str) -> Result<NodeHandle, EngineError> {
        let Some((database, doc_path)) = split(path) else {
            return Err(EngineError::new(
                ErrorCode::RES0001,
                format!("{path} names no document"),
            ));
        };
        let doc = self.resources.document(self.user, database, doc_path)?;
        let mut builder = TreeBuilder::new().with_document_uri(Some(path));
        for e in doc.events() {
            builder
                .event(e)
                .map_err(|e| EngineError::new(ErrorCode::DOC0001, e.message().to_owned()))?;
        }
        let tree = builder
            .finish()
            .map_err(|e| EngineError::new(ErrorCode::DOC0001, e.message().to_owned()))?;
        self.used.borrow_mut().push(path.to_owned());
        Ok(tree.root_handle())
    }
}

impl SchemaResolver for Stored<'_> {
    fn resolve(
        &self,
        base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<NodeHandle>, String> {
        let (Some(base), Some(location)) = (base, location) else {
            return Ok(None);
        };
        let Ok(path) = resolve(location, base) else {
            // On the web: not fetched yet (SA-08), so the import adds
            // nothing, which the specification allows.
            return Ok(None);
        };
        match self.read(&path) {
            Ok(doc) => Ok(Some(doc)),
            Err(e) if e.code == ErrorCode::DOC0001 => Err(e.message),
            // Missing or not readable: not found, which is not an error
            // by itself.
            Err(_) => Ok(None),
        }
    }
}

/// Checks `data` as the document at `path` of `database` would be stored,
/// against `schema` (a path in the server such as `/archive/letters.xsd`,
/// or relative to the document) or, without one, the schema its location
/// hints name.
pub(crate) fn validate(
    resources: &Resources,
    user: &str,
    database: &str,
    path: &str,
    data: &[u8],
    schema: &str,
) -> Result<ValidationReport, EngineError> {
    // The document's place decides what relative hints mean, so the user
    // must be able to read there, as for a stored document.
    let (collection, _) = path
        .rsplit_once('/')
        .filter(|(c, n)| !c.is_empty() && !n.is_empty())
        .ok_or_else(|| {
            EngineError::new(
                ErrorCode::RES0003,
                format!("document path {path:?} names no collection"),
            )
        })?;
    resources.check(
        user,
        &Action::Read {
            database,
            collection,
        },
    )?;
    let base = join(database, path);
    let options = ParseOptions {
        base_uri: Some(&base),
        ..ParseOptions::default()
    };
    let tree = parse_tree(data, options).map_err(|e| {
        EngineError::new(
            ErrorCode::DOC0001,
            format!("{} (at byte {})", e.message(), e.offset()),
        )
    })?;
    let doc = tree.root_handle();

    let named: Vec<String> = if schema.is_empty() {
        hints(&doc)
    } else {
        vec![schema.to_owned()]
    };
    if named.is_empty() {
        return Ok(ValidationReport::no_schema(
            "the document names no schema: add xsi:noNamespaceSchemaLocation, \
             xsi:schemaLocation or an xml-model processing instruction",
        ));
    }
    let stored = Stored {
        resources,
        user,
        used: std::cell::RefCell::default(),
    };
    let mut roots = Vec::new();
    for location in &named {
        match resolve(location, &base) {
            Err(uri) => {
                return Ok(ValidationReport::no_schema(format!(
                    "the schema {uri} is on the web, and Urdr does not fetch schemas yet; \
                     store it in a database and point to it there"
                )));
            }
            Ok(p) => match stored.read(&p) {
                Ok(root) => roots.push(root),
                Err(e) if e.code == ErrorCode::RES0001 => {
                    return Ok(ValidationReport::no_schema(format!(
                        "the schema {p} is not stored"
                    )));
                }
                Err(e) => return Err(e),
            },
        }
    }
    let compiled = xsd::load_with(&roots, &stored).map_err(|e| {
        EngineError::new(
            ErrorCode::SCHM0001,
            format!("the schema {} is not usable: {e}", named.join(", ")),
        )
    })?;
    let schemas = stored.used.into_inner();
    let issues: Vec<ValidationIssue> = match xsd::validate(&compiled, &doc) {
        Ok(_) => Vec::new(),
        Err(errors) => errors
            .into_iter()
            .map(|e| ValidationIssue {
                constraint: match e.kind {
                    ValidationErrorKind::Invalid(c) => c.to_owned(),
                    ValidationErrorKind::Unsupported => String::new(),
                },
                path: e.path,
                message: match e.kind {
                    ValidationErrorKind::Invalid(_) => e.message,
                    ValidationErrorKind::Unsupported => {
                        format!("not checked: {}", e.message)
                    }
                },
            })
            .collect(),
    };
    Ok(ValidationReport {
        status: if issues.is_empty() {
            ValidationStatus::Valid
        } else {
            ValidationStatus::Invalid
        },
        schemas,
        issues,
        note: String::new(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn xml_model_names_xsd() {
        assert_eq!(
            xml_model_xsd(r#"href="a.xsd" type="application/xml""#).as_deref(),
            Some("a.xsd")
        );
        assert_eq!(
            xml_model_xsd(&format!(r#"href='s' schematypens="{XS}""#)).as_deref(),
            Some("s")
        );
        assert_eq!(
            xml_model_xsd(r#"href="tei.rng" schematypens="http://relaxng.org/ns/structure/1.0""#),
            None
        );
        assert_eq!(
            xml_model_xsd(r#"href="a.xsd" broken"#).as_deref(),
            Some("a.xsd")
        );
    }

    #[test]
    fn resolves_in_the_server() {
        assert_eq!(
            resolve("l.xsd", "/db/c/d.xml"),
            Ok("/db/c/l.xsd".to_owned())
        );
        assert_eq!(
            resolve("../s/l.xsd", "/db/c/d.xml"),
            Ok("/db/s/l.xsd".to_owned())
        );
        assert_eq!(
            resolve("/other/l.xsd", "/db/c/d.xml"),
            Ok("/other/l.xsd".to_owned())
        );
        assert_eq!(
            resolve("https://example.org/l.xsd", "/db/c/d.xml"),
            Err("https://example.org/l.xsd".to_owned())
        );
        assert_eq!(split("/db/c/l.xsd"), Some(("db", "c/l.xsd")));
        assert_eq!(split("/db"), None);
    }
}
