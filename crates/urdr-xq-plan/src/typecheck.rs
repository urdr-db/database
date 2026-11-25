//! The static typing feature (XQuery 3.1, section 2.2.3.1): a pass over a
//! lowered plan that infers a static type for each operator and raises
//! type errors pessimistically, that is, when an operand's static type
//! does not guarantee that the operation succeeds:
//!
//! - `XPTY0004` where an argument's static type does not match the
//!   function's parameter type under the function conversion rules, where
//!   an operand of an arithmetic operator or a value comparison may be
//!   more than one item or of a type the operator does not accept, where
//!   values of a general comparison may not be comparable, where an
//!   effective boolean value may not be defined, and where a variable's
//!   value may not match its declared type;
//! - `XPST0005` where an axis step can only return the empty sequence;
//! - the update typing errors (XQuery Update 1.0, section 4.5) where an
//!   operand of an updating expression may not be what the update needs:
//!   `XUTY0004` (an attribute after another node in the nodes `insert`
//!   inserts), `XUTY0005` and `XUTY0006` (the target of `insert`),
//!   `XUTY0007` (of `delete`), `XUTY0008` (of `replace`), `XUTY0010` and
//!   `XUTY0011` (a replacement of the wrong kind), `XUTY0012` (the target
//!   of `rename`), `XUTY0013` (a `copy` source), `XUTY0022` (attributes
//!   inserted into what may be a document) and `XPTY0004` (a new name).
//!
//! Types are inferred as a set of item types and a range of item counts.
//! Where this pass does not model an operator (dynamic calls, lookups,
//! `typeswitch`, `try`, window clauses and the like), its type is
//! *unknown*, and no error is raised from it: the pass never reports an
//! error that the inference cannot show.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{AtomicType, NodeKind};
use urdr_xq_functions::Namespace;

use crate::types::{any_sequence, is_item_subtype, kind_of, parse_seq_type};
use crate::visit::children;
use crate::{
    Axis, Clause, FunctionRef, InsertPosition, ItemTest, NodeName, NodeTest, Occurrence, Op,
    OpKind, PlanError, SeqType, UserFunction, VarSource,
};

/// Checks `plan` with the static typing feature in effect.
///
/// # Errors
/// The first type error found: `XPTY0004`, `XPST0005` or, for an
/// updating expression, one of the `XUTY` errors.
pub fn check_static_types(plan: &Op) -> Result<(), PlanError> {
    let mut c = Checker {
        locals: HashMap::new(),
        functions: Arc::from(Vec::new()),
    };
    c.infer(plan, &SType::unknown()).map(|_| ())
}

/// A static type: some item types and how many items, from `min` (zero
/// or one) to `max` (zero, one, or two for "more than one"). `unknown`
/// means the value may also hold items of types this pass does not know,
/// in any number.
#[derive(Debug, Clone)]
struct SType {
    items: Vec<ItemTest>,
    min: u8,
    max: u8,
    unknown: bool,
}

impl SType {
    fn unknown() -> Self {
        Self {
            items: Vec::new(),
            min: 0,
            max: 2,
            unknown: true,
        }
    }

    fn empty() -> Self {
        Self {
            items: Vec::new(),
            min: 0,
            max: 0,
            unknown: false,
        }
    }

    fn one(item: ItemTest) -> Self {
        Self {
            items: vec![item],
            min: 1,
            max: 1,
            unknown: false,
        }
    }

    fn atomic(t: AtomicType) -> Self {
        Self::one(ItemTest::Atomic(t))
    }

    fn boolean() -> Self {
        Self::atomic(AtomicType::Boolean)
    }

    fn from_seq_type(t: &SeqType) -> Self {
        let Some(item) = &t.item else {
            return Self::empty();
        };
        let (min, max) = match t.occurrence {
            Occurrence::One => (1, 1),
            Occurrence::Optional => (0, 1),
            Occurrence::ZeroOrMore => (0, 2),
            Occurrence::OneOrMore => (1, 2),
        };
        Self {
            items: vec![item.clone()],
            min,
            max,
            unknown: false,
        }
    }

    /// The same item types with another count.
    fn with_count(mut self, min: u8, max: u8) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    /// One item of this type: the type of the context item or a `for`
    /// variable.
    fn item(&self) -> Self {
        Self {
            items: self.items.clone(),
            min: 1,
            max: 1,
            unknown: self.unknown,
        }
    }

    fn add_items(&mut self, other: &SType) {
        for i in &other.items {
            if !self.items.contains(i) {
                self.items.push(i.clone());
            }
        }
        self.unknown |= other.unknown;
    }

    /// `a, b`.
    fn concat(&self, other: &SType) -> Self {
        let mut t = self.clone();
        t.add_items(other);
        t.min = (self.min + other.min).min(1);
        t.max = (self.max + other.max).min(2);
        t
    }

    /// Either `a` or `b`.
    fn choice(&self, other: &SType) -> Self {
        let mut t = self.clone();
        t.add_items(other);
        t.min = self.min.min(other.min);
        t.max = self.max.max(other.max);
        t
    }

    /// `other` once for each item of `self`.
    fn times(&self, other: &SType) -> Self {
        let mut t = other.clone();
        t.unknown |= self.unknown;
        t.min = self.min * other.min;
        t.max = (self.max * other.max).min(2);
        t
    }

    fn is_empty(&self) -> bool {
        !self.unknown && (self.max == 0 || self.items.is_empty())
    }

    /// Whether the count fits `occurrence`. Unknown counts fit.
    fn count_within(&self, occurrence: Occurrence) -> bool {
        if self.unknown {
            return true;
        }
        match occurrence {
            Occurrence::One => self.min == 1 && self.max == 1,
            Occurrence::Optional => self.max <= 1,
            Occurrence::OneOrMore => self.min == 1,
            Occurrence::ZeroOrMore => true,
        }
    }

    /// The types after atomization: nodes give `xs:untypedAtomic` (or,
    /// for a node with a type annotation, values of an unknown type).
    /// `None` if an item cannot be atomized (a function or map).
    fn atomized(&self) -> Option<Self> {
        let mut t = Self {
            items: Vec::new(),
            min: self.min,
            max: self.max,
            unknown: self.unknown,
        };
        for i in &self.items {
            match i {
                ItemTest::Atomic(_) | ItemTest::Numeric | ItemTest::Error => {
                    push(&mut t, i.clone())
                }
                ItemTest::Node(NodeTest::Typed { .. } | NodeTest::Schema { .. })
                | ItemTest::Schema(_)
                | ItemTest::AnyArray
                | ItemTest::Array(_) => {
                    t.unknown = true;
                }
                ItemTest::Node(_) => push(&mut t, ItemTest::Atomic(AtomicType::UntypedAtomic)),
                ItemTest::Any => push(&mut t, ItemTest::Atomic(AtomicType::AnyAtomicType)),
                ItemTest::AnyMap
                | ItemTest::Map(..)
                | ItemTest::AnyFunction
                | ItemTest::Function { .. } => return None,
            }
        }
        if t.unknown {
            // An array atomizes to any number of values.
            t.min = 0;
            t.max = 2;
        }
        Some(t)
    }

