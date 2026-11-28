//! A document's schema as an outline, in the browser: for each element
//! name, the children, attributes and values the schema allows, for an
//! editor to suggest. The offline counterpart of the server's
//! `DescribeSchema` request (decision `describe-schema`), so that Urðr
//! Studio can suggest from a schema for a project file or in the offline
//! app, as it does for a stored document.
//!
//! The schemas are found as [`crate::validate`] finds them, from the same
//! hints, and read through the same conversation: the caller passes every
//! schema text it has ([`Request::files`]); the answer lists the addresses
//! still needed ([`OutlineReport::needed`]); the caller fetches those and
//! asks again.
//!
//! XSD hints come first, as for `DescribeSchema`; without one, the first
//! RELAX NG schema an `xml-model` processing instruction names, in XML or
//! compact syntax. Schematron and DTDs give no outline.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::json;
use urdr_xml_parse::{ParseOptions, parse_document};
use urdr_xml_validate::check::{Hint, Kind, all_hints, language_of, named_schema};
use urdr_xml_validate::outline::Outline;
use urdr_xml_validate::{rng, xsd};

use crate::{Failure, Files, Request, absolute};

/// What [`outline`] found, in the shape of the TypeScript client's
/// `SchemaOutline` plus `needed`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutlineReport {
    /// Whether a schema was named and read; when not, `note` says why and
    /// the outline is empty.
    pub found: bool,
    /// The schema documents read, by absolute URI.
    pub schemas: Vec<String>,
    pub outline: Outline,
    /// Why there is no outline, for people.
    pub note: String,
    /// Absolute URIs needed and not given. While any are listed, `found`
    /// is false and the caller asks again once it has fetched them.
    pub needed: Vec<String>,
}

impl OutlineReport {
    fn none(note: impl Into<String>) -> Self {
        Self {
            note: note.into(),
            ..Self::default()
        }
    }
}

thread_local! {
    /// The last report made, by a print of the request: a large grammar
    /// such as `tei_all.rng` is outlined once while its texts stay the
    /// same.
    static KEPT: RefCell<Option<(u64, OutlineReport)>> = const { RefCell::new(None) };
}

/// A print of what the outline depends on: the hints and every text.
fn print(hints: &[Hint], request: &Request) -> u64 {
    let mut h = DefaultHasher::new();
    request.base.hash(&mut h);
    for hint in hints {
        hint.location.hash(&mut h);
        format!("{:?}", hint.kind).hash(&mut h);
    }
    let mut files: Vec<_> = request.files.iter().collect();
    files.sort();
    files.hash(&mut h);
    h.finish()
}

/// The outline of the schema a document names, or of `request.schema`
/// when it names one.
///
/// # Errors
/// [`Failure`] with `DOC0001` when the document is not well-formed.
pub fn outline(request: &Request) -> Result<OutlineReport, Failure> {
    let options = ParseOptions {
        base_uri: Some(&request.base),
        ..ParseOptions::default()
    };
    let (tree, doctype) =
        parse_document(request.document.as_bytes(), options).map_err(|e| Failure {
            code: "DOC0001",
            message: format!("{} (at byte {})", e.message(), e.offset()),
        })?;
    let hints: Vec<Hint> = if request.schema.is_empty() {
        let all = all_hints(&tree.root_handle(), doctype.as_ref());
        let xsd: Vec<Hint> = all
            .iter()
            .filter(|h| h.kind == Kind::Xsd)
            .cloned()
            .collect();
        if xsd.is_empty() {
            all.into_iter()
                .filter(|h| matches!(h.kind, Kind::RelaxNg | Kind::Compact))
                .take(1)
                .collect()
        } else {
            xsd
        }
    } else {
        vec![named_schema(&request.schema)]
    };
    if hints.is_empty() {
        return Ok(OutlineReport::none(
            "the document names no XSD or RELAX NG schema: add xsi:noNamespaceSchemaLocation, \
             xsi:schemaLocation or an xml-model processing instruction",
        ));
    }
    let key = print(&hints, request);
    if let Some(kept) = KEPT.with(|k| {
        k.borrow()
            .as_ref()
            .filter(|(p, _)| *p == key)
            .map(|(_, r)| r.clone())
    }) {
        return Ok(kept);
    }
    let report = make(&hints, request);
    KEPT.with(|k| *k.borrow_mut() = Some((key, report.clone())));
    Ok(report)
}

