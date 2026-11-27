//! `validate:rng`, `validate:schematron` and their `-report` forms
//! (SA-13, decision `validation-functions`): RELAX NG and Schematron
//! validation from a query.
//!
//! The schema is given as a node: a RELAX NG grammar in XML syntax, or with
//! option `syntax` set to `compact` a string in compact syntax; an ISO
//! Schematron `sch:schema`, or a RELAX NG grammar whose embedded Schematron
//! rules run (as TEI's `tei_all.rng` carries them). Schemas given by name
//! or URI come with stored schemas (SA-08). Loaded schemas are kept in a
//! small cache, keyed by the schema node or text, so a query that checks
//! many documents against one schema reads it once.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};

use urdr_xdm::{AtomicType, AtomicValue, Item, NodeHandle, NodeKind, SentNode, XdmMap};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::rng::{self, NoResources};
use urdr_xml_validate::schematron;
use urdr_xq_functions::VALIDATE_NAMESPACE;
use urdr_xq_plan::Span;

use crate::DynamicError;
use crate::SchemaXPath;
use crate::eval::{Cx, R, atomize_all};

/// How many loaded schemas the cache keeps.
const CACHED: usize = 16;

/// What a schema was given as, to find it in the cache. Every thread
/// reads the cache, so a node is in the form that crosses threads.
#[derive(Clone, PartialEq, Eq)]
enum Key {
    Rng(SentNode),
    Rnc(String),
    Schematron(SentNode),
}

enum Loaded {
    Rng(Arc<rng::Schema>),
    Schematron(Arc<schematron::Schema>),
}

impl Clone for Loaded {
    fn clone(&self) -> Self {
        match self {
            Loaded::Rng(s) => Loaded::Rng(Arc::clone(s)),
            Loaded::Schematron(s) => Loaded::Schematron(Arc::clone(s)),
        }
    }
}

fn cache() -> &'static Mutex<VecDeque<(Key, Loaded)>> {
    static CACHE: OnceLock<Mutex<VecDeque<(Key, Loaded)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// The schema for `key`, loaded by `load` unless the cache has it.
fn cached(key: Key, load: impl FnOnce() -> R<Loaded>) -> R<Loaded> {
    {
        let c = cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, s)) = c.iter().find(|(k, _)| *k == key) {
            return Ok(s.clone());
        }
    }
    let loaded = load()?;
    let mut c = cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if c.len() >= CACHED {
        c.pop_front();
    }
    c.push_back((key, loaded.clone()));
    Ok(loaded)
}

fn type_error(message: impl Into<String>, span: Span) -> DynamicError {
    DynamicError::w3c("XPTY0004", message, span)
}

/// `urdr:VALS0001`: the schema is not correct.
fn schema_error(message: impl Into<String>, span: Span) -> DynamicError {
    DynamicError::urdr("VALS0001", message, span)
}

/// Runs one of the `validate` functions.
pub(crate) fn call(local: &str, args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let _ = cx;
    let report = local.ends_with("-report");
    let doc = document(&args[0], span)?;
    let options = options(args, 2, span)?;
    match local {
        "rng" | "rng-report" => {
            let schema = rng_schema(&args[1], options.as_ref(), span)?;
            let errors = match rng::validate(&schema, &doc) {
                Ok(()) => Vec::new(),
                Err(e) => e,
            };
            if report {
                let mut xml = format!(
                    "<validate:report xmlns:validate=\"{VALIDATE_NAMESPACE}\" valid=\"{}\">",
                    errors.is_empty()
                );
                for e in &errors {
                    let _ = write!(
                        xml,
                        "<validate:error path=\"{}\">{}</validate:error>",
                        esc(&e.path),
                        esc(&e.message)
                    );
                }
                xml.push_str("</validate:report>");
                element(&xml, span)
            } else {
                Ok(vec![Item::Atomic(AtomicValue::boolean(errors.is_empty()))])
            }
        }
        "schematron" | "schematron-report" => {
            let schema = schematron_schema(&args[1], span)?;
            let phase = string_option(options.as_ref(), "phase", span)?;
            let result = schematron::validate(&schema, &doc, &schematron::Options { phase })
                .map_err(|e| DynamicError::urdr("VALS0002", e.to_string(), span))?;
            if report {
                element(&result.to_svrl(), span)
            } else {
                Ok(vec![Item::Atomic(AtomicValue::boolean(result.is_valid()))])
            }
        }
        _ => Err(DynamicError::urdr(
            "NIMP0001",
            format!("validate:{local} is not implemented"),
            span,
        )),
    }
}

/// The document or element to validate.
fn document(arg: &[Item], span: Span) -> R<NodeHandle> {
    match arg {
        [Item::Node(n)] if matches!(n.kind(), NodeKind::Document | NodeKind::Element) => {
            Ok(n.clone())
        }
        _ => Err(type_error(
            "the first argument must be one document or element node",
            span,
        )),
    }
}

