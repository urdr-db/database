//! Lowering the analyzed syntax tree to plan operators.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{AtomicType, NodeKind};
use urdr_xq_syntax::ast::{
    self, BinaryOp, Expr, ExprKind, KindTest, Literal, Module, PathRoot, PrologDecl, StepKind,
};
use urdr_xsd_types::{Comparison, NoPrefixes};

use crate::{
    Axis, ItemTest, NodeTest, Occurrence, Op, OpKind, PlanError, SeqType, Span, VarName, VarSource,
};

type R<T = Op> = Result<T, PlanError>;

/// Lowers an analyzed main module to a plan.
///
/// The module must have passed `urdr-xq-analyze`, which resolves every name
/// to its namespace URI.
///
/// # Errors
/// `urdr:NIMP0001` for a construct the evaluator does not support yet, and
/// the errors of literal parsing (such as `FOAR0002` for an out-of-range
/// double literal).
pub fn lower(module: &Module) -> R {
    let mut l = Lower::default();
    for decl in &module.prolog {
        l.declaration(decl)?;
    }
    match &module.body {
        Some(body) => l.expr(body),
        None => Err(PlanError::not_implemented(
            "evaluating a library module",
            module.span,
        )),
    }
}

/// Lowering state: the global variables declared so far.
#[derive(Default)]
struct Lower {
    globals: HashMap<VarName, VarSource>,
}

fn var_name(n: &ast::Name) -> VarName {
    VarName {
        namespace: Arc::from(n.uri.as_deref().unwrap_or("")),
        local: Arc::from(n.local.as_str()),
    }
}

impl Lower {
    fn declaration(&mut self, decl: &PrologDecl) -> R<()> {
        match decl {
            // Resolved by the analyzer; nothing to do at run time.
            PrologDecl::Namespace { .. } | PrologDecl::DefaultNamespace { .. } => Ok(()),
            PrologDecl::Variable {
                annotations,
                name,
                ty,
                external,
                value,
                span,
            } => {
                if !annotations.is_empty() {
                    return Err(PlanError::not_implemented(
                        "annotations on a variable declaration",
                        *span,
                    ));
                }
                let ty = ty.as_ref().map(|t| seq_type(t, *span)).transpose()?;
                let value = value.as_ref().map(|v| self.boxed(v)).transpose()?;
                let source = match (external, value) {
                    (true, default) => VarSource::External { ty, default },
                    (false, Some(value)) => VarSource::Declared { ty, value },
                    // The parser requires a value for a non-external declaration.
                    (false, None) => VarSource::External { ty, default: None },
                };
                self.globals.insert(var_name(name), source);
                Ok(())
            }
            _ => Err(PlanError::not_implemented(
                "this prolog declaration",
                prolog_span(decl),
            )),
        }
    }

    fn boxed(&self, e: &Expr) -> R<Box<Op>> {
        self.expr(e).map(Box::new)
    }

    fn expr(&self, e: &Expr) -> R {
        let kind = match &e.kind {
            ExprKind::Sequence(items) if items.is_empty() => OpKind::Empty,
            ExprKind::Sequence(items) => {
                OpKind::Sequence(items.iter().map(|i| self.expr(i)).collect::<R<Vec<_>>>()?)
            }
            ExprKind::Literal(l) => OpKind::Literal(literal(l, e)?),
            ExprKind::ContextItem => OpKind::ContextItem,
            ExprKind::VarRef(n) => {
                let name = var_name(n);
                // A name the prolog does not declare was declared by the
                // host in the static context (the analyzer checked it).
                let source = self
                    .globals
                    .get(&name)
                    .cloned()
                    .unwrap_or(VarSource::External {
                        ty: None,
                        default: None,
                    });
                OpKind::Variable { name, source }
            }
            ExprKind::Path { root, steps } => return self.path(*root, steps, e),
            ExprKind::Filter { base, predicate } => OpKind::Filter {
                input: self.boxed(base)?,
                predicate: self.boxed(predicate)?,
            },
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, e)?,
            _ => {
                return Err(PlanError::not_implemented(
                    "this kind of expression",
                    e.span,
                ));
            }
        };
        Ok(Op::new(kind, e.span))
    }

    fn binary(&self, op: BinaryOp, lhs: &Expr, rhs: &Expr, e: &Expr) -> R<OpKind> {
        binary(op, self.boxed(lhs)?, self.boxed(rhs)?, e)
    }

    fn path(&self, root: PathRoot, steps: &[ast::Step], e: &Expr) -> R {
        path(root, steps, e, &|x| self.expr(x))
    }
}

