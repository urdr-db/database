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
use urdr_xq_functions::Namespace;
use urdr_xq_plan::{
    Axis, IndexPath, IndexStep, KeyKind, Op, OpKind, RangeField, RangeIndexSpec, any_operator,
    lower, use_path_index,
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

/// Functions of the `fn` namespace a key that reads only its node's
/// subtree may call: they work on the values they are given and look at
/// no other node.
const SUBTREE_FUNCTIONS: &[&str] = &[
    "abs",
    "avg",
    "boolean",
    "ceiling",
    "codepoints-to-string",
    "compare",
    "concat",
    "contains",
    "count",
    "data",
    "distinct-values",
    "empty",
    "ends-with",
    "exactly-one",
    "exists",
    "false",
    "floor",
    "format-integer",
    "format-number",
    "head",
    "local-name",
    "lower-case",
    "matches",
    "max",
    "min",
    "name",
    "namespace-uri",
    "normalize-space",
    "normalize-unicode",
    "not",
    "number",
    "one-or-more",
    "replace",
    "reverse",
    "round",
    "round-half-to-even",
    "starts-with",
    "string",
    "string-join",
    "string-length",
    "string-to-codepoints",
    "subsequence",
    "substring",
    "substring-after",
    "substring-before",
    "sum",
    "tail",
    "tokenize",
    "translate",
    "true",
    "upper-case",
    "zero-or-one",
];

/// Whether plan operator `op`, on its own, keeps a key inside its
/// node's subtree: a step down (child, descendant, attribute, self), a
/// function from [`SUBTREE_FUNCTIONS`] or `math`, or an operator that
/// only combines its operands' values. Anything else (`/`, other axes,
/// `doc()`, `root()`, variables, user functions, constructors) is not.
fn stays_in_subtree(op: &Op) -> bool {
    match &op.kind {
        OpKind::AxisStep { axis, .. } => matches!(
            axis,
            Axis::Child
                | Axis::Descendant
                | Axis::Attribute
                | Axis::SelfAxis
                | Axis::DescendantOrSelf
        ),
        OpKind::Call { function, .. } => match function.namespace {
            Namespace::Fn => SUBTREE_FUNCTIONS.contains(&function.local),
            Namespace::Math => true,
            _ => false,
        },
        OpKind::Empty
        | OpKind::Literal(_)
        | OpKind::Sequence(_)
        | OpKind::ContextItem
        | OpKind::Position
        | OpKind::Last
        | OpKind::Path { .. }
        | OpKind::Filter { .. }
        | OpKind::GeneralComparison { .. }
        | OpKind::ValueComparison { .. }
        | OpKind::And(..)
        | OpKind::Or(..)
        | OpKind::LocalVariable(_)
        | OpKind::If { .. }
        | OpKind::Flwor { .. }
        | OpKind::Quantified { .. }
        | OpKind::Arithmetic { .. }
        | OpKind::Unary { .. }
        | OpKind::Range(..)
        | OpKind::Concat(_)
        | OpKind::SetOperation { .. }
        | OpKind::NodeComparison { .. }
        | OpKind::SimpleMap { .. }
        | OpKind::InstanceOf { .. }
        | OpKind::TreatAs { .. }
        | OpKind::Cast { .. }
        | OpKind::CastNumeric { .. }
        | OpKind::CastError { .. }
        | OpKind::Switch { .. }
        | OpKind::Program { .. }
        | OpKind::Compat { .. }
        | OpKind::Collation { .. } => true,
        _ => false,
    }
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

    fn reads_subtree_only(&self, expr: &str) -> bool {
        self.plan(expr)
            .is_ok_and(|p| !any_operator(&p, &|op| !stays_in_subtree(op)))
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
    /// the same, so the keys are too. A helper thread also says what
    /// stack it has, as the database's thread does where it starts
    /// (`worker`), so a key whose function calls itself without end stops
    /// with an error before the stack runs out.
    fn for_threads(&self) -> Option<urdr_index::EvaluatorFactory> {
        Some(Arc::new(|| {
            if let Some(stack) = urdr_index::pipeline::helper_stack() {
                urdr_xq_exec::set_thread_stack(stack);
            }
            Box::new(XQueryKeys::default())
        }))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Keys that look only down from their node are read in parts; keys
    /// that look up, sideways, at the root, or at anything else are not.
    #[test]
    fn keys_that_look_only_down_read_their_subtree_only() {
        let keys = XQueryKeys::default();
        for down in [
            ".",
            "@when",
            "form/orth",
            "xs:date(@when)",
            "lower-case(normalize-space(form/orth[1]))",
            ".//sense/@n",
            "count(sense) + 1",
            "if (@type = 'main') then string(@n) else ()",
            "for $s in sense return $s/@n",
            "string-join(*/text(), ' ')",
        ] {
            assert!(keys.reads_subtree_only(down), "{down}");
        }
        for out in [
            "../@id",
            "ancestor::entry/@n",
            "preceding-sibling::*[1]",
            "following::x",
            "/root/@v",
            "//x",
            "root(.)/@v",
            "doc('x.xml')//y",
            "id(@ref)",
            "$v",
            "base-uri(.)",
            "not a key (",
        ] {
            assert!(!keys.reads_subtree_only(out), "{out}");
        }
    }
}