    /// The type as a sequence type, joining several item types into one
    /// that holds them all.
    fn to_seq_type(&self) -> Option<SeqType> {
        if self.unknown {
            return None;
        }
        let occurrence = match (self.min, self.max) {
            (_, 0) => return Some(crate::empty_sequence()),
            (1, 1) => Occurrence::One,
            (0, 1) => Occurrence::Optional,
            (1, _) => Occurrence::OneOrMore,
            _ => Occurrence::ZeroOrMore,
        };
        let mut item: Option<ItemTest> = None;
        for i in &self.items {
            item = Some(match item {
                None => i.clone(),
                Some(j) => join(&j, i),
            });
        }
        Some(SeqType {
            item: Some(item.unwrap_or(ItemTest::Any)),
            occurrence,
        })
    }
}

fn push(t: &mut SType, item: ItemTest) {
    if !t.items.contains(&item) {
        t.items.push(item);
    }
}

/// An item type that holds both `a` and `b`.
fn join(a: &ItemTest, b: &ItemTest) -> ItemTest {
    if is_item_subtype(a, b) {
        return b.clone();
    }
    if is_item_subtype(b, a) {
        return a.clone();
    }
    let atomic = |t: &ItemTest| matches!(t, ItemTest::Atomic(_) | ItemTest::Numeric);
    let numeric = |t: &ItemTest| is_item_subtype(t, &ItemTest::Numeric);
    match (a, b) {
        _ if numeric(a) && numeric(b) => ItemTest::Numeric,
        _ if atomic(a) && atomic(b) => ItemTest::Atomic(AtomicType::AnyAtomicType),
        (ItemTest::Node(_), ItemTest::Node(_)) => ItemTest::Node(NodeTest::AnyKind),
        _ => ItemTest::Any,
    }
}

fn type_error(message: impl Into<String>, op: &Op) -> PlanError {
    PlanError::w3c("XPTY0004", message, op.span)
}

fn update_error(code: &'static str, message: impl Into<String>, op: &Op) -> PlanError {
    PlanError::w3c(code, message, op.span)
}

/// The kinds of node `replace node` and `replace value of node` change.
const REPLACEABLE: [NodeKind; 5] = [
    NodeKind::Element,
    NodeKind::Attribute,
    NodeKind::Text,
    NodeKind::Comment,
    NodeKind::ProcessingInstruction,
];

/// Whether a value of type `t` is at most one node, of one of `kinds`
/// (the empty sequence is a dynamic error, `XUDY0027`): why not if it is
/// not.
fn one_node_of(t: &SType, kinds: &[NodeKind]) -> Result<(), String> {
    if !t.unknown && t.max > 1 {
        return Err("may be more than one item".into());
    }
    if t.max == 0 {
        return Ok(());
    }
    for i in &t.items {
        let ok = match i {
            ItemTest::Node(n) => kind_of(n).is_some_and(|k| kinds.contains(&k)),
            _ => false,
        };
        if !ok {
            return Err(format!("may be an item of type {}", show_kind(i)));
        }
    }
    Ok(())
}

/// Whether an item of type `i` may be a node of kind `kind`.
fn may_be(i: &ItemTest, kind: NodeKind) -> bool {
    match i {
        ItemTest::Node(n) => kind_of(n).is_none_or(|k| k == kind),
        ItemTest::Any => true,
        _ => false,
    }
}

/// Whether content of type `t` (as an update inserts it: atomic values
/// become text, a document its children) may hold attributes, and nodes
/// that are not attributes.
fn content_kinds(t: &SType) -> (bool, bool) {
    let (mut attributes, mut others) = (false, false);
    for i in &t.items {
        match i {
            ItemTest::Node(n) => match kind_of(n) {
                None => (attributes, others) = (true, true),
                Some(NodeKind::Attribute) => attributes = true,
                Some(_) => others = true,
            },
            ItemTest::Any => (attributes, others) = (true, true),
            // A map or function item is a type error at run time.
            ItemTest::Error
            | ItemTest::AnyMap
            | ItemTest::Map(..)
            | ItemTest::AnyFunction
            | ItemTest::Function { .. } => {}
            _ => others = true,
        }
    }
    (attributes, others)
}

/// The members of a sequence expression, in order.
fn members<'o>(op: &'o Op, out: &mut Vec<&'o Op>) {
    match &op.kind {
        OpKind::Sequence(ops) => {
            for o in ops {
                members(o, out);
            }
        }
        _ => out.push(op),
    }
}

/// An item type as an update's error message names it.
fn show_kind(i: &ItemTest) -> String {
    match i {
        ItemTest::Node(n) => match kind_of(n) {
            None => "node()".into(),
            Some(k) => format!("{}()", kind_name(k)),
        },
        _ => show(i),
    }
}

fn kind_name(k: NodeKind) -> &'static str {
    match k {
        NodeKind::Document => "document-node",
        NodeKind::Element => "element",
        NodeKind::Attribute => "attribute",
        NodeKind::Text => "text",
        NodeKind::Namespace => "namespace-node",
        NodeKind::ProcessingInstruction => "processing-instruction",
        NodeKind::Comment => "comment",
    }
}

struct Checker {
    /// The types of the local variables in scope, by number.
    locals: HashMap<u32, SType>,
    /// The program's declared functions.
    functions: Arc<[UserFunction]>,
}

type R = Result<SType, PlanError>;