fn literal(l: &Literal, e: &Expr) -> R<urdr_xdm::AtomicValue> {
    let (ty, text) = match l {
        Literal::String(s) => return Ok(urdr_xdm::AtomicValue::string(s.as_str())),
        Literal::Integer(s) => (AtomicType::Integer, s),
        Literal::Decimal(s) => (AtomicType::Decimal, s),
        Literal::Double(s) => (AtomicType::Double, s),
    };
    urdr_xsd_types::parse(ty, text, &NoPrefixes).map_err(|err| {
        PlanError::w3c(
            // A numeric literal the lexer accepted only fails by being out of range.
            if err.code() == "FORG0001" {
                "FOAR0002"
            } else {
                err.code()
            },
            err.message().to_owned(),
            e.span,
        )
    })
}

fn binary(op: BinaryOp, lhs: Box<Op>, rhs: Box<Op>, e: &Expr) -> R<OpKind> {
    let (general, c) = match op {
        BinaryOp::And => return Ok(OpKind::And(lhs, rhs)),
        BinaryOp::Or => return Ok(OpKind::Or(lhs, rhs)),
        BinaryOp::GenEq => (true, Comparison::Eq),
        BinaryOp::GenNe => (true, Comparison::Ne),
        BinaryOp::GenLt => (true, Comparison::Lt),
        BinaryOp::GenLe => (true, Comparison::Le),
        BinaryOp::GenGt => (true, Comparison::Gt),
        BinaryOp::GenGe => (true, Comparison::Ge),
        BinaryOp::ValEq => (false, Comparison::Eq),
        BinaryOp::ValNe => (false, Comparison::Ne),
        BinaryOp::ValLt => (false, Comparison::Lt),
        BinaryOp::ValLe => (false, Comparison::Le),
        BinaryOp::ValGt => (false, Comparison::Gt),
        BinaryOp::ValGe => (false, Comparison::Ge),
        other => {
            return Err(PlanError::not_implemented(
                format!("the '{}' operator", other.symbol()),
                e.span,
            ));
        }
    };
    Ok(if general {
        OpKind::GeneralComparison { op: c, lhs, rhs }
    } else {
        OpKind::ValueComparison { op: c, lhs, rhs }
    })
}

fn any_node_step(axis: Axis, span: Span) -> Op {
    Op::new(
        OpKind::AxisStep {
            axis,
            test: NodeTest::AnyKind,
            predicates: Vec::new(),
        },
        span,
    )
}

/// Joins `input/step`, merging `descendant-or-self::node()/child::T` into
/// `descendant::T` where that cannot change the result.
fn join(input: Option<Op>, step: Op) -> Op {
    let Some(input) = input else {
        return step;
    };
    let span = input.span.to(step.span);
    if let OpKind::Path {
        input: inner,
        step: dos,
    } = &input.kind
        && matches!(
            &dos.kind,
            OpKind::AxisStep {
                axis: Axis::DescendantOrSelf,
                test: NodeTest::AnyKind,
                predicates,
            } if predicates.is_empty()
        )
        && let OpKind::AxisStep {
            axis: Axis::Child,
            test,
            predicates,
        } = &step.kind
        && predicates.iter().all(|p| p.kind.is_boolean())
    {
        let merged = Op::new(
            OpKind::AxisStep {
                axis: Axis::Descendant,
                test: test.clone(),
                predicates: predicates.clone(),
            },
            step.span,
        );
        return Op::new(
            OpKind::Path {
                input: inner.clone(),
                step: Box::new(merged),
            },
            span,
        );
    }
    Op::new(
        OpKind::Path {
            input: Box::new(input),
            step: Box::new(step),
        },
        span,
    )
}

