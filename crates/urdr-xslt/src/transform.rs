//! Running a stylesheet: the module [`crate::generate`] makes is analyzed,
//! planned and evaluated on the shared engine (work package X-02).

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{Item, Sequence};
use urdr_xq_analyze::{NoModules, StaticContext};
use urdr_xq_exec::{AvailableDocuments, DynamicContext, Interrupt, VarName, evaluate_to_sequence};
use urdr_xq_plan::LowerOptions;
use urdr_xq_syntax::{Language, Version};

use crate::compile::Stylesheet;
use crate::error::{Result, XsltError};
use crate::generate::{Entry, GEN_NS, QName, RESULT_DOCUMENT_KEY, generate};

/// How to run a transformation.
#[derive(Debug, Default)]
pub struct TransformOptions {
    /// Where to start; `None` calls `xsl:initial-template` if the
    /// stylesheet has one and applies the default mode otherwise.
    pub entry: Option<Entry>,
    /// The global context item, usually the source document.
    pub context_item: Option<Item>,
    /// The initial match selection; `None` is the global context item.
    pub select: Option<Sequence>,
    /// Values of stylesheet parameters, by expanded name.
    pub params: HashMap<QName, Sequence>,
    /// Documents `fn:doc` and `fn:collection` may read.
    pub documents: Option<Arc<dyn AvailableDocuments>>,
    /// How deeply template and function calls may nest before the
    /// transformation stops with `urdr:LIMT0002`; `None` uses the
    /// engine's default. Each level takes stack space, so a deep limit
    /// needs a thread with a large stack.
    pub max_call_depth: Option<usize>,
    /// Stops the transformation when cancelled or past a deadline, with
    /// `urdr:CANC0001` or `urdr:TIME0001`.
    pub interrupt: Interrupt,
}

impl Default for Entry {
    fn default() -> Self {
        Entry::Mode(None)
    }
}

fn var_name(uri: &str, local: &str) -> VarName {
    VarName {
        namespace: Arc::from(uri),
        local: Arc::from(local),
    }
}

/// What a transformation produced.
#[derive(Debug, Default)]
pub struct TransformResult {
    /// The principal result, as a raw sequence (not yet wrapped in a
    /// document node).
    pub principal: Sequence,
    /// The secondary results of `xsl:result-document`, each a document
    /// node, by their `href` as written (in the order they were made).
    pub result_documents: Vec<(String, Sequence)>,
}

/// Runs `stylesheet` and returns its principal and secondary results.
///
/// # Errors
/// Static errors found while preparing the stylesheet to run, and
/// dynamic errors of the transformation, with W3C codes.
pub fn transform(stylesheet: &Stylesheet, options: TransformOptions) -> Result<TransformResult> {
    let initial = (XSLT_NS_INITIAL.0.to_owned(), XSLT_NS_INITIAL.1.to_owned());
    let entry = options.entry.clone().unwrap_or_else(|| {
        let has_initial = stylesheet.declarations.iter().any(|d| {
            d.element.name == "template"
                && d.element.text("name").is_some_and(|n| {
                    crate::xpath::resolve_qname(n, &d.element.settings.names, None)
                        .is_ok_and(|q| q.uri == initial.0 && q.local == initial.1)
                })
        });
        if has_initial {
            Entry::Template(initial.clone())
        } else {
            Entry::Mode(None)
        }
    });
    let generated = generate(stylesheet, &entry)?;
    let mut module = generated.module;
    let mut sc = StaticContext::new(Language::XQuery, Version::V3_1);
    sc.base_uri = Some(stylesheet.settings.base_uri.clone());
    urdr_xq_analyze::analyze(&mut module, &sc, &NoModules)
        .map_err(|e| XsltError::new(e.code(), e.message().to_owned()))?;
    let base = stylesheet.settings.base_uri.clone();
    let plan = urdr_xq_plan::lower_with(
        &module,
        &LowerOptions {
            namespaces: &[],
            base_uri: Some(&base),
            default_collation: None,
            libraries: &[],
            collations: &[],
        },
    )
    .map_err(|e| XsltError::new(e.code, e.message.clone()))?;
    let mut variables = HashMap::new();
    for ((uri, local), required) in &generated.params {
        match options.params.get(&(uri.clone(), local.clone())) {
            Some(v) => {
                variables.insert(var_name(uri, local), v.clone());
            }
            None if *required => {
                return Err(XsltError::new(
                    "XTDE0050",
                    format!("the required stylesheet parameter ${local} is not given"),
                ));
            }
            None => {}
        }
    }
    let select = options.select.clone().unwrap_or_else(|| {
        options
            .context_item
            .clone()
            .map(Sequence::one)
            .unwrap_or_default()
    });
    variables.insert(var_name(GEN_NS, "select"), select);
    let dc = DynamicContext {
        context_item: options.context_item.clone(),
        variables,
        documents: options.documents.clone(),
        max_call_depth: options.max_call_depth,
        interrupt: options.interrupt.clone(),
        // A 1.0 stylesheet runs its expressions with XPath 1.0
        // compatibility. Regions with another `[xsl:]version` follow the
        // stylesheet as a whole for now.
        xpath1_compatibility: stylesheet.settings.backwards_compatible(),
        ..DynamicContext::default()
    };
    let raw = evaluate_to_sequence(&plan, &dc).map_err(|e| {
        let (_, code) = e.code_name();
        XsltError::new(code.to_owned(), e.message.clone())
    })?;
    split_result_documents(raw)
}

/// Takes the `xsl:result-document` markers out of a result. A document
/// with an empty `href` is the principal result; two with the same
/// `href` are `XTDE1490`.
fn split_result_documents(raw: Sequence) -> Result<TransformResult> {
    let key = urdr_xdm::AtomicValue::string(RESULT_DOCUMENT_KEY);
    let value_key = urdr_xdm::AtomicValue::string("value");
    let mut out = TransformResult::default();
    let mut principal = Vec::new();
    let mut replaced = None;
    for item in raw.iter() {
        let marker = match item {
            Item::Map(m) => m
                .get(&key)
                .map(|href| (href.clone(), m.get(&value_key).cloned())),
            _ => None,
        };
        match marker {
            Some((href, value)) => {
                let href = href
                    .iter()
                    .map(|i| match i {
                        Item::Atomic(a) => urdr_xsd_types::to_string(a),
                        _ => String::new(),
                    })
                    .collect::<String>();
                let value = value.unwrap_or_default();
                if href.is_empty() && replaced.is_none() {
                    replaced = Some(value);
                } else if out.result_documents.iter().any(|(h, _)| *h == href) || href.is_empty() {
                    return Err(XsltError::new(
                        "XTDE1490",
                        format!("two result documents have the URI '{href}'"),
                    ));
                } else {
                    out.result_documents.push((href, value));
                }
            }
            None => principal.push(item.clone()),
        }
    }
    out.principal = match replaced {
        Some(v) if principal.is_empty() => v,
        Some(_) => {
            return Err(XsltError::new(
                "XTDE1490",
                "the principal result is written twice (an xsl:result-document without href)",
            ));
        }
        None => principal.into_iter().collect(),
    };
    Ok(out)
}

/// `xsl:initial-template`.
const XSLT_NS_INITIAL: (&str, &str) = (crate::names::XSLT_NS, "initial-template");