impl Checker {
    /// Infers the type of `op` with a context item of type `focus`,
    /// raising the errors the static typing feature requires.
    #[allow(clippy::too_many_lines)]
    fn infer(&mut self, op: &Op, focus: &SType) -> R {
        use NodeKind as K;
        Ok(match &op.kind {
            OpKind::Empty => SType::empty(),
            OpKind::FtContains {
                expr,
                selection,
                ignore,
            } => {
                self.infer(expr, focus)?;
                for e in selection.exprs() {
                    self.infer(e, focus)?;
                }
                if let Some(i) = ignore {
                    self.infer(i, focus)?;
                }
                SType::atomic(AtomicType::Boolean)
            }
            OpKind::FtScore(e) => {
                self.infer(e, focus)?;
                SType::atomic(AtomicType::Double)
            }
            OpKind::Literal(v) => SType::atomic(v.type_annotation()),
            OpKind::Sequence(ops) => {
                let mut t = SType::empty();
                for o in ops {
                    t = t.concat(&self.infer(o, focus)?);
                }
                t
            }
            OpKind::ContextItem => focus.item(),
            OpKind::Position | OpKind::Last => SType::atomic(AtomicType::Integer),
            OpKind::Root => SType::one(ItemTest::Node(NodeTest::Kind(NodeKind::Document))),
            OpKind::Call { function, args } => self.call(function, args, focus)?,
            OpKind::AxisStep {
                axis,
                test,
                predicates,
            } => {
                let t = step(focus, *axis, test);
                if t.is_empty() && !focus.is_empty() {
                    return Err(PlanError::w3c(
                        "XPST0005",
                        format!(
                            "the {} axis step can only select the empty sequence here",
                            axis.name()
                        ),
                        op.span,
                    ));
                }
                self.predicates(t, predicates)?
            }
            OpKind::Path { input, step } => {
                let input = self.infer(input, focus)?;
                let s = self.infer(step, &input.item())?;
                input.times(&s)
            }
            OpKind::Filter { input, predicate } => {
                let input = self.infer(input, focus)?;
                self.predicates(input, std::slice::from_ref(predicate))?
            }
            OpKind::GeneralComparison { lhs, rhs, .. } => {
                let l = self.atomized(lhs, focus)?;
                let r = self.atomized(rhs, focus)?;
                for a in &l.items {
                    for b in &r.items {
                        if !comparable(a, b, true) {
                            return Err(type_error(
                                format!(
                                    "values of types {} and {} cannot be compared",
                                    show(a),
                                    show(b)
                                ),
                                op,
                            ));
                        }
                    }
                }
                SType::boolean()
            }
            OpKind::ValueComparison { lhs, rhs, .. } => {
                let l = self.atomized(lhs, focus)?;
                let r = self.atomized(rhs, focus)?;
                for side in [&l, &r] {
                    if !side.count_within(Occurrence::Optional) {
                        return Err(type_error(
                            "an operand of a value comparison may be more than one item",
                            op,
                        ));
                    }
                }
                for a in &l.items {
                    for b in &r.items {
                        if !comparable(a, b, false) {
                            return Err(type_error(
                                format!(
                                    "values of types {} and {} cannot be compared",
                                    show(a),
                                    show(b)
                                ),
                                op,
                            ));
                        }
                    }
                }
                SType::boolean().with_count(l.min.min(r.min), 1)
            }
            OpKind::And(a, b) | OpKind::Or(a, b) => {
                self.ebv(a, focus)?;
                self.ebv(b, focus)?;
                SType::boolean()
            }
            OpKind::IndexScan { fallback, .. } | OpKind::RangeScan { fallback, .. } => {
                self.infer(fallback, focus)?
            }
            OpKind::FullTextScan { fallback, .. } => self.infer(fallback, focus)?,
            OpKind::Variable { source, .. } => match source {
                VarSource::External { ty: Some(t), .. }
                | VarSource::Declared { ty: Some(t), .. } => SType::from_seq_type(t),
                VarSource::External { ty: None, .. } => SType::from_seq_type(&any_sequence()),
                VarSource::Declared { ty: None, value } => self.infer(value, &SType::unknown())?,
            },
            OpKind::LocalVariable(v) => self
                .locals
                .get(&v.id)
                .cloned()
                .unwrap_or_else(SType::unknown),
            OpKind::If {
                cond,
                then,
                otherwise,
            } => {
                self.ebv(cond, focus)?;
                let a = self.infer(then, focus)?;
                let b = self.infer(otherwise, focus)?;
                a.choice(&b)
            }
            OpKind::Flwor { clauses, ret } => self.flwor(clauses, ret, focus)?,
            OpKind::Quantified {
                bindings,
                satisfies,
                ..
            } => {
                for (var, ty, input) in bindings {
                    let t = self.infer(input, focus)?;
                    if let Some(ty) = ty {
                        self.matches(&t.item(), ty, input)?;
                    }
                    self.locals.insert(var.id, t.item());
                }
                self.ebv(satisfies, focus)?;
                SType::boolean()
            }
            OpKind::Arithmetic { lhs, rhs, .. } => {
                let l = self.arithmetic_operand(lhs, focus, op)?;
                let r = self.arithmetic_operand(rhs, focus, op)?;
                let mut t = SType::empty().with_count(l.min.min(r.min), 1);
                t.unknown = l.unknown || r.unknown;
                if l.items
                    .iter()
                    .chain(&r.items)
                    .all(|i| is_item_subtype(i, &ItemTest::Numeric))
                {
                    push(&mut t, ItemTest::Numeric);
                } else {
                    push(&mut t, ItemTest::Atomic(AtomicType::AnyAtomicType));
                }
                t
            }
            OpKind::Unary { operand, .. } => {
                let t = self.arithmetic_operand(operand, focus, op)?;
                let mut out = SType::one(ItemTest::Numeric).with_count(t.min, 1);
                out.unknown = t.unknown;
                out
            }
            OpKind::Range(a, b) => {
                for o in [a, b] {
                    let t = self.atomized(o, focus)?;
                    let integer = ItemTest::Atomic(AtomicType::Integer);
                    if !t.count_within(Occurrence::Optional)
                        || !t.items.iter().all(|i| converts(i, &integer))
                    {
                        return Err(type_error(
                            "an operand of 'to' may not be a single integer",
                            op,
                        ));
                    }
                }
                SType::atomic(AtomicType::Integer).with_count(0, 2)
            }
            OpKind::Concat(ops) => {
                for o in ops {
                    self.atomized(o, focus)?;
                }
                SType::atomic(AtomicType::String)
            }
            OpKind::SetOperation { lhs, rhs, .. } => {
                let l = self.infer(lhs, focus)?;
                let r = self.infer(rhs, focus)?;
                let mut t = l.concat(&r).with_count(0, 2);
                t.items.retain(|i| matches!(i, ItemTest::Node(_)));
                t
            }
            OpKind::NodeComparison { lhs, rhs, .. } => {
                self.infer(lhs, focus)?;
                self.infer(rhs, focus)?;
                SType::boolean().with_count(0, 1)
            }
            OpKind::SimpleMap { input, mapping } => {
                let input = self.infer(input, focus)?;
                let m = self.infer(mapping, &input.item())?;
                input.times(&m)
            }
            OpKind::InstanceOf { input, .. } => {
                self.infer(input, focus)?;
                SType::boolean()
            }
            OpKind::TreatAs { input, ty } => {
                self.infer(input, focus)?;
                SType::from_seq_type(ty)
            }
            OpKind::Cast {
                input,
                target,
                optional,
                castable,
                list,
                ..
            } => {
                let t = self.atomized(input, focus)?;
                if *castable {
                    SType::boolean()
                } else {
                    let allowed = if *optional {
                        Occurrence::Optional
                    } else {
                        Occurrence::One
                    };
                    if !t.count_within(allowed) {
                        return Err(type_error(
                            "the operand of 'cast as' may not be a single value",
                            op,
                        ));
                    }
                    let max = if *list { 2 } else { 1 };
                    SType::atomic(*target).with_count(u8::from(!*optional && !*list), max)
                }
            }
            OpKind::Validate { input, .. } => {
                self.infer(input, focus)?;
                SType::unknown()
            }
            OpKind::CastSchema {
                input, castable, ..
            } => {
                self.atomized(input, focus)?;
                if *castable {
                    SType::boolean()
                } else {
                    SType::unknown()
                }
            }
            OpKind::CastNumeric {
                input,
                optional,
                castable,
            } => {
                self.atomized(input, focus)?;
                if *castable {
                    SType::boolean()
                } else {
                    SType::one(ItemTest::Numeric).with_count(u8::from(!*optional), 1)
                }
            }
            OpKind::UserCall { function, args } => {
                let f = self.functions.get(*function).cloned();
                let mut arg_types = Vec::with_capacity(args.len());
                for a in args {
                    arg_types.push((self.infer(a, focus)?, a));
                }
                match f {
                    Some(f) => {
                        for ((t, a), p) in arg_types.iter().zip(&f.params) {
                            if let Some(ty) = &p.ty {
                                self.converts_to(t, ty, a)?;
                            }
                        }
                        SType::from_seq_type(f.ret.as_ref().unwrap_or(&any_sequence()))
                    }
                    None => SType::unknown(),
                }
            }
            OpKind::FunctionRef(r) => match self.function_ref(r) {
                Some(item) => SType::one(item),
                None => SType::unknown(),
            },
            OpKind::InlineFunction(f) => {
                let mut params = Vec::with_capacity(f.params.len());
                for p in &f.params {
                    let ty = p.ty.clone().unwrap_or_else(any_sequence);
                    self.locals.insert(p.var.id, SType::from_seq_type(&ty));
                    params.push(ty);
                }
                let body = self.infer(&f.body, &SType::unknown())?;
                let ret = match &f.ret {
                    Some(r) => {
                        self.matches(&body, r, &f.body)?;
                        Some(r.clone())
                    }
                    None => body.to_seq_type(),
                };
                match ret {
                    Some(ret) => SType::one(ItemTest::Function {
                        params,
                        ret: Box::new(ret),
                    }),
                    None => SType::unknown(),
                }
            }
            OpKind::MapConstructor(entries) => {
                for (k, v) in entries {
                    self.infer(k, focus)?;
                    self.infer(v, focus)?;
                }
                SType::one(ItemTest::AnyMap)
            }
            OpKind::ArrayConstructor { members, .. } => {
                for m in members {
                    self.infer(m, focus)?;
                }
                SType::one(ItemTest::AnyArray)
            }
            OpKind::ElementConstructor { name, content, .. } => {
                for c in content {
                    self.infer(c, focus)?;
                }
                self.name(name, focus)?;
                SType::one(ItemTest::Node(node_test(NodeKind::Element, name)))
            }
            OpKind::AttributeConstructor { name, value } => {
                for v in value {
                    self.infer(v, focus)?;
                }
                self.name(name, focus)?;
                SType::one(ItemTest::Node(node_test(NodeKind::Attribute, name)))
            }
            OpKind::DocumentConstructor { content, .. } => {
                self.infer(content, focus)?;
                SType::one(ItemTest::Node(NodeTest::Kind(NodeKind::Document)))
            }
            OpKind::TextConstructor(content) => {
                self.infer(content, focus)?;
                SType::one(ItemTest::Node(NodeTest::Kind(NodeKind::Text))).with_count(0, 1)
            }
            OpKind::CommentConstructor(content) => {
                self.infer(content, focus)?;
                SType::one(ItemTest::Node(NodeTest::Kind(NodeKind::Comment)))
            }
            OpKind::PiConstructor { target, value } => {
                self.infer(value, focus)?;
                self.name(target, focus)?;
                let test = match target {
                    NodeName::Static(q) => NodeTest::Pi(Arc::from(q.local_name())),
                    NodeName::Computed { .. } => NodeTest::Kind(NodeKind::ProcessingInstruction),
                };
                SType::one(ItemTest::Node(test))
            }
            OpKind::Scope { body, .. }
            | OpKind::Compat { body, .. }
            | OpKind::Collation { body, .. } => self.infer(body, focus)?,
            OpKind::Program {
                functions, body, ..
            } => {
                self.functions = Arc::clone(functions);
                let functions = Arc::clone(functions);
                for f in functions.iter() {
                    for p in &f.params {
                        let ty = p.ty.clone().unwrap_or_else(any_sequence);
                        self.locals.insert(p.var.id, SType::from_seq_type(&ty));
                    }
                    if let Some(b) = &f.body {
                        let t = self.infer(b, &SType::unknown())?;
                        if let Some(r) = &f.ret {
                            self.matches(&t, r, b)?;
                        }
                    }
                }
                self.infer(body, focus)?
            }
            // Not modelled: check the operands, and give an unknown type.
            OpKind::NamespaceConstructor { .. }
            | OpKind::CastError { .. }
            | OpKind::Switch { .. }
            | OpKind::Typeswitch { .. }
            | OpKind::TryCatch { .. }
            | OpKind::Lookup { .. }
            | OpKind::DynamicCall { .. }
            | OpKind::PartialApply { .. } => {
                for c in children(op) {
                    self.infer(c, &SType::unknown())?;
                }
                SType::unknown()
            }
            // XQuery Update: updating expressions return `()`, and their
            // operands must have the types the update needs (XQuery
            // Update 1.0, section 4.5).
            OpKind::Insert {
                source,
                position,
                target,
                ..
            } => {
                let (attributes, _) = self.node_content(source, focus)?;
                let t = self.infer(target, focus)?;
                if matches!(position, InsertPosition::Before | InsertPosition::After) {
                    one_node_of(
                        &t,
                        &[K::Element, K::Text, K::Comment, K::ProcessingInstruction],
                    )
                    .map_err(|why| {
                        update_error(
                            "XUTY0006",
                            format!("the target of 'insert before' or 'after' {why}"),
                            target,
                        )
                    })?;
                } else {
                    if attributes && t.items.iter().any(|i| may_be(i, K::Document)) {
                        return Err(update_error(
                            "XUTY0022",
                            "attributes inserted into a node that may be a document",
                            op,
                        ));
                    }
                    one_node_of(&t, &[K::Element, K::Document]).map_err(|why| {
                        update_error(
                            "XUTY0005",
                            format!("the target of 'insert into' {why}"),
                            target,
                        )
                    })?;
                }
                SType::empty()
            }
            OpKind::Delete(target) => {
                let t = self.infer(target, focus)?;
                if let Some(i) = t.items.iter().find(|i| !matches!(i, ItemTest::Node(_))) {
                    return Err(update_error(
                        "XUTY0007",
                        format!("'delete' may be given an item of type {}", show(i)),
                        target,
                    ));
                }
                SType::empty()
            }
            OpKind::ReplaceNode {
                target,
                replacement,
                ..
            } => {
                let t = self.infer(target, focus)?;
                one_node_of(&t, &REPLACEABLE).map_err(|why| {
                    update_error("XUTY0008", format!("the target of 'replace' {why}"), target)
                })?;
                let r = self.infer(replacement, focus)?;
                let (attributes, others) = content_kinds(&r);
                let attribute_target = t.items.iter().any(|i| may_be(i, K::Attribute));
                if attributes && t.items.iter().any(|i| !may_be(i, K::Attribute)) {
                    return Err(update_error(
                        "XUTY0010",
                        "a node that is not an attribute may be replaced by an attribute",
                        replacement,
                    ));
                }
                if others && attribute_target {
                    return Err(update_error(
                        "XUTY0011",
                        "an attribute may be replaced by a node that is not an attribute",
                        replacement,
                    ));
                }
                SType::empty()
            }
            OpKind::ReplaceValue { target, value } => {
                let t = self.infer(target, focus)?;
                one_node_of(&t, &REPLACEABLE).map_err(|why| {
                    update_error(
                        "XUTY0008",
                        format!("the target of 'replace value of' {why}"),
                        target,
                    )
                })?;
                self.infer(value, focus)?;
                SType::empty()
            }
            OpKind::Rename { target, name, .. } => {
                let t = self.infer(target, focus)?;
                one_node_of(&t, &[K::Element, K::Attribute, K::ProcessingInstruction]).map_err(
                    |why| update_error("XUTY0012", format!("the target of 'rename' {why}"), target),
                )?;
                let n = self.infer(name, focus)?;
                let names = [
                    AtomicType::QName,
                    AtomicType::String,
                    AtomicType::UntypedAtomic,
                ];
                let ok = n.atomized().is_some_and(|a| {
                    (a.unknown || (a.min == 1 && a.max == 1))
                        && a.items.iter().all(|i| {
                            names
                                .iter()
                                .any(|t| is_item_subtype(i, &ItemTest::Atomic(*t)))
                        })
                });
                if !ok {
                    return Err(type_error(
                        "the new name may not be one xs:QName, xs:string or xs:untypedAtomic",
                        name,
                    ));
                }
                SType::empty()
            }
            OpKind::Put { .. }
            | OpKind::DeleteDocument { .. }
            | OpKind::RenameDocument { .. }
            | OpKind::InvokeUpdating { .. } => {
                for c in children(op) {
                    self.infer(c, focus)?;
                }
                SType::empty()
            }
            OpKind::CopyModify {
                copies,
                modify,
                ret,
                ..
            } => {
                for (var, input) in copies {
                    let t = self.infer(input, focus)?;
                    let one = t.unknown || (t.min == 1 && t.max == 1);
                    if !one || t.items.iter().any(|i| !matches!(i, ItemTest::Node(_))) {
                        return Err(update_error(
                            "XUTY0013",
                            "a 'copy' clause may not be given exactly one node",
                            input,
                        ));
                    }
                    self.locals.insert(var.id, t);
                }
                self.infer(modify, focus)?;
                self.infer(ret, focus)?
            }
            OpKind::TransformWith { base, modify, .. } => {
                let t = self.infer(base, focus)?;
                self.infer(modify, &t.item())?;
                t
            }
        })
    }