fn path(root: PathRoot, steps: &[ast::Step], e: &Expr, expr: &dyn Fn(&Expr) -> R) -> R {
    let root_span = Span::new(e.span.start as usize, e.span.start as usize + 1);
    let mut acc = match root {
        PathRoot::Relative => None,
        PathRoot::Root => Some(Op::new(OpKind::Root, root_span)),
        PathRoot::RootDescendants => Some(join(
            Some(Op::new(OpKind::Root, root_span)),
            any_node_step(Axis::DescendantOrSelf, root_span),
        )),
    };
    for (i, s) in steps.iter().enumerate() {
        if s.descendants && i > 0 {
            acc = Some(join(acc, any_node_step(Axis::DescendantOrSelf, s.span)));
        }
        let op = match &s.kind {
            StepKind::Expr(inner) => expr(inner)?,
            StepKind::Axis {
                axis,
                test,
                predicates,
            } => {
                let axis = lower_axis(*axis, s.span)?;
                Op::new(
                    OpKind::AxisStep {
                        axis,
                        test: node_test(test, axis, s.span)?,
                        predicates: predicates.iter().map(expr).collect::<R<Vec<_>>>()?,
                    },
                    s.span,
                )
            }
        };
        acc = Some(join(acc, op));
    }
    acc.ok_or_else(|| PlanError::not_implemented("an empty path", e.span))
}

fn lower_axis(axis: ast::Axis, span: Span) -> R<Axis> {
    Ok(match axis {
        ast::Axis::Child => Axis::Child,
        ast::Axis::Descendant => Axis::Descendant,
        ast::Axis::Attribute => Axis::Attribute,
        ast::Axis::SelfAxis => Axis::SelfAxis,
        ast::Axis::DescendantOrSelf => Axis::DescendantOrSelf,
        ast::Axis::FollowingSibling => Axis::FollowingSibling,
        ast::Axis::Following => Axis::Following,
        ast::Axis::Parent => Axis::Parent,
        ast::Axis::Ancestor => Axis::Ancestor,
        ast::Axis::PrecedingSibling => Axis::PrecedingSibling,
        ast::Axis::Preceding => Axis::Preceding,
        ast::Axis::AncestorOrSelf => Axis::AncestorOrSelf,
        ast::Axis::Namespace => return Err(PlanError::not_implemented("the namespace axis", span)),
    })
}

fn name_test(test: &ast::NameTest, kind: NodeKind, span: Span) -> R<NodeTest> {
    let (namespace, local) = match test {
        ast::NameTest::Name(n) => (
            Some(Arc::from(n.uri.as_deref().unwrap_or(""))),
            Some(Arc::from(n.local.as_str())),
        ),
        ast::NameTest::Any => (None, None),
        ast::NameTest::Local(l) => (None, Some(Arc::from(l.as_str()))),
        ast::NameTest::Uri(u) => (Some(Arc::from(u.as_str())), None),
        ast::NameTest::Prefix(_) => {
            return Err(PlanError::not_implemented("a 'prefix:*' name test", span));
        }
    };
    Ok(NodeTest::Name {
        kind,
        namespace,
        local,
    })
}

fn node_test(test: &ast::NodeTest, axis: Axis, span: Span) -> R<NodeTest> {
    match test {
        ast::NodeTest::Name(n) => name_test(n, axis.principal_kind(), span),
        ast::NodeTest::Kind(k) => kind_test(k, span),
    }
}

