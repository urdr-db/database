//! A document's schema as an outline (work package ST-11 part 2, decision
//! `describe-schema`): for each element name, the children, attributes
//! and values the schema allows, for an editor to suggest. The
//! `DescribeSchema` request.
//!
//! The schema is found as [`crate::validation`] finds it, through the
//! same [`Sources`]: named by the request, or by the document's location
//! hints, stored in the server or downloaded from a site the
//! administrator lists. XML Schema and RELAX NG in XML syntax are read.

use urdr_security::access::Action;
use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::outline::Outline;
use urdr_xml_validate::{rng, xsd};

use crate::available::join;
use crate::error::{EngineError, ErrorCode};
use crate::schemas::{Sources, UriSources, resolve};
use crate::validation::hints;

const XS: &str = "http://www.w3.org/2001/XMLSchema";
const RNG: &str = "http://relaxng.org/ns/structure/1.0";

/// What [`Session::describe_schema`](crate::Session::describe_schema) found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaDescription {
    /// Whether a schema was named and found; when not, `note` says why
    /// and the outline is empty.
    pub found: bool,
    /// The schema documents read, as paths such as `/archive/letters.xsd`
    /// or the addresses of web copies.
    pub schemas: Vec<String>,
    pub outline: Outline,
    pub note: String,
    /// Plain `http:` schemas that were not downloaded, as for
    /// [`ValidationReport::http_schemas`](crate::ValidationReport::http_schemas).
    pub http_schemas: Vec<String>,
}