    /// Checks the nodes `insert` inserts: no attribute may follow a node
    /// that is not one (`XUTY0004`), counting atomic values (which become
    /// text) and the children of document nodes. A sequence's members are
    /// checked in order; within one member, whose type keeps no order, an
    /// attribute and another node may not both occur more than once.
    /// Returns whether the content may hold attributes and other nodes.
    fn node_content(&mut self, op: &Op, focus: &SType) -> Result<(bool, bool), PlanError> {
        let mut parts = Vec::new();
        members(op, &mut parts);
        let (mut attributes, mut others) = (false, false);
        for p in parts {
            let t = self.infer(p, focus)?;
            if t.max == 0 {
                continue;
            }
            let (a, o) = content_kinds(&t);
            if a && (others || (o && t.max > 1)) {
                return Err(update_error(
                    "XUTY0004",
                    "an attribute may follow a node that is not an attribute",
                    p,
                ));
            }
            attributes |= a;
            others |= o;
        }
        Ok((attributes, others))
    }

    fn name(&mut self, name: &NodeName, focus: &SType) -> Result<(), PlanError> {
        if let NodeName::Computed { expr, .. } = name {
            self.infer(expr, focus)?;
        }
        Ok(())
    }

    /// Applies predicates to a sequence of type `t`: each is checked with
    /// an item of `t` as context; a numeric literal keeps at most one item.
    fn predicates(&mut self, t: SType, predicates: &[Op]) -> R {
        let mut t = t;
        for p in predicates {
            self.infer(p, &t.item())?;
            let positional = matches!(&p.kind, OpKind::Literal(v)
                if is_item_subtype(&ItemTest::Atomic(v.type_annotation()), &ItemTest::Numeric));
            t.min = 0;
            if positional {
                t.max = t.max.min(1);
            }
        }
        Ok(t)
    }

