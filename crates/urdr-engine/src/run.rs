//! Running a query: analyze, plan, evaluate, serialize each item.

use std::sync::Arc;
use std::time::{Duration, Instant};

use std::collections::HashMap;

use urdr_xdm::{Item, NodeHandle, NodeKey, NodeKind, Sequence, TreeId, TreeSource};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{ExpandedName, NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, IndexResults, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::{IndexPath, index_scans, lower, use_path_index};
use urdr_xq_syntax::{Language, Version};

use crate::error::{EngineError, ErrorCode};
use crate::query::{
    CancelToken, ItemKind, OutputMethod, QueryLanguage, QueryRequest, SerializedItem,
};
use crate::resources::Resources;

/// Result items, serialized one at a time as the caller pulls them.
pub(crate) type ItemIter = Box<dyn Iterator<Item = Result<SerializedItem, EngineError>> + Send>;

pub(crate) fn execute(
    resources: &Resources,
    user: &str,
    request: &QueryRequest,
    cancel: &CancelToken,
) -> Result<ItemIter, EngineError> {
    if !(request.language_version.is_empty() || request.language_version == "3.1") {
        return Err(not_implemented(&format!(
            "language version {}",
            request.language_version
        )));
    }
    let language = match request.language {
        QueryLanguage::XQuery => Language::XQuery,
        QueryLanguage::XPath => Language::XPath,
    };
    let params = params(request)?;

    let variables = crate::vars::convert(&request.variables)?;
    let mut static_context = StaticContext::new(language, Version::V3_1);
    if language == Language::XPath {
        // XPath has no prolog: the host declares the variables it binds.
        // An XQuery query declares them with `declare variable ... external`.
        static_context.variables = variables
            .keys()
            .map(|n| ExpandedName::new(&*n.namespace, &*n.local))
            .collect();
    }
    let module = analyze_query(&request.query, &static_context, &NoModules).map_err(|e| {
        EngineError::query(
            crate::W3C_ERRORS,
            e.code(),
            e.message(),
            (e.span().start, e.span().end),
        )
    })?;
    let plan = lower(&module).map_err(|e| {
        EngineError::query(e.namespace, e.code, e.message, (e.span.start, e.span.end))
    })?;
    // Every path the path index can answer uses it (maintainer's choice).
    let plan = use_path_index(plan);
    let scans: Vec<(usize, Vec<urdr_index::Step>)> = index_scans(&plan)
        .into_iter()
        .map(|(id, path)| (id, index_steps(path)))
        .collect();

    let mut index = None;
    let context_item = match &request.context {
        Some(doc) if !scans.is_empty() => {
            let (doc, results) =
                resources.document_with_scans(user, &doc.database, &doc.path, scans)?;
            let root = doc.root();
            let source: Arc<dyn TreeSource> = doc;
            index = Some(Arc::new(Prefetched {
                tree: source.tree_id(),
                source: Arc::clone(&source),
                results: results.into_iter().collect(),
            }) as Arc<dyn IndexResults>);
            Some(Item::Node(NodeHandle::new(source, root)))
        }
        Some(doc) => {
            let doc = resources.document(user, &doc.database, &doc.path)?;
            let root = doc.root();
            Some(Item::Node(NodeHandle::new(doc, root)))
        }
        None => None,
    };
    let deadline = (request.timeout_ms > 0)
        .then(|| Instant::now() + Duration::from_millis(u64::from(request.timeout_ms)));
    let dynamic = DynamicContext {
        context_item,
        variables,
        index,
        interrupt: Interrupt::with(deadline, Some(cancel.flag())),
        ..DynamicContext::default()
    };
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    // The evaluator streams internally; collecting here keeps the plan's
    // borrows inside this call. Items are still serialized lazily.
    let sequence: Sequence = evaluate_to_sequence(&plan, &dynamic).map_err(|e| {
        EngineError::query(e.namespace, e.code, e.message, (e.span.start, e.span.end))
    })?;
    let items: Vec<Item> = sequence.iter().cloned().collect();
    let cancel = cancel.clone();
    let params = Arc::new(params);
    Ok(Box::new(items.into_iter().map(move |item| {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        serialize_item(item, &params)
    })))
}

/// The plan's path in the index's terms.
fn index_steps(path: &IndexPath) -> Vec<urdr_index::Step> {
    path.steps
        .iter()
        .map(|s| urdr_index::Step {
            axis: if s.descendant {
                urdr_index::StepAxis::Descendant
            } else {
                urdr_index::StepAxis::Child
            },
            kind: if s.kind == NodeKind::Attribute {
                urdr_index::NodeTest::Attribute
            } else {
                urdr_index::NodeTest::Element
            },
            name: urdr_index::NameTest {
                uri: s.namespace.as_deref().map(str::to_owned),
                local: s.local.as_deref().map(str::to_owned),
            },
        })
        .collect()
}

/// Index scan results read with the context document.
#[derive(Debug)]
struct Prefetched {
    tree: TreeId,
    source: Arc<dyn TreeSource>,
    results: HashMap<usize, Vec<NodeKey>>,
}

impl IndexResults for Prefetched {
    fn scan(
        &self,
        id: usize,
        root: &NodeHandle,
    ) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>> {
        if root.tree().tree_id() != self.tree {
            return None;
        }
        let keys = self.results.get(&id)?;
        Some(Box::new(
            keys.iter()
                .map(|k| NodeHandle::new(Arc::clone(&self.source), *k)),
        ))
    }
}

fn serialize_item(item: Item, params: &Params) -> Result<SerializedItem, EngineError> {
    let (kind, type_name) = match &item {
        Item::Atomic(a) => (ItemKind::Atomic, Some(a.type_annotation().to_string())),
        Item::Node(n) => (
            match n.kind() {
                NodeKind::Document => ItemKind::Document,
                NodeKind::Element => ItemKind::Element,
                NodeKind::Attribute => ItemKind::Attribute,
                NodeKind::Text => ItemKind::Text,
                NodeKind::Namespace => ItemKind::Namespace,
                NodeKind::ProcessingInstruction => ItemKind::ProcessingInstruction,
                NodeKind::Comment => ItemKind::Comment,
            },
            None,
        ),
        Item::Map(_) => (ItemKind::Map, None),
        Item::Array(_) => (ItemKind::Array, None),
        Item::Function(_) => (ItemKind::Function, None),
    };
    let text = serialize(&Sequence::one(item), params)
        .map_err(|e| EngineError::query(crate::W3C_ERRORS, e.code(), e.message(), (0, 0)))?;
    Ok(SerializedItem {
        kind,
        type_name,
        data: text.into_bytes(),
    })
}

fn params(request: &QueryRequest) -> Result<Params, EngineError> {
    let method = match request.output_method {
        OutputMethod::Xml => Method::Xml,
        OutputMethod::Json => Method::Json,
        OutputMethod::Adaptive => Method::Adaptive,
        OutputMethod::Text => Method::Text,
        OutputMethod::Html => Method::Html,
        OutputMethod::Xhtml => Method::Xhtml,
    };
    let mut params = Params::for_method(method);
    // Items are serialized one by one; an XML declaration on each would be
    // noise, so it is off unless asked for.
    params.omit_xml_declaration = true;
    for (name, value) in &request.output_parameters {
        let yes = match value.trim() {
            "yes" | "true" | "1" => true,
            "no" | "false" | "0" => false,
            _ if name == "json-node-output-method" => false,
            _ => return Err(bad_parameter(name, value)),
        };
        match name.as_str() {
            "omit-xml-declaration" => params.omit_xml_declaration = yes,
            "allow-duplicate-names" => params.allow_duplicate_names = yes,
            "json-node-output-method" => {
                params.json_node_output_method =
                    Method::from_name(value.trim()).ok_or_else(|| bad_parameter(name, value))?;
            }
            _ => return Err(not_implemented(&format!("serialization parameter {name}"))),
        }
    }
    Ok(params)
}

fn bad_parameter(name: &str, value: &str) -> EngineError {
    EngineError {
        code: ErrorCode {
            namespace_uri: crate::W3C_ERRORS,
            prefix: "err",
            local_name: "SEPM0016",
        },
        message: format!("invalid value {value:?} for serialization parameter {name}"),
        span: None,
    }
}

fn not_implemented(what: &str) -> EngineError {
    EngineError::new(
        ErrorCode::NIMP0001,
        format!("{what} is not implemented in this build yet"),
    )
}

fn cancelled() -> EngineError {
    EngineError::new(ErrorCode::CANC0001, "request cancelled by the client")
}