impl SchemaDescription {
    fn none(note: impl Into<String>) -> Self {
        Self {
            found: false,
            schemas: Vec::new(),
            outline: Outline::default(),
            note: note.into(),
            http_schemas: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Xsd,
    RelaxNg,
    /// RELAX NG compact syntax, which this request does not read yet.
    Compact,
}

/// The language of the schema at `href`, from its `schematypens` or else
/// its file name.
fn language(href: &str, typens: Option<&str>) -> Option<Language> {
    let lower = href.to_ascii_lowercase();
    match typens {
        Some(XS) => Some(Language::Xsd),
        Some(RNG) if lower.ends_with(".rnc") => Some(Language::Compact),
        Some(RNG) => Some(Language::RelaxNg),
        Some(_) => None,
        None if lower.ends_with(".xsd") => Some(Language::Xsd),
        None if lower.ends_with(".rng") => Some(Language::RelaxNg),
        None if lower.ends_with(".rnc") => Some(Language::Compact),
        None => None,
    }
}

/// The RELAX NG schemas `xml-model` processing instructions name.
fn relax_ng_hints(doc: &NodeHandle) -> Vec<(Language, String)> {
    let mut out = Vec::new();
    for child in doc.children() {
        match child.kind() {
            NodeKind::ProcessingInstruction
                if child.name().is_some_and(|n| n.local_name() == "xml-model") =>
            {
                let (href, typens) = pseudo_attributes(&child.string_value());
                if let Some(href) = href
                    && let Some(lang @ (Language::RelaxNg | Language::Compact)) =
                        language(&href, typens.as_deref())
                {
                    out.push((lang, href));
                }
            }
            NodeKind::Element => break,
            _ => {}
        }
    }
    out
}

/// `href` and `schematypens` of an `xml-model` processing instruction.
fn pseudo_attributes(data: &str) -> (Option<String>, Option<String>) {
    let mut href = None;
    let mut typens = None;
    let mut rest = data;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim().to_owned();
        let after = rest[eq + 1..].trim_start();
        let Some(quote) = after.chars().next().filter(|q| *q == '"' || *q == '\'') else {
            break;
        };
        let Some(end) = after[1..].find(quote).map(|e| e + 1) else {
            break;
        };
        let value = after[1..end].to_owned();
        match name.as_str() {
            "href" => href = Some(value),
            "schematypens" => typens = Some(value),
            _ => {}
        }
        rest = &after[end + 1..];
    }
    (href, typens)
}

/// Describes the schema of `data`, the document at `path` of `database`
/// as it would be stored: `schema` (a path in the server, relative to the
/// document, or an `https:` address) or, without one, the schema its
/// location hints name. XSD hints come first, as for `Validate`.
pub(crate) fn describe(
    sources: Sources<'_>,
    database: &str,
    path: &str,
    data: &[u8],
    schema: &str,
) -> Result<SchemaDescription, EngineError> {
    let (collection, _) = path
        .rsplit_once('/')
        .filter(|(c, n)| !c.is_empty() && !n.is_empty())
        .ok_or_else(|| {
            EngineError::new(
                ErrorCode::RES0003,
                format!("document path {path:?} names no collection"),
            )
        })?;
    sources.resources.check(
        sources.user,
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

    let named: Vec<(Language, String)> = if schema.is_empty() {
        let xsd_hints: Vec<(Language, String)> = hints(&doc)
            .into_iter()
            .map(|h| (Language::Xsd, h))
            .collect();
        if xsd_hints.is_empty() {
            relax_ng_hints(&doc).into_iter().take(1).collect()
        } else {
            xsd_hints
        }
    } else {
        vec![(
            language(schema, None).unwrap_or(Language::Xsd),
            schema.to_owned(),
        )]
    };
    let Some(&(lang, _)) = named.first() else {
        return Ok(SchemaDescription::none(
            "the document names no schema: add xsi:noNamespaceSchemaLocation, \
             xsi:schemaLocation or an xml-model processing instruction",
        ));
    };
    if lang == Language::Compact {
        return Ok(SchemaDescription::none(
            "the schema is in RELAX NG compact syntax; name its XML form (.rng) to get suggestions",
        ));
    }
    let described = (|| -> Result<SchemaDescription, EngineError> {
        let rng_sources = UriSources(&sources);
        let mut roots = Vec::new();
        if lang == Language::RelaxNg {
            let location = &named[0].1;
            match rng_sources.root(location, &base)? {
                Some(root) => roots.push(root),
                None => {
                    return Ok(SchemaDescription::none(format!(
                        "the schema {location} is not stored"
                    )));
                }
            }
        }
        for (_, location) in named.iter().filter(|_| lang == Language::Xsd) {
            match resolve(location, &base) {
                Err(uri) => roots.push(sources.web(&uri)?),
                Ok(p) => match sources.stored(&p) {
                    Ok(root) => roots.push(root),
                    Err(e) if e.code == ErrorCode::RES0001 => {
                        return Ok(SchemaDescription::none(format!(
                            "the schema {p} is not stored"
                        )));
                    }
                    Err(e) => return Err(e),
                },
            }
        }
        let names = named
            .iter()
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let unusable = |message: String| {
            sources.failure.take().unwrap_or_else(|| {
                EngineError::new(
                    ErrorCode::SCHM0001,
                    format!("the schema {names} is not usable: {message}"),
                )
            })
        };
        let outline = match lang {
            Language::Xsd => xsd::load_with(&roots, &sources)
                .map_err(|e| unusable(e.to_string()))?
                .outline(),
            _ => {
                let root = roots
                    .first()
                    .ok_or_else(|| unusable("no schema".to_owned()))?;
                rng::load_with(root, &rng_sources)
                    .map_err(|e| unusable(e.to_string()))?
                    .outline()
            }
        };
        if let Some(e) = sources.failure.take() {
            return Err(e);
        }
        Ok(SchemaDescription {
            found: true,
            schemas: sources.used.take(),
            outline,
            note: String::new(),
            http_schemas: Vec::new(),
        })
    })();
    let needed = sources.needs_http.take();
    match described {
        // Stopped at a plain http: schema the user has not agreed to.
        _ if !needed.is_empty() => Ok(SchemaDescription {
            http_schemas: needed.clone(),
            ..SchemaDescription::none(format!(
                "the schema {} is on plain http: and was not downloaded; \
                 it is downloaded once you agree to plain http",
                needed.join(", ")
            ))
        }),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_from_xml_model() {
        assert_eq!(language("tei_all.rng", Some(RNG)), Some(Language::RelaxNg));
        assert_eq!(language("tei_all.rnc", Some(RNG)), Some(Language::Compact));
        assert_eq!(language("x", Some(XS)), Some(Language::Xsd));
        assert_eq!(language("a.rng", None), Some(Language::RelaxNg));
        assert_eq!(language("a.sch", None), None);
        assert_eq!(
            pseudo_attributes(
                r#"href="t.rng" type="application/xml" schematypens="http://relaxng.org/ns/structure/1.0""#
            ),
            (Some("t.rng".to_owned()), Some(RNG.to_owned()))
        );
    }
}