fn options(args: &[Vec<Item>], at: usize, span: Span) -> R<Option<XdmMap>> {
    match args.get(at).map(Vec::as_slice) {
        None => Ok(None),
        Some([Item::Map(m)]) => Ok(Some(m.clone())),
        Some(_) => Err(type_error("the options must be one map", span)),
    }
}

/// Option `key` as a string, if present.
fn string_option(options: Option<&XdmMap>, key: &str, span: Span) -> R<Option<String>> {
    let Some(value) = options.and_then(|m| m.get(&AtomicValue::string(key))) else {
        return Ok(None);
    };
    let atoms = atomize_all(Box::new(value.iter().cloned().map(Ok)), span)?;
    match atoms.as_slice() {
        [a] if [
            AtomicType::String,
            AtomicType::UntypedAtomic,
            AtomicType::AnyUri,
        ]
        .iter()
        .any(|t| a.type_annotation().is_subtype_of(*t)) =>
        {
            Ok(a.as_str().map(str::to_owned))
        }
        _ => Err(type_error(format!("option '{key}' must be a string"), span)),
    }
}

/// The text of a string argument, if it is one.
fn string_arg(arg: &[Item], span: Span) -> R<Option<String>> {
    if let [Item::Node(_)] = arg {
        return Ok(None);
    }
    let atoms = atomize_all(Box::new(arg.iter().cloned().map(Ok)), span)?;
    match atoms.as_slice() {
        [a] => Ok(a.as_str().map(str::to_owned)),
        _ => Err(type_error("the schema must be one node or string", span)),
    }
}

fn rng_schema(arg: &[Item], options: Option<&XdmMap>, span: Span) -> R<Arc<rng::Schema>> {
    let compact = match string_option(options, "syntax", span)?.as_deref() {
        None | Some("xml") => false,
        Some("compact") => true,
        Some(other) => {
            return Err(DynamicError::w3c(
                "FORG0001",
                format!("option 'syntax' must be 'xml' or 'compact', not '{other}'"),
                span,
            ));
        }
    };
    let loaded = if compact {
        let text = string_arg(arg, span)?
            .ok_or_else(|| type_error("a compact syntax schema is given as a string", span))?;
        cached(Key::Rnc(text.clone()), || {
            rng::load_compact(&text, None, &NoResources)
                .map(|s| Loaded::Rng(Arc::new(s)))
                .map_err(|e| schema_error(e.to_string(), span))
        })?
    } else {
        let node = schema_node(arg, span)?;
        cached(Key::Rng(node.to_sent()), || {
            rng::load(&node)
                .map(|s| Loaded::Rng(Arc::new(s)))
                .map_err(|e| schema_error(e.to_string(), span))
        })?
    };
    match loaded {
        Loaded::Rng(s) => Ok(s),
        Loaded::Schematron(_) => Err(schema_error("not a RELAX NG schema", span)),
    }
}

fn schematron_schema(arg: &[Item], span: Span) -> R<Arc<schematron::Schema>> {
    let node = schema_node(arg, span)?;
    let loaded = cached(Key::Schematron(node.to_sent()), || {
        let root = match node.kind() {
            NodeKind::Document => node
                .children()
                .find(|c| c.kind() == NodeKind::Element)
                .ok_or_else(|| schema_error("the schema document has no element", span))?,
            _ => node.clone(),
        };
        let is_rng = root
            .name()
            .is_some_and(|n| n.namespace() == Some("http://relaxng.org/ns/structure/1.0"));
        let loaded = if is_rng {
            schematron::load_embedded(&root, &SchemaXPath, &NoResources)
        } else {
            schematron::load(&root, &SchemaXPath, &NoResources)
        };
        loaded
            .map(|s| Loaded::Schematron(Arc::new(s)))
            .map_err(|e| schema_error(e.to_string(), span))
    })?;
    match loaded {
        Loaded::Schematron(s) => Ok(s),
        Loaded::Rng(_) => Err(schema_error("not a Schematron schema", span)),
    }
}

fn schema_node(arg: &[Item], span: Span) -> R<NodeHandle> {
    match arg {
        [Item::Node(n)] if matches!(n.kind(), NodeKind::Document | NodeKind::Element) => {
            Ok(n.clone())
        }
        _ => Err(DynamicError::urdr(
            "NIMP0001",
            "schemas are given as document or element nodes; names and URIs come with stored schemas",
            span,
        )),
    }
}

/// The element a report is, read from its text.
fn element(xml: &str, span: Span) -> R<Vec<Item>> {
    let tree = parse_tree(xml.as_bytes(), ParseOptions::default())
        .map_err(|e| DynamicError::urdr("VALS0002", format!("report: {e}"), span))?;
    let root = tree.root_handle();
    let el = root.children().find(|c| c.kind() == NodeKind::Element);
    let el = el.unwrap_or(root);
    Ok(vec![Item::Node(el)])
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
    }
    o
}
