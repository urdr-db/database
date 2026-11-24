//! Declared range indexes on the engine side: key expressions run by the
//! XQuery evaluator (decision 51), and index definitions described to the
//! planner (decision 56).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use urdr_catalog::IndexInfo;
use urdr_index::{KeyEvaluator, KeyType};
use urdr_nodestore::StoredDocument;
use urdr_xdm::{AtomicValue, Item, NodeHandle, NodeKey, NodeKind, TreeSource};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_atomized};
use urdr_xq_plan::{
    IndexPath, IndexStep, KeyKind, Op, OpKind, RangeField, RangeIndexSpec, lower, use_path_index,
};
use urdr_xq_syntax::{Language, Version};

/// The codepoint collation, which orders strings like their UTF-8 bytes.
const CODEPOINT: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";

/// Compiles an XQuery expression (no prolog variables, no context item
/// type) into a plan.
pub(crate) fn compile(expr: &str) -> Result<Op, String> {
    let context = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(expr, &context, &NoModules)
        .map_err(|e| format!("err:{}: {}", e.code(), e.message()))?;
    lower(&module).map_err(|e| format!("{}: {}", e.prefixed_code(), e.message))
}

/// Evaluates key expressions with the XQuery evaluator: the target node is
/// the context item, and the result is atomized. Compiled plans are kept
/// per expression.
#[derive(Debug, Default)]
pub(crate) struct XQueryKeys {
    plans: RefCell<HashMap<String, Op>>,
}

impl XQueryKeys {
    fn plan(&self, expr: &str) -> Result<Op, String> {
        if let Some(p) = self.plans.borrow().get(expr) {
            return Ok(p.clone());
        }
        let p = compile(expr)?;
        self.plans.borrow_mut().insert(expr.to_owned(), p.clone());
        Ok(p)
    }
}

impl KeyEvaluator for XQueryKeys {
    fn check(&self, expr: &str) -> Result<(), String> {
        self.plan(expr).map(|_| ())
    }

    fn evaluate(
        &self,
        expr: &str,
        doc: &Arc<StoredDocument>,
        node: NodeKey,
    ) -> Result<Vec<AtomicValue>, String> {
        let plan = self.plan(expr)?;
        let tree: Arc<dyn TreeSource> = doc.clone();
        let context = DynamicContext {
            context_item: Some(Item::Node(NodeHandle::new(tree, node))),
            ..DynamicContext::default()
        };
        evaluate_atomized(&plan, &context).map_err(|e| e.to_string())
    }

    /// Each helper thread compiles the expressions again: the plans are
    /// the same, so the keys are too.
    fn for_threads(&self) -> Option<urdr_index::EvaluatorFactory> {
        Some(Arc::new(|| Box::new(XQueryKeys::default())))
    }
}

/// The plan's path in the index's terms.
pub(crate) fn index_steps(path: &IndexPath) -> Vec<urdr_index::Step> {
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

/// The index's path in the plan's terms.
fn plan_path(steps: &[urdr_index::Step]) -> IndexPath {
    IndexPath {
        steps: steps
            .iter()
            .map(|s| IndexStep {
                descendant: s.axis == urdr_index::StepAxis::Descendant,
                kind: if s.kind == urdr_index::NodeTest::Attribute {
                    NodeKind::Attribute
                } else {
                    NodeKind::Element
                },
                namespace: s.name.uri.as_deref().map(Arc::from),
                local: s.name.local.as_deref().map(Arc::from),
            })
            .collect(),
    }
}

/// Parses an index target such as `//entry` or `/dict/entry`: a path from
/// the document node that the path index answers on its own.
pub(crate) fn target_steps(text: &str) -> Result<Vec<urdr_index::Step>, String> {
    let plan = use_path_index(compile(text)?);
    match &plan.kind {
        OpKind::IndexScan { path, .. } => Ok(index_steps(path)),
        _ => Err(format!(
            "index target {text:?} is not a path from the document node of child, \
             attribute and // steps with name tests"
        )),
    }
}

fn key_kind(ty: &KeyType) -> KeyKind {
    match ty {
        KeyType::String { collation: None } => KeyKind::String,
        KeyType::String {
            collation: Some(uri),
        } if uri == CODEPOINT => KeyKind::String,
        KeyType::Double => KeyKind::Double,
        KeyType::Date => KeyKind::Date,
        KeyType::DateTime => KeyKind::DateTime,
        KeyType::Boolean => KeyKind::Boolean,
        _ => KeyKind::Other,
    }
}

/// Describes declared indexes to the planner. The engine evaluates with
/// an implicit timezone of UTC, as date keys require.
pub(crate) fn specs(indexes: &[IndexInfo]) -> Vec<RangeIndexSpec> {
    indexes
        .iter()
        .map(|i| RangeIndexSpec {
            name: Arc::from(i.name.as_str()),
            target: plan_path(&i.def.target),
            fields: i
                .def
                .fields
                .iter()
                .map(|f| RangeField {
                    key: compile(&f.expr).ok(),
                    kind: key_kind(&f.ty),
                })
                .collect(),
        })
        .collect()
}