fn make(hints: &[Hint], request: &Request) -> OutlineReport {
    let files = Files {
        texts: &request.files,
        used: RefCell::default(),
        needed: RefCell::default(),
    };
    let base = request.base.as_str();
    let uris: Vec<String> = hints.iter().map(|h| absolute(&h.location, base)).collect();
    let result = read(hints, &uris, &files);
    let needed = files.needed.into_inner();
    let schemas = files.used.into_inner();
    match result {
        // A schema that includes one not read yet fails to load: ask for
        // it rather than report the failure.
        _ if !needed.is_empty() => OutlineReport {
            needed,
            ..OutlineReport::default()
        },
        Ok(Some(outline)) => OutlineReport {
            found: true,
            schemas,
            outline,
            ..OutlineReport::default()
        },
        Ok(None) => OutlineReport::none(format!(
            "the schema {} gives no outline: only XSD and RELAX NG do",
            uris.join(", ")
        )),
        Err(e) => OutlineReport::none(format!("the schema {} is not usable: {e}", uris.join(", "))),
    }
}

/// The outline of the schemas at `uris`; `None` when one is missing (it is
/// then listed as needed) or is in a language that gives none.
fn read(hints: &[Hint], uris: &[String], files: &Files<'_>) -> Result<Option<Outline>, String> {
    let first = &uris[0];
    let mut kind = hints[0].kind;
    if kind == Kind::Detect {
        if first.to_ascii_lowercase().ends_with(".rnc") {
            kind = Kind::Compact;
        } else {
            let Some(root) = files.document(first)? else {
                return Ok(None);
            };
            kind = match language_of(&root) {
                Some(urdr_xml_validate::check::SchemaLanguage::Xsd) => Kind::Xsd,
                Some(urdr_xml_validate::check::SchemaLanguage::RelaxNg) => Kind::RelaxNg,
                _ => return Ok(None),
            };
        }
    }
    match kind {
        Kind::Xsd => {
            let mut roots = Vec::new();
            for uri in uris {
                match files.document(uri)? {
                    Some(r) => roots.push(r),
                    None => return Ok(None),
                }
            }
            xsd::load_with(&roots, files)
                .map(|s| Some(s.outline()))
                .map_err(|e| e.to_string())
        }
        Kind::RelaxNg => match files.document(first)? {
            Some(root) => rng::load_with(&root, files)
                .map(|s| Some(s.outline()))
                .map_err(|e| e.to_string()),
            None => Ok(None),
        },
        Kind::Compact => match files.text(first) {
            Some(text) => rng::load_compact(text, Some(first), files)
                .map(|s| Some(s.outline()))
                .map_err(|e| e.to_string()),
            None => Ok(None),
        },
        _ => Ok(None),
    }
}

/// A report or failure as JSON: `{"found", "schemas", "elements", "note",
/// "needed"}`, elements as the TypeScript client's `OutlineElement`, or
/// `{"error": {"code", "message"}}`.
#[must_use]
pub fn outline_to_json(result: &Result<OutlineReport, Failure>) -> String {
    let value = match result {
        Ok(r) => json!({
            "found": r.found,
            "schemas": r.schemas,
            "elements": r.outline.elements.iter().map(|e| json!({
                "namespace": e.name.0,
                "local": e.name.1,
                "top": e.top,
                "children": e.children.iter().map(|c| json!([c.0, c.1])).collect::<Vec<_>>(),
                "anyChildren": e.any_children,
                "text": e.text,
                "textValues": e.text_values,
                "attributes": e.attributes.iter().map(|a| json!({
                    "namespace": a.name.0,
                    "local": a.name.1,
                    "required": a.required,
                    "values": a.values,
                })).collect::<Vec<_>>(),
                "anyAttributes": e.any_attributes,
            })).collect::<Vec<_>>(),
            "note": r.note,
            "needed": r.needed,
        }),
        Err(f) => json!({ "error": { "code": f.code, "message": f.message } }),
    };
    value.to_string()
}