    fn atomized(&mut self, op: &Op, focus: &SType) -> R {
        let t = self.infer(op, focus)?;
        t.atomized()
            .ok_or_else(|| type_error("a function item cannot be atomized", op))
    }

    fn arithmetic_operand(&mut self, operand: &Op, focus: &SType, op: &Op) -> R {
        let t = self.atomized(operand, focus)?;
        if !t.count_within(Occurrence::Optional) {
            return Err(type_error(
                "an operand of an arithmetic operator may be more than one item",
                op,
            ));
        }
        if let Some(bad) = t.items.iter().find(|i| !arithmetic_type(i)) {
            return Err(type_error(
                format!(
                    "an arithmetic operator cannot take a value of type {}",
                    show(bad)
                ),
                op,
            ));
        }
        Ok(t)
    }

    /// Checks that the effective boolean value of `op` is defined for
    /// every value of its static type.
    fn ebv(&mut self, op: &Op, focus: &SType) -> Result<(), PlanError> {
        let t = self.infer(op, focus)?;
        check_ebv(&t, op)
    }

    fn flwor(&mut self, clauses: &[Clause], ret: &Op, focus: &SType) -> R {
        // How many tuples the clauses make.
        let mut tuples = SType::one(ItemTest::Any);
        for clause in clauses {
            match clause {
                Clause::For {
                    var,
                    position,
                    score,
                    allowing_empty,
                    ty,
                    input,
                } => {
                    let t = self.infer(input, focus)?;
                    let mut item = t.item();
                    if *allowing_empty {
                        item.min = 0;
                    }
                    if let Some(ty) = ty {
                        self.matches(&item, ty, input)?;
                    }
                    self.locals.insert(var.id, item);
                    if let Some(p) = position {
                        self.locals.insert(p.id, SType::atomic(AtomicType::Integer));
                    }
                    if let Some(s) = score {
                        self.locals.insert(s.id, SType::atomic(AtomicType::Double));
                    }
                    let count = if *allowing_empty {
                        t.clone().with_count(1, t.max.max(1))
                    } else {
                        t
                    };
                    tuples = tuples.times(&count);
                }
                Clause::Let { var, ty, value } => {
                    let t = self.infer(value, focus)?;
                    let t = match ty {
                        Some(ty) => {
                            self.matches(&t, ty, value)?;
                            SType::from_seq_type(ty)
                        }
                        None => t,
                    };
                    self.locals.insert(var.id, t);
                }
                Clause::Where(cond) => {
                    self.ebv(cond, focus)?;
                    tuples.min = 0;
                }
                Clause::Count(var) => {
                    self.locals
                        .insert(var.id, SType::atomic(AtomicType::Integer));
                }
                Clause::OrderBy { specs, .. } => {
                    for s in specs {
                        self.infer(&s.key, focus)?;
                    }
                }
                Clause::GroupBy { keys, others } => {
                    for (k, _) in keys {
                        let t = self
                            .locals
                            .get(&k.id)
                            .cloned()
                            .unwrap_or_else(SType::unknown);
                        let t = t.atomized().unwrap_or_else(SType::unknown);
                        self.locals.insert(k.id, t);
                    }
                    for v in others {
                        let t = self
                            .locals
                            .get(&v.id)
                            .cloned()
                            .unwrap_or_else(SType::unknown);
                        self.locals.insert(v.id, t.with_count(0, 2));
                    }
                    tuples = tuples.with_count(0, 2);
                }
                Clause::Window(w) => {
                    self.infer(&w.input, focus)?;
                    for c in std::iter::once(&w.start).chain(w.end.as_ref().map(|(_, c)| c)) {
                        self.infer(&c.when, &SType::unknown())?;
                    }
                    tuples = tuples.with_count(0, 2);
                }
            }
        }
        let r = self.infer(ret, focus)?;
        Ok(tuples.times(&r))
    }