fn kind_test(test: &KindTest, span: Span) -> R<NodeTest> {
    Ok(match test {
        KindTest::AnyKind => NodeTest::AnyKind,
        KindTest::Document(None) => NodeTest::Kind(NodeKind::Document),
        KindTest::Element {
            name: None,
            ty: None,
        } => NodeTest::Kind(NodeKind::Element),
        KindTest::Element {
            name: Some(n),
            ty: None,
        } => name_test(n, NodeKind::Element, span)?,
        KindTest::Attribute {
            name: None,
            ty: None,
        } => NodeTest::Kind(NodeKind::Attribute),
        KindTest::Attribute {
            name: Some(n),
            ty: None,
        } => name_test(n, NodeKind::Attribute, span)?,
        KindTest::Pi(None) => NodeTest::Kind(NodeKind::ProcessingInstruction),
        KindTest::Pi(Some(t)) => NodeTest::Pi(Arc::from(t.as_str())),
        KindTest::Comment => NodeTest::Kind(NodeKind::Comment),
        KindTest::Text => NodeTest::Kind(NodeKind::Text),
        KindTest::NamespaceNode => NodeTest::Kind(NodeKind::Namespace),
        _ => return Err(PlanError::not_implemented("this kind test", span)),
    })
}

fn seq_type(t: &ast::SequenceType, span: Span) -> R<SeqType> {
    Ok(match t {
        ast::SequenceType::Empty => SeqType {
            item: None,
            occurrence: Occurrence::Optional,
        },
        ast::SequenceType::Item(item, occ) => SeqType {
            item: Some(item_test(item, span)?),
            occurrence: match occ {
                ast::Occurrence::One => Occurrence::One,
                ast::Occurrence::Optional => Occurrence::Optional,
                ast::Occurrence::ZeroOrMore => Occurrence::ZeroOrMore,
                ast::Occurrence::OneOrMore => Occurrence::OneOrMore,
            },
        },
    })
}

fn item_test(t: &ast::ItemType, span: Span) -> R<ItemTest> {
    Ok(match t {
        ast::ItemType::AnyItem => ItemTest::Any,
        ast::ItemType::Kind(k) => ItemTest::Node(kind_test(k, span)?),
        ast::ItemType::Atomic(n) if n.uri.as_deref() == Some(XS) => {
            match AtomicType::from_local_name(&n.local) {
                Some(ty) => ItemTest::Atomic(ty),
                None => {
                    return Err(PlanError::not_implemented(
                        format!("the type xs:{}", n.local),
                        span,
                    ));
                }
            }
        }
        ast::ItemType::AnyMap => ItemTest::AnyMap,
        ast::ItemType::AnyArray => ItemTest::AnyArray,
        ast::ItemType::AnyFunction(a) if a.is_empty() => ItemTest::AnyFunction,
        _ => return Err(PlanError::not_implemented("this item type", span)),
    })
}

/// The XML Schema namespace.
const XS: &str = "http://www.w3.org/2001/XMLSchema";

fn prolog_span(decl: &PrologDecl) -> Span {
    match decl {
        PrologDecl::DefaultNamespace { span, .. }
        | PrologDecl::BoundarySpace { span, .. }
        | PrologDecl::DefaultCollation { span, .. }
        | PrologDecl::BaseUri { span, .. }
        | PrologDecl::Construction { span, .. }
        | PrologDecl::OrderingMode { span, .. }
        | PrologDecl::EmptyOrder { span, .. }
        | PrologDecl::CopyNamespaces { span, .. }
        | PrologDecl::DecimalFormat { span, .. }
        | PrologDecl::Namespace { span, .. }
        | PrologDecl::SchemaImport { span, .. }
        | PrologDecl::ModuleImport { span, .. }
        | PrologDecl::ContextItem { span, .. }
        | PrologDecl::Variable { span, .. }
        | PrologDecl::Function { span, .. }
        | PrologDecl::Option { span, .. } => *span,
    }
}
