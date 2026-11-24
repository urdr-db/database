//! Checking a document against the schemas it names: the rules both the
//! server and Urðr Studio's offline check follow (decision
//! `offline-validation`).
//!
//! A document names its schemas with location hints: `xml-model`
//! processing instructions, `xsi:schemaLocation`,
//! `xsi:noNamespaceSchemaLocation` and the DOCTYPE. This module reads the
//! hints ([`all_hints`]), decides what to check in which order ([`plan`]),
//! which language a schema document is really in ([`language_of`]), and
//! turns each validator's errors into [`Issue`]s with paths in one form
//! ([`canonical`]). Finding and caching the schema documents is the
//! caller's: the server reads them from the database and its schema
//! sites, Studio from a project's files and the web.
//!
//! An everyday picture: this is the checklist a proofreader follows (which
//! style guides the manuscript names, which to apply first, how to write
//! up a mistake), kept in one place so two proofreaders in different
//! offices mark the same manuscript the same way.

use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::doctype::DocumentType;

use crate::{dtd, rng, schematron, xsd};

/// The XML Schema instance namespace, of `xsi:schemaLocation`.
pub const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
/// The XML Schema namespace.
pub const XS: &str = "http://www.w3.org/2001/XMLSchema";
/// The RELAX NG namespace.
pub const RNG: &str = "http://relaxng.org/ns/structure/1.0";
/// The ISO Schematron namespace.
pub const SCH: &str = "http://purl.oclc.org/dsdl/schematron";

/// The language of a schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaLanguage {
    /// XML Schema.
    Xsd,
    /// RELAX NG, in XML or compact syntax.
    RelaxNg,
    /// ISO Schematron, standalone or embedded in a RELAX NG grammar.
    Schematron,
    /// A document type definition.
    Dtd,
}

impl SchemaLanguage {
    /// A short name: `xsd`, `relax-ng`, `schematron` or `dtd`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            SchemaLanguage::Xsd => "xsd",
            SchemaLanguage::RelaxNg => "relax-ng",
            SchemaLanguage::Schematron => "schematron",
            SchemaLanguage::Dtd => "dtd",
        }
    }
}

/// How much an issue matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSeverity {
    /// The document breaks the schema.
    Error,
    /// Advice: a Schematron check with the role `warning`, `warn` or
    /// `nonfatal`. It does not make the document invalid.
    Warning,
    /// Information: a Schematron check with the role `info` or
    /// `information`. It does not make the document invalid.
    Info,
}

/// One way the document breaks its schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// The constraint broken: for XSD its name, such as
    /// `cvc-complex-type.2.4`, empty for what the validator cannot check
    /// yet; for Schematron the check's `id`, if it has one; empty for
    /// RELAX NG and DTD.
    pub constraint: String,
    /// Where: the path of the element or attribute, with the position of
    /// each element among its siblings of the same name, such as
    /// `/letters[1]/letter[2]/@date`. Names in a namespace without a
    /// prefix are written `Q{uri}local`. Every language gives paths in
    /// this form; empty for an error in a DTD's declarations.
    pub path: String,
    /// What is wrong, for people.
    pub message: String,
    /// The language of the schema that found it.
    pub language: SchemaLanguage,
    /// How much it matters.
    pub severity: IssueSeverity,
}

/// How a hint's schema is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Xsd,
    RelaxNg,
    /// RELAX NG compact syntax.
    Compact,
    Schematron,
    Dtd,
    /// Named by the request without a telling extension: the document
    /// element says.
    Detect,
    /// A language the server does not read.
    Unknown,
}

/// A schema a document names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub kind: Kind,
    /// Where, as written; empty for a DTD that is only an internal subset.
    pub location: String,
    /// The Schematron phase an `xml-model` processing instruction names.
    pub phase: Option<String>,
}

/// The pseudo-attributes of a processing instruction, such as those of
/// `xml-model`: `name="value"` or `name='value'`, until one does not read.
#[must_use]
pub fn pseudo_attributes(data: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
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
        out.push((name, after[1..end].to_owned()));
        rest = &after[end + 1..];
    }
    out
}