    /// The type of a call of a built-in function, after checking its
    /// arguments against the parameter types.
    fn call(
        &mut self,
        function: &'static urdr_xq_functions::BuiltinFunction,
        args: &[Op],
        focus: &SType,
    ) -> R {
        let mut types = Vec::with_capacity(args.len());
        for a in args {
            types.push(self.infer(a, focus)?);
        }
        let fn_ns = function.namespace == Namespace::Fn;
        if fn_ns && matches!(function.local, "boolean" | "not") {
            if let (Some(t), Some(a)) = (types.first(), args.first()) {
                check_ebv(t, a)?;
            }
            return Ok(SType::boolean());
        }
        let Some((params, ret)) = urdr_xq_functions::types::types(function, args.len()) else {
            return Ok(SType::unknown());
        };
        for ((t, a), p) in types.iter().zip(args).zip(params) {
            if let Some(p) = parse_seq_type(p) {
                self.converts_to(t, &p, a)?;
            }
        }
        let first = types.first().cloned().unwrap_or_else(SType::unknown);
        // Functions whose result has the items of their first argument.
        Ok(match (fn_ns, function.local) {
            (true, "exactly-one") => first.with_count(1, 1),
            (true, "zero-or-one" | "head") => first.with_count(0, 1),
            (true, "one-or-more") => first.with_count(1, 2),
            (true, "reverse" | "unordered" | "trace") => first,
            (true, "tail" | "subsequence" | "remove") => {
                let max = first.max;
                first.with_count(0, max)
            }
            (true, "data") => first.atomized().unwrap_or_else(SType::unknown),
            // The aggregates return a value of the types they are given
            // (Formal Semantics, section 7.2.10), not xs:anyAtomicType.
            (true, "avg" | "max" | "min") => {
                aggregate(&first, function.local == "avg").with_count(0, 1)
            }
            (true, "sum") => {
                let mut t = aggregate(&first, false);
                match types.get(1) {
                    Some(zero) => {
                        t.add_items(&zero.atomized().unwrap_or_else(SType::unknown));
                        t.with_count(0, 1)
                    }
                    None => {
                        push(&mut t, ItemTest::Atomic(AtomicType::Integer));
                        t.with_count(1, 1)
                    }
                }
            }
            _ => parse_seq_type(ret).map_or_else(SType::unknown, |r| SType::from_seq_type(&r)),
        })
    }

    /// The type of a named function reference.
    fn function_ref(&self, r: &FunctionRef) -> Option<ItemTest> {
        match r {
            FunctionRef::Builtin(f, arity) => {
                let (params, ret) = urdr_xq_functions::types::types(f, *arity)?;
                Some(ItemTest::Function {
                    params: params
                        .iter()
                        .map(|p| parse_seq_type(p))
                        .collect::<Option<Vec<_>>>()?,
                    ret: Box::new(parse_seq_type(ret)?),
                })
            }
            FunctionRef::User(i) => {
                let f = self.functions.get(*i)?;
                Some(ItemTest::Function {
                    params: f
                        .params
                        .iter()
                        .map(|p| p.ty.clone().unwrap_or_else(any_sequence))
                        .collect(),
                    ret: Box::new(f.ret.clone().unwrap_or_else(any_sequence)),
                })
            }
            FunctionRef::Constructor(t) => Some(ItemTest::Function {
                params: vec![SeqType {
                    item: Some(ItemTest::Atomic(AtomicType::AnyAtomicType)),
                    occurrence: Occurrence::Optional,
                }],
                ret: Box::new(SeqType {
                    item: Some(ItemTest::Atomic(*t)),
                    occurrence: Occurrence::Optional,
                }),
            }),
            FunctionRef::SchemaConstructor(t, _) => {
                let (params, ret) = t.constructor_signature();
                Some(ItemTest::Function {
                    params,
                    ret: Box::new(ret),
                })
            }
            FunctionRef::Focused(..)
            | FunctionRef::ErrorConstructor
            | FunctionRef::ListConstructor(_) => None,
        }
    }

    /// Checks that a value of type `t` matches `ty` without conversion
    /// (a variable's declared type).
    fn matches(&self, t: &SType, ty: &SeqType, op: &Op) -> Result<(), PlanError> {
        let ok = match &ty.item {
            None => t.unknown || t.max == 0,
            Some(e) => {
                t.count_within(ty.occurrence)
                    && (t.max == 0 || t.items.iter().all(|i| is_item_subtype(i, e)))
            }
        };
        if ok {
            Ok(())
        } else {
            Err(type_error(
                format!("a value of this type may not match {}", show_seq(ty)),
                op,
            ))
        }
    }

    /// Checks an argument of type `t` against a parameter of type `ty`
    /// under the function conversion rules: atomization, casting of
    /// `xs:untypedAtomic`, numeric and URI promotion.
    fn converts_to(&self, t: &SType, ty: &SeqType, op: &Op) -> Result<(), PlanError> {
        let Some(expected) = &ty.item else {
            if t.unknown || t.max == 0 {
                return Ok(());
            }
            return Err(type_error("the argument must be the empty sequence", op));
        };
        let atomic = matches!(expected, ItemTest::Atomic(_) | ItemTest::Numeric);
        let t = if atomic {
            t.atomized()
                .ok_or_else(|| type_error("a function item cannot be atomized", op))?
        } else {
            t.clone()
        };
        if !t.count_within(ty.occurrence) {
            return Err(type_error(
                format!(
                    "the argument may not have the number of items {} allows",
                    show_seq(ty)
                ),
                op,
            ));
        }
        if t.max == 0 {
            return Ok(());
        }
        for i in &t.items {
            let ok = if atomic {
                converts(i, expected)
            } else {
                is_item_subtype(i, expected)
            };
            if !ok {
                return Err(type_error(
                    format!(
                        "an argument of type {} does not match {}",
                        show(i),
                        show_seq(ty)
                    ),
                    op,
                ));
            }
        }
        Ok(())
    }
}

/// The types of the result of `fn:avg` (`average`), `fn:max`, `fn:min`
/// or `fn:sum` over values of type `t`: untyped values count as
/// `xs:double`, and an average of integers is a decimal.
fn aggregate(t: &SType, average: bool) -> SType {
    let Some(a) = t.atomized() else {
        return SType::unknown();
    };
    let mut out = SType {
        items: Vec::new(),
        min: 0,
        max: 1,
        unknown: a.unknown,
    };
    for i in &a.items {
        let i = match i {
            ItemTest::Atomic(AtomicType::UntypedAtomic) => ItemTest::Atomic(AtomicType::Double),
            ItemTest::Atomic(x) if average && x.is_subtype_of(AtomicType::Integer) => {
                ItemTest::Atomic(AtomicType::Decimal)
            }
            other => other.clone(),
        };
        push(&mut out, i);
    }
    out
}

/// Checks that the effective boolean value is defined for every value of
/// type `t`: a sequence starting with a node, or one boolean, string,
/// `xs:anyURI`, `xs:untypedAtomic` or numeric value.
fn check_ebv(t: &SType, op: &Op) -> Result<(), PlanError> {
    if t.unknown || t.max == 0 || t.items.is_empty() {
        return Ok(());
    }
    let nodes = t.items.iter().all(|i| matches!(i, ItemTest::Node(_)));
    let single = t.max <= 1
        && t.items.iter().all(|i| {
            [
                AtomicType::Boolean,
                AtomicType::String,
                AtomicType::AnyUri,
                AtomicType::UntypedAtomic,
            ]
            .iter()
            .any(|a| is_item_subtype(i, &ItemTest::Atomic(*a)))
                || is_item_subtype(i, &ItemTest::Numeric)
        });
    if nodes || single {
        Ok(())
    } else {
        Err(type_error(
            "the effective boolean value may not be defined for this value",
            op,
        ))
    }
}

/// Whether an atomic value of type `item` converts to `expected` by the
/// function conversion rules.
fn converts(item: &ItemTest, expected: &ItemTest) -> bool {
    use AtomicType as A;
    if is_item_subtype(item, expected) || matches!(item, ItemTest::Error) {
        return true;
    }
    match (item, expected) {
        (ItemTest::Atomic(A::UntypedAtomic), _) => true,
        (ItemTest::Atomic(a), ItemTest::Atomic(A::Double)) => {
            a.is_subtype_of(A::Decimal) || *a == A::Float
        }
        (ItemTest::Numeric, ItemTest::Atomic(A::Double)) => true,
        (ItemTest::Atomic(a), ItemTest::Atomic(A::Float)) => a.is_subtype_of(A::Decimal),
        (ItemTest::Atomic(A::AnyUri), ItemTest::Atomic(A::String)) => true,
        _ => false,
    }
}

/// Whether arithmetic accepts a value of this type: numbers, untyped
/// values (cast to `xs:double`), durations, dates and times.
fn arithmetic_type(item: &ItemTest) -> bool {
    use AtomicType as A;
    match item {
        ItemTest::Numeric | ItemTest::Error => true,
        ItemTest::Atomic(a) => {
            a.is_subtype_of(A::Decimal)
                || matches!(
                    a.primitive(),
                    A::Float
                        | A::Double
                        | A::UntypedAtomic
                        | A::Duration
                        | A::DateTime
                        | A::Date
                        | A::Time
                )
        }
        _ => false,
    }
}

/// The group of types whose values compare with each other.
fn comparison_group(item: &ItemTest) -> Option<AtomicType> {
    use AtomicType as A;
    match item {
        ItemTest::Numeric => Some(A::Double),
        ItemTest::Atomic(a) => {
            let p = a.primitive();
            Some(match p {
                A::Decimal | A::Float | A::Double => A::Double,
                A::String | A::AnyUri => A::String,
                A::Duration => A::Duration,
                other => other,
            })
        }
        _ => None,
    }
}

/// Whether values of these atomic types can be compared. In a general
/// comparison (`general`) an untyped value is cast to the other's type.
fn comparable(a: &ItemTest, b: &ItemTest, general: bool) -> bool {
    let untyped = |t: &ItemTest| matches!(t, ItemTest::Atomic(AtomicType::UntypedAtomic));
    if matches!(a, ItemTest::Error) || matches!(b, ItemTest::Error) {
        return true;
    }
    if general && (untyped(a) || untyped(b)) {
        return true;
    }
    let group = |t: &ItemTest| {
        if untyped(t) {
            Some(AtomicType::String)
        } else {
            comparison_group(t)
        }
    };
    match (group(a), group(b)) {
        (Some(x), Some(y)) => x == y && x != AtomicType::AnyAtomicType,
        _ => false,
    }
}