/// The kind of the schema at `href`, from an `xml-model`'s
/// `schematypens`, else its `type`, else its file name.
#[must_use]
pub fn kind_of(href: &str, typens: Option<&str>, mime: Option<&str>) -> Kind {
    let lower = href.to_ascii_lowercase();
    let lower = lower.split(['#', '?']).next().unwrap_or_default();
    match typens.map(str::trim) {
        Some(XS) => return Kind::Xsd,
        Some(RNG) if lower.ends_with(".rnc") => return Kind::Compact,
        Some(RNG) => return Kind::RelaxNg,
        Some(SCH) => return Kind::Schematron,
        Some(t) if !t.is_empty() => return Kind::Unknown,
        _ => {}
    }
    match mime.map(|m| m.trim().to_ascii_lowercase()).as_deref() {
        Some("application/xml-dtd") => return Kind::Dtd,
        Some("application/relax-ng-compact-syntax") => return Kind::Compact,
        _ => {}
    }
    if lower.ends_with(".xsd") {
        Kind::Xsd
    } else if lower.ends_with(".rng") {
        Kind::RelaxNg
    } else if lower.ends_with(".rnc") {
        Kind::Compact
    } else if lower.ends_with(".sch") {
        Kind::Schematron
    } else if lower.ends_with(".dtd") {
        Kind::Dtd
    } else {
        Kind::Unknown
    }
}

/// The schema an `xml-model` processing instruction names.
fn xml_model(data: &str) -> Option<Hint> {
    let attrs = pseudo_attributes(data);
    let get = |n: &str| attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
    let href = get("href")?.trim();
    if href.is_empty() {
        return None;
    }
    Some(Hint {
        kind: kind_of(href, get("schematypens"), get("type")),
        location: href.to_owned(),
        phase: get("phase")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned),
    })
}

/// Every schema a document names, in the order written: `xml-model`
/// processing instructions before the document element, then the
/// document element's `xsi:` hints, then the DOCTYPE's external subset,
/// or its internal subset when that declares elements.
#[must_use]
pub fn all_hints(doc: &NodeHandle, doctype: Option<&DocumentType>) -> Vec<Hint> {
    let mut out = Vec::new();
    let xsd = |location: &str| Hint {
        kind: Kind::Xsd,
        location: location.to_owned(),
        phase: None,
    };
    for child in doc.children() {
        match child.kind() {
            NodeKind::ProcessingInstruction => {
                if child.name().is_some_and(|n| n.local_name() == "xml-model")
                    && let Some(hint) = xml_model(&child.string_value())
                {
                    out.push(hint);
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
                        "noNamespaceSchemaLocation" if !value.trim().is_empty() => {
                            out.push(xsd(value.trim()));
                        }
                        // Pairs of namespace and location.
                        "schemaLocation" => {
                            let words: Vec<&str> = value.split_whitespace().collect();
                            out.extend(words.chunks(2).filter_map(|p| p.get(1).map(|s| xsd(s))));
                        }
                        _ => {}
                    }
                }
                break;
            }
            _ => {}
        }
    }
    if let Some(dt) = doctype {
        match dt.system_id.as_deref().map(str::trim) {
            Some(system) if !system.is_empty() => out.push(Hint {
                kind: Kind::Dtd,
                location: system.to_owned(),
                phase: None,
            }),
            // A DOCTYPE that only declares entities is no schema.
            _ if !dt.elements.is_empty() => out.push(Hint {
                kind: Kind::Dtd,
                location: String::new(),
                phase: None,
            }),
            _ => {}
        }
    }
    out
}

/// The XSD locations a document names, in the order written:
/// `xml-model` processing instructions before the document element, then
/// the document element's `xsi:` hints.
#[must_use]
pub fn xsd_hints(doc: &NodeHandle) -> Vec<String> {
    all_hints(doc, None)
        .into_iter()
        .filter(|h| h.kind == Kind::Xsd)
        .map(|h| h.location)
        .collect()
}

/// The hint for a schema a request names by `location`: its language
/// from its file name, or [`Kind::Detect`] when the name does not tell.
#[must_use]
pub fn named_schema(location: &str) -> Hint {
    let kind = match kind_of(location, None, None) {
        Kind::Unknown => Kind::Detect,
        k => k,
    };
    Hint {
        kind,
        location: location.to_owned(),
        phase: None,
    }
}

/// One step of a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Every XSD hint, compiled together as one schema.
    Xsd(Vec<String>),
    /// A RELAX NG grammar in XML syntax; `embedded` says whether to run
    /// the Schematron rules it carries too. They are not run when a
    /// Schematron hint names the same grammar, which runs them itself.
    RelaxNg {
        /// The location, as written.
        location: String,
        /// Whether to run the grammar's own Schematron rules.
        embedded: bool,
    },
    /// A RELAX NG grammar in compact syntax.
    Compact(String),
    /// Schematron rules, standalone or embedded in a grammar, in `phase`.
    Schematron {
        /// The location, as written.
        location: String,
        /// The phase an `xml-model` names.
        phase: Option<String>,
    },
    /// A DTD: the DOCTYPE's system identifier, empty for an internal
    /// subset alone, or one the request names.
    Dtd(String),
    /// A schema whose language its document element tells
    /// ([`language_of`]).
    Detect(String),
    /// A schema in a language Urdr does not read; the check notes it.
    Unknown(String),
}

/// What to check for the hints `named`, in order: the XSD hints together
/// first, then the others one by one as written. `resolve` turns a
/// location into the absolute form two hints for one schema share.
pub fn plan(named: &[Hint], resolve: impl Fn(&str) -> String) -> Vec<Step> {
    let mut out = Vec::new();
    let xsd: Vec<String> = named
        .iter()
        .filter(|h| h.kind == Kind::Xsd)
        .map(|h| h.location.clone())
        .collect();
    if !xsd.is_empty() {
        out.push(Step::Xsd(xsd));
    }
    let schematron_targets: Vec<String> = named
        .iter()
        .filter(|h| h.kind == Kind::Schematron)
        .map(|h| resolve(&h.location))
        .collect();
    for hint in named.iter().filter(|h| h.kind != Kind::Xsd) {
        let location = hint.location.clone();
        out.push(match hint.kind {
            Kind::Dtd => Step::Dtd(location),
            Kind::RelaxNg => {
                let embedded = !schematron_targets.contains(&resolve(&location));
                Step::RelaxNg { location, embedded }
            }
            Kind::Compact => Step::Compact(location),
            Kind::Schematron => Step::Schematron {
                location,
                phase: hint.phase.clone(),
            },
            Kind::Detect => Step::Detect(location),
            Kind::Unknown | Kind::Xsd => Step::Unknown(location),
        });
    }
    out
}

/// The language a schema document is really in, from its document
/// element: documents in the wild name an XSD with RELAX NG's
/// `schematypens` (TEI's examples do), so the schema's own element
/// decides. `None` for an element in none of the three namespaces.
#[must_use]
pub fn language_of(root: &NodeHandle) -> Option<SchemaLanguage> {
    match element_namespace(root).as_deref() {
        Some(XS) => Some(SchemaLanguage::Xsd),
        Some(RNG) => Some(SchemaLanguage::RelaxNg),
        Some(SCH) => Some(SchemaLanguage::Schematron),
        _ => None,
    }
}

/// The Schematron rules in the schema document `root`: a Schematron
/// schema, or the rules embedded in a RELAX NG grammar or an XSD's
/// annotations.
///
/// # Errors
/// As [`schematron::load`] and [`schematron::load_embedded`].
pub fn schematron_rules(
    root: &NodeHandle,
    compiler: &dyn crate::xpath::XPathCompiler,
    resolver: &dyn rng::Resolver,
) -> Result<schematron::Schema, schematron::SchemaError> {
    let element = root
        .children()
        .find(|c| c.kind() == NodeKind::Element)
        .unwrap_or_else(|| root.clone());
    if element.name().is_some_and(|n| n.namespace() == Some(SCH)) {
        schematron::load(&element, compiler, resolver)
    } else {
        schematron::load_embedded(&element, compiler, resolver)
    }
}

/// The issues an XML Schema check found.
#[must_use]
pub fn xsd_issues(errors: Vec<xsd::ValidationError>) -> Vec<Issue> {
    errors
        .into_iter()
        .map(|e| Issue {
            constraint: match e.kind {
                xsd::ValidationErrorKind::Invalid(c) => c.to_owned(),
                xsd::ValidationErrorKind::Unsupported => String::new(),
            },
            path: e.path,
            message: match e.kind {
                xsd::ValidationErrorKind::Invalid(_) => e.message,
                xsd::ValidationErrorKind::Unsupported => format!("not checked: {}", e.message),
            },
            language: SchemaLanguage::Xsd,
            severity: IssueSeverity::Error,
        })
        .collect()
}