/// The type of the nodes an axis step selects from a context of type
/// `focus`.
fn step(focus: &SType, axis: Axis, test: &NodeTest) -> SType {
    use NodeKind as K;
    let mut out = SType {
        items: Vec::new(),
        min: 0,
        max: if matches!(axis, Axis::SelfAxis | Axis::Parent) {
            1
        } else {
            2
        },
        unknown: focus.unknown,
    };
    const CONTENT: [NodeKind; 4] = [K::Element, K::Text, K::Comment, K::ProcessingInstruction];
    const ALL: [NodeKind; 7] = [
        K::Document,
        K::Element,
        K::Attribute,
        K::Text,
        K::Namespace,
        K::ProcessingInstruction,
        K::Comment,
    ];
    let any_node = NodeTest::AnyKind;
    for item in &focus.items {
        let ctx = match item {
            ItemTest::Node(ctx) => ctx,
            // An item may be a node of any kind, or a value the step
            // cannot start from.
            ItemTest::Any => {
                out.unknown = true;
                &any_node
            }
            // A step from an atomic value or function is XPTY0020 at run
            // time; it is not inferred here.
            _ => {
                out.unknown = true;
                continue;
            }
        };
        let context_kinds: Vec<NodeKind> = match kind_of(ctx) {
            Some(k) => vec![k],
            None => ALL.to_vec(),
        };
        for k in context_kinds {
            let has_content = matches!(k, K::Document | K::Element);
            let has_parent = k != K::Document;
            let has_siblings = !matches!(k, K::Document | K::Attribute | K::Namespace);
            let reached: Vec<NodeKind> = match axis {
                Axis::Child | Axis::Descendant if has_content => CONTENT.to_vec(),
                Axis::Child | Axis::Descendant => Vec::new(),
                Axis::Attribute if k == K::Element => vec![K::Attribute],
                Axis::Attribute => Vec::new(),
                Axis::Namespace if k == K::Element => vec![K::Namespace],
                Axis::Namespace => Vec::new(),
                Axis::SelfAxis => vec![k],
                Axis::DescendantOrSelf if has_content => {
                    let mut v = CONTENT.to_vec();
                    if !v.contains(&k) {
                        v.push(k);
                    }
                    v
                }
                Axis::DescendantOrSelf => vec![k],
                Axis::Parent | Axis::Ancestor if has_parent => vec![K::Element, K::Document],
                Axis::Parent | Axis::Ancestor => Vec::new(),
                Axis::AncestorOrSelf => {
                    let mut v = vec![k];
                    if has_parent {
                        v.extend([K::Element, K::Document]);
                    }
                    v
                }
                Axis::FollowingSibling | Axis::PrecedingSibling if has_siblings => CONTENT.to_vec(),
                Axis::FollowingSibling | Axis::PrecedingSibling => Vec::new(),
                Axis::Following | Axis::Preceding if has_parent => CONTENT.to_vec(),
                Axis::Following | Axis::Preceding => Vec::new(),
            };
            for r in reached {
                if kind_matches(test, r) && !(r == k && names_differ(ctx, test, axis)) {
                    let selected = if r == k && matches!(axis, Axis::SelfAxis) && is_wildcard(test)
                    {
                        ctx.clone()
                    } else {
                        selected_test(test, r)
                    };
                    push(&mut out, ItemTest::Node(selected));
                }
            }
        }
    }
    out
}

/// Whether a node of kind `k` can pass `test`.
fn kind_matches(test: &NodeTest, k: NodeKind) -> bool {
    kind_of(test).is_none_or(|t| t == k)
}

fn is_wildcard(test: &NodeTest) -> bool {
    matches!(
        test,
        NodeTest::AnyKind
            | NodeTest::Kind(_)
            | NodeTest::Name {
                namespace: None,
                local: None,
                ..
            }
    )
}

/// Whether the context node, of a kind the step reaches on the self or
/// another axis that includes the context node, has a known name that
/// `test` rejects. Only the self node is decided here.
fn names_differ(ctx: &NodeTest, test: &NodeTest, axis: Axis) -> bool {
    if !matches!(
        axis,
        Axis::SelfAxis | Axis::DescendantOrSelf | Axis::AncestorOrSelf
    ) {
        return false;
    }
    match (ctx, test) {
        (
            NodeTest::Name {
                namespace: Some(n1),
                local: Some(l1),
                ..
            },
            NodeTest::Name {
                namespace: n2,
                local: l2,
                ..
            },
        ) => {
            // On the self axis only: on the others, other nodes may match.
            axis == Axis::SelfAxis
                && (n2.as_ref().is_some_and(|n| n != n1) || l2.as_ref().is_some_and(|l| l != l1))
        }
        (NodeTest::Pi(a), NodeTest::Pi(b)) => axis == Axis::SelfAxis && a != b,
        _ => false,
    }
}

/// The node test of the nodes of kind `k` that `test` selects.
fn selected_test(test: &NodeTest, k: NodeKind) -> NodeTest {
    match test {
        NodeTest::AnyKind => NodeTest::Kind(k),
        other => other.clone(),
    }
}

fn node_test(kind: NodeKind, name: &NodeName) -> NodeTest {
    match name {
        NodeName::Static(q) => NodeTest::Name {
            kind,
            namespace: Some(Arc::from(q.namespace().unwrap_or(""))),
            local: Some(Arc::from(q.local_name())),
        },
        NodeName::Computed { .. } => NodeTest::Kind(kind),
    }
}

fn show(item: &ItemTest) -> String {
    match item {
        ItemTest::Atomic(a) => format!("xs:{}", a.local_name()),
        ItemTest::Numeric => "xs:numeric".into(),
        ItemTest::Node(_) => "node()".into(),
        ItemTest::Any => "item()".into(),
        ItemTest::AnyMap | ItemTest::Map(..) => "map(*)".into(),
        ItemTest::AnyArray | ItemTest::Array(_) => "array(*)".into(),
        ItemTest::AnyFunction | ItemTest::Function { .. } => "function(*)".into(),
        ItemTest::Error => "xs:error".into(),
        ItemTest::Schema(t) => t.to_string(),
    }
}

fn show_seq(t: &SeqType) -> String {
    let Some(item) = &t.item else {
        return "empty-sequence()".into();
    };
    let occ = match t.occurrence {
        Occurrence::One => "",
        Occurrence::Optional => "?",
        Occurrence::ZeroOrMore => "*",
        Occurrence::OneOrMore => "+",
    };
    format!("{}{occ}", show(item))
}