/// The issues a RELAX NG check of `doc` found.
#[must_use]
pub fn rng_issues(doc: &NodeHandle, errors: Vec<rng::ValidationError>) -> Vec<Issue> {
    errors
        .into_iter()
        .map(|e| Issue {
            constraint: String::new(),
            path: canonical(doc, &e.path),
            message: e.message,
            language: SchemaLanguage::RelaxNg,
            severity: IssueSeverity::Error,
        })
        .collect()
}

/// The issues a Schematron report on `doc` holds.
#[must_use]
pub fn schematron_issues(doc: &NodeHandle, report: &schematron::Report) -> Vec<Issue> {
    report
        .messages()
        .map(|m| Issue {
            constraint: m.id.clone().unwrap_or_default(),
            path: canonical(doc, &m.location),
            message: m.text.clone(),
            language: SchemaLanguage::Schematron,
            severity: severity(m.role.as_deref()),
        })
        .collect()
}

/// The issues a DTD check of `node` found.
#[must_use]
pub fn dtd_issues(node: &NodeHandle, errors: Vec<dtd::DtdError>) -> Vec<Issue> {
    errors
        .into_iter()
        .map(|e| Issue {
            constraint: String::new(),
            path: if e.path.is_empty() {
                String::new()
            } else {
                canonical(node, &e.path)
            },
            message: e.message,
            language: SchemaLanguage::Dtd,
            severity: IssueSeverity::Error,
        })
        .collect()
}

/// The namespace of a schema document's element.
pub fn element_namespace(root: &NodeHandle) -> Option<String> {
    let element = match root.kind() {
        NodeKind::Document => root.children().find(|c| c.kind() == NodeKind::Element)?,
        _ => root.clone(),
    };
    element
        .name()
        .and_then(|n| n.namespace().map(str::to_owned))
}

/// Whether a RELAX NG grammar holds Schematron rules.
pub fn has_schematron(node: &NodeHandle) -> bool {
    node.children().any(|c| {
        c.kind() == NodeKind::Element
            && (c.name().is_some_and(|n| n.namespace() == Some(SCH)) || has_schematron(&c))
    })
}

/// The severity of a Schematron message with `role` (decision
/// `schematron-validity`).
pub fn severity(role: Option<&str>) -> IssueSeverity {
    match role.map(|r| r.trim().to_ascii_lowercase()).as_deref() {
        Some("warning" | "warn" | "nonfatal") => IssueSeverity::Warning,
        Some("info" | "information") => IssueSeverity::Info,
        _ => IssueSeverity::Error,
    }
}

/// `path`, as a validator wrote it, in the form XSD paths have:
/// `prefix:local` or `Q{uri}local` (for a name in a default namespace) or
/// `local`, with every element's position. Validators write names
/// differently (RELAX NG and DTD as in the text, Schematron always as
/// `Q{uri}local`), so the node is found first. A path that does not lead
/// to a node is kept as written.
pub fn canonical(doc: &NodeHandle, path: &str) -> String {
    node_at(doc, path).map_or_else(|| path.to_owned(), |n| node_path(&n))
}

/// The steps of a path, split at slashes outside `Q{…}`.
fn steps(path: &str) -> Option<Vec<&str>> {
    let rest = path.strip_prefix('/')?;
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in rest.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            '/' if depth == 0 => {
                out.push(&rest[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&rest[start..]);
    out.retain(|s| !s.is_empty());
    Some(out)
}

/// Whether `node`'s name is the step's `name`: `Q{uri}local`,
/// `prefix:local` or `local` (no prefix).
fn named(node: &NodeHandle, name: &str) -> bool {
    let Some(q) = node.name() else { return false };
    if let Some(rest) = name.strip_prefix("Q{")
        && let Some((ns, local)) = rest.split_once('}')
    {
        return q.namespace().unwrap_or("") == ns && q.local_name() == local;
    }
    match name.split_once(':') {
        Some((prefix, local)) => q.prefix() == Some(prefix) && q.local_name() == local,
        None => q.prefix().is_none_or(str::is_empty) && q.local_name() == name,
    }
}

fn node_at(doc: &NodeHandle, path: &str) -> Option<NodeHandle> {
    let mut cur = doc.clone();
    let steps = steps(path)?;
    let last = steps.len().checked_sub(1)?;
    for (i, step) in steps.into_iter().enumerate() {
        if let Some(name) = step.strip_prefix('@') {
            if i != last {
                return None;
            }
            return cur.attributes().find(|a| named(a, name));
        }
        let (name, position) = match step.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
            Some((name, n)) => (name, n.parse::<usize>().ok()?),
            None => (step, 1),
        };
        let next = cur
            .children()
            .filter(|c| c.kind() == NodeKind::Element && named(c, name))
            .nth(position.checked_sub(1)?)?;
        cur = next;
    }
    Some(cur)
}

/// The path of a node as XSD writes it: `/a[1]/b[2]/@c`.
fn node_path(node: &NodeHandle) -> String {
    let show = |n: &NodeHandle| n.name().map(|q| q.to_string()).unwrap_or_default();
    let mut steps = Vec::new();
    let mut n = Some(node.clone());
    while let Some(cur) = n {
        match cur.kind() {
            NodeKind::Element => {
                let name = cur.name();
                let position = cur.parent().map_or(1, |p| {
                    p.children()
                        .take_while(|c| *c != cur)
                        .filter(|c| c.kind() == NodeKind::Element && c.name() == name)
                        .count()
                        + 1
                });
                steps.push(format!("{}[{position}]", show(&cur)));
            }
            NodeKind::Attribute => steps.push(format!("@{}", show(&cur))),
            _ => {}
        }
        n = cur.parent();
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use urdr_xml_parse::{ParseOptions, parse_tree};

    #[test]
    fn xml_model_names_the_language() {
        let kind = |data: &str| xml_model(data).map(|h| (h.kind, h.location));
        assert_eq!(
            kind(r#"href="a.xsd" type="application/xml""#),
            Some((Kind::Xsd, "a.xsd".to_owned()))
        );
        assert_eq!(
            kind(&format!(r#"href='s' schematypens="{XS}""#)),
            Some((Kind::Xsd, "s".to_owned()))
        );
        assert_eq!(
            kind(&format!(r#"href="tei.rng" schematypens="{RNG}""#)).map(|k| k.0),
            Some(Kind::RelaxNg)
        );
        assert_eq!(
            kind(&format!(r#"href="tei.rnc" schematypens="{RNG}""#)).map(|k| k.0),
            Some(Kind::Compact)
        );
        assert_eq!(
            kind(&format!(r#"href="tei.rng" schematypens="{SCH}""#)).map(|k| k.0),
            Some(Kind::Schematron)
        );
        assert_eq!(
            kind(r#"href="x" type="application/xml-dtd""#).map(|k| k.0),
            Some(Kind::Dtd)
        );
        assert_eq!(kind(r#"href="r.sch""#).map(|k| k.0), Some(Kind::Schematron));
        assert_eq!(
            kind(r#"href="x.nvdl" schematypens="http://purl.oclc.org/dsdl/nvdl/ns/structure/1.0""#)
                .map(|k| k.0),
            Some(Kind::Unknown)
        );
        assert_eq!(kind(r#"href="a.xsd" broken"#).map(|k| k.0), Some(Kind::Xsd));
        assert_eq!(
            xml_model(r#"href="r.sch" phase="quick""#)
                .unwrap()
                .phase
                .as_deref(),
            Some("quick")
        );
    }

    #[test]
    fn paths_take_the_form_xsd_gives_them() {
        let tree = parse_tree(
            br#"<TEI xmlns="urn:t" xmlns:p="urn:p"><text/><p:x a="1"/><text n="2"/></TEI>"#,
            ParseOptions::default(),
        )
        .unwrap();
        let doc = tree.root_handle();
        // RELAX NG: names as written, no position on the root.
        assert_eq!(
            canonical(&doc, "/TEI/text[2]/@n"),
            "/Q{urn:t}TEI[1]/Q{urn:t}text[2]/@n"
        );
        assert_eq!(canonical(&doc, "/TEI/p:x[1]"), "/Q{urn:t}TEI[1]/p:x[1]");
        // Schematron: expanded names everywhere.
        assert_eq!(
            canonical(&doc, "/Q{urn:t}TEI[1]/Q{urn:p}x[1]/@Q{}a"),
            "/Q{urn:t}TEI[1]/p:x[1]/@a"
        );
        // Nothing there: kept.
        assert_eq!(canonical(&doc, "/TEI/body[1]"), "/TEI/body[1]");
        assert_eq!(canonical(&doc, "/"), "/");
    }
}
