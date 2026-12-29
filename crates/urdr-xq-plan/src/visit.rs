//! Walking and rebuilding plans generically, so that rewrites (the index
//! rules) reach every operand of every operator.

use std::sync::Arc;

use crate::{
    Catch, Clause, ContextItemDecl, InlineFunction, LookupKey, NodeName, Op, OpKind, OrderSpec,
    TypeCase, UserFunction, VarSource, Window, WindowCondition,
};

fn name_op(name: &NodeName) -> Option<&Op> {
    match name {
        NodeName::Static(_) => None,
        NodeName::Computed { expr, .. } => Some(expr),
    }
}

fn map_name(name: NodeName, f: &mut impl FnMut(Op) -> Op) -> NodeName {
    match name {
        NodeName::Static(n) => NodeName::Static(n),
        NodeName::Computed { expr, namespaces } => NodeName::Computed {
            expr: Box::new(f(*expr)),
            namespaces,
        },
    }
}

/// The operands of `op`, including a range scan's fallback (which holds
/// a path scan) and a global variable's initializer.
pub(crate) fn children(op: &Op) -> Vec<&Op> {
    match &op.kind {
        OpKind::Empty
        | OpKind::Literal(_)
        | OpKind::ContextItem
        | OpKind::Position
        | OpKind::Last
        | OpKind::Root
        | OpKind::IndexScan { .. }
        | OpKind::LocalVariable(_)
        | OpKind::FunctionRef(_) => Vec::new(),
        OpKind::InlineFunction(f) => vec![&f.body],
        OpKind::Scope { body, .. }
        | OpKind::Compat { body, .. }
        | OpKind::Collation { body, .. } => {
            vec![body]
        }
        OpKind::MapConstructor(entries) => entries.iter().flat_map(|(k, v)| [k, v]).collect(),
        OpKind::ArrayConstructor { members, .. } => members.iter().collect(),
        OpKind::Lookup { base, key } => {
            let mut out: Vec<&Op> = base.iter().map(AsRef::as_ref).collect();
            if let LookupKey::Expr(e) = key {
                out.push(e);
            }
            out
        }
        OpKind::Program {
            functions,
            context_item,
            body,
            ..
        } => {
            let mut out: Vec<&Op> = functions.iter().filter_map(|f| f.body.as_deref()).collect();
            if let Some(v) = context_item.as_ref().and_then(|c| c.value.as_deref()) {
                out.push(v);
            }
            out.push(body);
            out
        }
        OpKind::UserCall { args, .. } => args.iter().collect(),
        OpKind::DynamicCall { function, args } => {
            let mut out = vec![function.as_ref()];
            out.extend(args);
            out
        }
        OpKind::PartialApply { function, args } => {
            let mut out = vec![function.as_ref()];
            out.extend(args.iter().flatten());
            out
        }
        OpKind::ElementConstructor {
            name,
            content,
            copy_base,
            ..
        } => {
            let mut out: Vec<&Op> = name_op(name).into_iter().collect();
            out.extend(content);
            out.extend(copy_base.as_deref());
            out
        }
        OpKind::AttributeConstructor { name, value } => {
            let mut out: Vec<&Op> = name_op(name).into_iter().collect();
            out.extend(value);
            out
        }
        OpKind::PiConstructor {
            target: name,
            value,
        }
        | OpKind::NamespaceConstructor {
            prefix: name,
            uri: value,
        } => {
            let mut out: Vec<&Op> = name_op(name).into_iter().collect();
            out.push(value);
            out
        }
        OpKind::DocumentConstructor {
            content, copy_base, ..
        } => {
            let mut out = vec![content.as_ref()];
            out.extend(copy_base.as_deref());
            out
        }
        OpKind::TextConstructor(e) | OpKind::CommentConstructor(e) => vec![e],
        OpKind::RangeScan { fallback, .. } => vec![fallback],
        // Not the fallback: its paths are the host's to answer.
        OpKind::FullTextScan { query, options, .. } => {
            let mut out = vec![query.as_ref()];
            out.extend(options.as_deref());
            out
        }
        OpKind::Sequence(ops) | OpKind::Concat(ops) | OpKind::Call { args: ops, .. } => {
            ops.iter().collect()
        }
        OpKind::AxisStep { predicates, .. } => predicates.iter().collect(),
        OpKind::Path { input, step } => vec![input, step],
        OpKind::Filter { input, predicate } => vec![input, predicate],
        OpKind::GeneralComparison { lhs, rhs, .. }
        | OpKind::ValueComparison { lhs, rhs, .. }
        | OpKind::Arithmetic { lhs, rhs, .. }
        | OpKind::SetOperation { lhs, rhs, .. }
        | OpKind::NodeComparison { lhs, rhs, .. }
        | OpKind::And(lhs, rhs)
        | OpKind::Or(lhs, rhs)
        | OpKind::Range(lhs, rhs)
        | OpKind::SimpleMap {
            input: lhs,
            mapping: rhs,
        } => vec![lhs, rhs],
        OpKind::Variable { source, .. } => match source {
            VarSource::External { default, .. } => default.iter().map(AsRef::as_ref).collect(),
            VarSource::Declared { value, .. } => vec![value],
        },
        OpKind::If {
            cond,
            then,
            otherwise,
        } => vec![cond, then, otherwise],
        OpKind::Flwor { clauses, ret } => {
            let mut out: Vec<&Op> = clauses.iter().flat_map(clause_children).collect();
            out.push(ret);
            out
        }
        OpKind::Quantified {
            bindings,
            satisfies,
            ..
        } => {
            let mut out: Vec<&Op> = bindings.iter().map(|(_, _, e)| e).collect();
            out.push(satisfies);
            out
        }
        OpKind::Unary { operand: e, .. }
        | OpKind::InstanceOf { input: e, .. }
        | OpKind::TreatAs { input: e, .. }
        | OpKind::Cast { input: e, .. }
        | OpKind::CastSchema { input: e, .. }
        | OpKind::Validate { input: e, .. }
        | OpKind::CastNumeric { input: e, .. }
        | OpKind::CastError { input: e, .. } => vec![e],
        OpKind::Switch {
            operand,
            cases,
            default,
        } => {
            let mut out = vec![operand.as_ref()];
            for (ops, ret) in cases {
                out.extend(ops);
                out.push(ret);
            }
            out.push(default);
            out
        }
        OpKind::Typeswitch {
            operand,
            cases,
            default,
            ..
        } => {
            let mut out = vec![operand.as_ref()];
            out.extend(cases.iter().map(|c| &c.ret));
            out.push(default);
            out
        }
        OpKind::TryCatch { body, catches } => {
            let mut out = vec![body.as_ref()];
            out.extend(catches.iter().map(|c| &c.body));
            out
        }
        OpKind::Insert { source, target, .. } => vec![source, target],
        OpKind::Delete(target) => vec![target],
        OpKind::FtScore(e) => vec![e],
        OpKind::FtContains {
            expr,
            selection,
            ignore,
        } => {
            let mut out = vec![expr.as_ref()];
            out.extend(selection.exprs());
            out.extend(ignore.as_deref());
            out
        }
        OpKind::ReplaceNode {
            target,
            replacement: other,
            ..
        }
        | OpKind::ReplaceValue {
            target,
            value: other,
        }
        | OpKind::Rename {
            target,
            name: other,
            ..
        }
        | OpKind::TransformWith {
            base: target,
            modify: other,
            ..
        } => vec![target, other],
        OpKind::CopyModify {
            copies,
            modify,
            ret,
            ..
        } => {
            let mut out: Vec<&Op> = copies.iter().map(|(_, e)| e).collect();
            out.push(modify);
            out.push(ret);
            out
        }
        OpKind::Put { node, uri } => vec![node, uri],
        OpKind::DeleteDocument { uri } => vec![uri],
        OpKind::RenameDocument { uri, to } => vec![uri, to],
        OpKind::InvokeUpdating { function, args } => {
            let mut out = vec![function.as_ref()];
            out.extend(args);
            out
        }
    }
}

pub(crate) fn clause_children(c: &Clause) -> Vec<&Op> {
    match c {
        Clause::For { input: e, .. } | Clause::Let { value: e, .. } | Clause::Where(e) => vec![e],
        Clause::OrderBy { specs, .. } => specs.iter().map(|s| &s.key).collect(),
        Clause::Window(w) => {
            let mut out = vec![&w.input, &w.start.when];
            out.extend(w.end.iter().map(|(_, e)| &e.when));
            out
        }
        Clause::Count(_) | Clause::GroupBy { .. } => Vec::new(),
    }
}

/// Rebuilds `op` with `f` applied to each of its operands. Scans are
/// leaves: their fallbacks are left alone.
pub(crate) fn map_children(op: Op, f: &mut impl FnMut(Op) -> Op) -> Op {
    let span = op.span;
    macro_rules! r {
        ($o:expr) => {
            Box::new(f(*$o))
        };
    }
    let kind = match op.kind {
        OpKind::Sequence(ops) => OpKind::Sequence(ops.into_iter().map(&mut *f).collect()),
        OpKind::FtContains {
            expr,
            selection,
            ignore,
        } => OpKind::FtContains {
            expr: r!(expr),
            selection: Box::new(selection.map(&mut *f)),
            ignore: ignore.map(|i| r!(i)),
        },
        OpKind::FtScore(e) => OpKind::FtScore(r!(e)),
        OpKind::Concat(ops) => OpKind::Concat(ops.into_iter().map(&mut *f).collect()),
        OpKind::Call { function, args } => OpKind::Call {
            function,
            args: args.into_iter().map(&mut *f).collect(),
        },
        OpKind::MapConstructor(entries) => {
            OpKind::MapConstructor(entries.into_iter().map(|(k, v)| (f(k), f(v))).collect())
        }
        OpKind::ArrayConstructor { members, curly } => OpKind::ArrayConstructor {
            members: members.into_iter().map(&mut *f).collect(),
            curly,
        },
        OpKind::Lookup { base, key } => OpKind::Lookup {
            base: base.map(|b| r!(b)),
            key: match key {
                LookupKey::Expr(e) => LookupKey::Expr(r!(e)),
                other => other,
            },
        },
        OpKind::UserCall { function, args } => OpKind::UserCall {
            function,
            args: args.into_iter().map(&mut *f).collect(),
        },
        OpKind::DynamicCall { function, args } => OpKind::DynamicCall {
            function: r!(function),
            args: args.into_iter().map(&mut *f).collect(),
        },
        OpKind::PartialApply { function, args } => OpKind::PartialApply {
            function: r!(function),
            args: args.into_iter().map(|a| a.map(&mut *f)).collect(),
        },
        OpKind::ElementConstructor {
            name,
            namespaces,
            inherited,
            content,
            copy,
            copy_base,
        } => OpKind::ElementConstructor {
            name: map_name(name, &mut *f),
            namespaces,
            inherited,
            content: content.into_iter().map(&mut *f).collect(),
            copy,
            copy_base: copy_base.map(|b| r!(b)),
        },
        OpKind::AttributeConstructor { name, value } => OpKind::AttributeConstructor {
            name: map_name(name, &mut *f),
            value: value.into_iter().map(&mut *f).collect(),
        },
        OpKind::PiConstructor { target, value } => OpKind::PiConstructor {
            target: map_name(target, &mut *f),
            value: r!(value),
        },
        OpKind::NamespaceConstructor { prefix, uri } => OpKind::NamespaceConstructor {
            prefix: map_name(prefix, &mut *f),
            uri: r!(uri),
        },
        OpKind::DocumentConstructor {
            content,
            copy,
            copy_base,
        } => OpKind::DocumentConstructor {
            content: r!(content),
            copy,
            copy_base: copy_base.map(|b| r!(b)),
        },
        OpKind::TextConstructor(e) => OpKind::TextConstructor(r!(e)),
        OpKind::CommentConstructor(e) => OpKind::CommentConstructor(r!(e)),
        OpKind::Scope { scope, body } => OpKind::Scope {
            scope,
            body: r!(body),
        },
        OpKind::Compat { xpath1, body } => OpKind::Compat {
            xpath1,
            body: r!(body),
        },
        OpKind::Collation { uri, body } => OpKind::Collation {
            uri,
            body: r!(body),
        },
        OpKind::InlineFunction(func) => OpKind::InlineFunction(Arc::new(InlineFunction {
            body: Arc::new(f((*func.body).clone())),
            ..(*func).clone()
        })),
        OpKind::Program {
            functions,
            default_collation,
            scope,
            base_uri,
            collations,
            context_item,
            body,
        } => OpKind::Program {
            default_collation,
            scope,
            base_uri,
            collations,
            context_item: context_item.map(|c| ContextItemDecl {
                value: c.value.map(|v| Box::new(f(*v))),
                ..c
            }),
            functions: functions
                .iter()
                .map(|u| UserFunction {
                    body: u.body.as_ref().map(|b| Arc::new(f((**b).clone()))),
                    ..u.clone()
                })
                .collect(),
            body: r!(body),
        },
        OpKind::AxisStep {
            axis,
            test,
            predicates,
        } => OpKind::AxisStep {
            axis,
            test,
            predicates: predicates.into_iter().map(&mut *f).collect(),
        },
        OpKind::Path { input, step } => OpKind::Path {
            input: r!(input),
            step: r!(step),
        },
        OpKind::Filter { input, predicate } => OpKind::Filter {
            input: r!(input),
            predicate: r!(predicate),
        },
        OpKind::GeneralComparison { op, lhs, rhs } => OpKind::GeneralComparison {
            op,
            lhs: r!(lhs),
            rhs: r!(rhs),
        },
        OpKind::ValueComparison { op, lhs, rhs } => OpKind::ValueComparison {
            op,
            lhs: r!(lhs),
            rhs: r!(rhs),
        },
        OpKind::Arithmetic { op, lhs, rhs } => OpKind::Arithmetic {
            op,
            lhs: r!(lhs),
            rhs: r!(rhs),
        },
        OpKind::SetOperation { op, lhs, rhs } => OpKind::SetOperation {
            op,
            lhs: r!(lhs),
            rhs: r!(rhs),
        },
        OpKind::NodeComparison { op, lhs, rhs } => OpKind::NodeComparison {
            op,
            lhs: r!(lhs),
            rhs: r!(rhs),
        },
        OpKind::And(a, b) => OpKind::And(r!(a), r!(b)),
        OpKind::Or(a, b) => OpKind::Or(r!(a), r!(b)),
        OpKind::Range(a, b) => OpKind::Range(r!(a), r!(b)),
        OpKind::SimpleMap { input, mapping } => OpKind::SimpleMap {
            input: r!(input),
            mapping: r!(mapping),
        },
        OpKind::Variable { name, source } => OpKind::Variable {
            name,
            source: match source {
                VarSource::External { ty, default } => VarSource::External {
                    ty,
                    default: default.map(|d| r!(d)),
                },
                VarSource::Declared { ty, value } => VarSource::Declared {
                    ty,
                    value: r!(value),
                },
            },
        },
        OpKind::If {
            cond,
            then,
            otherwise,
        } => OpKind::If {
            cond: r!(cond),
            then: r!(then),
            otherwise: r!(otherwise),
        },
        OpKind::Flwor { clauses, ret } => OpKind::Flwor {
            clauses: clauses
                .into_iter()
                .map(|c| map_clause(c, &mut *f))
                .collect(),
            ret: r!(ret),
        },
        OpKind::Quantified {
            every,
            bindings,
            satisfies,
        } => OpKind::Quantified {
            every,
            bindings: bindings.into_iter().map(|(v, t, e)| (v, t, f(e))).collect(),
            satisfies: r!(satisfies),
        },
        OpKind::Unary { negate, operand } => OpKind::Unary {
            negate,
            operand: r!(operand),
        },
        OpKind::InstanceOf { input, ty } => OpKind::InstanceOf {
            input: r!(input),
            ty,
        },
        OpKind::TreatAs { input, ty } => OpKind::TreatAs {
            input: r!(input),
            ty,
        },
        OpKind::Cast {
            input,
            target,
            optional,
            castable,
            list,
            namespaces,
        } => OpKind::Cast {
            input: r!(input),
            target,
            optional,
            castable,
            list,
            namespaces,
        },
        OpKind::Validate {
            input,
            mode,
            schemas,
        } => OpKind::Validate {
            input: r!(input),
            mode,
            schemas,
        },
        OpKind::CastSchema {
            input,
            target,
            optional,
            castable,
            namespaces,
        } => OpKind::CastSchema {
            input: r!(input),
            target,
            optional,
            castable,
            namespaces,
        },
        OpKind::CastNumeric {
            input,
            optional,
            castable,
        } => OpKind::CastNumeric {
            input: r!(input),
            optional,
            castable,
        },
        OpKind::CastError {
            input,
            optional,
            castable,
        } => OpKind::CastError {
            input: r!(input),
            optional,
            castable,
        },
        OpKind::Switch {
            operand,
            cases,
            default,
        } => OpKind::Switch {
            operand: r!(operand),
            cases: cases
                .into_iter()
                .map(|(ops, ret)| (ops.into_iter().map(&mut *f).collect(), f(ret)))
                .collect(),
            default: r!(default),
        },
        OpKind::Typeswitch {
            operand,
            cases,
            named,
            default_var,
            default,
        } => OpKind::Typeswitch {
            operand: r!(operand),
            named,
            cases: cases
                .into_iter()
                .map(|c| TypeCase { ret: f(c.ret), ..c })
                .collect(),
            default_var,
            default: r!(default),
        },
        OpKind::TryCatch { body, catches } => OpKind::TryCatch {
            body: r!(body),
            catches: catches
                .into_iter()
                .map(|c| Catch {
                    body: f(c.body),
                    ..c
                })
                .collect(),
        },
        OpKind::Insert {
            source,
            position,
            target,
            copy,
        } => OpKind::Insert {
            source: r!(source),
            position,
            target: r!(target),
            copy,
        },
        OpKind::Delete(target) => OpKind::Delete(r!(target)),
        OpKind::ReplaceNode {
            target,
            replacement,
            copy,
        } => OpKind::ReplaceNode {
            target: r!(target),
            replacement: r!(replacement),
            copy,
        },
        OpKind::ReplaceValue { target, value } => OpKind::ReplaceValue {
            target: r!(target),
            value: r!(value),
        },
        OpKind::Rename {
            target,
            name,
            namespaces,
            copy,
        } => OpKind::Rename {
            target: r!(target),
            name: r!(name),
            namespaces,
            copy,
        },
        OpKind::CopyModify {
            copies,
            modify,
            ret,
            copy,
        } => OpKind::CopyModify {
            copies: copies.into_iter().map(|(v, e)| (v, f(e))).collect(),
            modify: r!(modify),
            ret: r!(ret),
            copy,
        },
        OpKind::TransformWith { base, modify, copy } => OpKind::TransformWith {
            base: r!(base),
            modify: r!(modify),
            copy,
        },
        OpKind::Put { node, uri } => OpKind::Put {
            node: r!(node),
            uri: r!(uri),
        },
        OpKind::DeleteDocument { uri } => OpKind::DeleteDocument { uri: r!(uri) },
        OpKind::RenameDocument { uri, to } => OpKind::RenameDocument {
            uri: r!(uri),
            to: r!(to),
        },
        OpKind::InvokeUpdating { function, args } => OpKind::InvokeUpdating {
            function: r!(function),
            args: args.into_iter().map(&mut *f).collect(),
        },
        other => other,
    };
    Op::new(kind, span)
}

pub(crate) fn map_clause(c: Clause, f: &mut impl FnMut(Op) -> Op) -> Clause {
    match c {
        Clause::For {
            var,
            position,
            score,
            allowing_empty,
            ty,
            input,
        } => Clause::For {
            var,
            position,
            score,
            allowing_empty,
            ty,
            input: f(input),
        },
        Clause::Let { var, ty, value } => Clause::Let {
            var,
            ty,
            value: f(value),
        },
        Clause::Where(e) => Clause::Where(f(e)),
        Clause::Window(w) => {
            let Window {
                tumbling,
                var,
                ty,
                input,
                start,
                end,
            } = *w;
            Clause::Window(Box::new(Window {
                tumbling,
                var,
                ty,
                input: f(input),
                start: WindowCondition {
                    when: f(start.when),
                    ..start
                },
                end: end.map(|(only, e)| {
                    (
                        only,
                        WindowCondition {
                            when: f(e.when),
                            ..e
                        },
                    )
                }),
            }))
        }
        Clause::OrderBy { stable, specs } => Clause::OrderBy {
            stable,
            specs: specs
                .into_iter()
                .map(|s| OrderSpec { key: f(s.key), ..s })
                .collect(),
        },
        other => other,
    }
}

/// Whether `op` or any operator inside it satisfies `pred`.
pub fn any_operator(op: &Op, pred: &impl Fn(&Op) -> bool) -> bool {
    pred(op) || children(op).into_iter().any(|c| any_operator(c, pred))
}

/// Whether a module of the query has `declare revalidation strict` or
/// `lax` (XQuery Update 3.0, section 3.1): the documents it changes are
/// then validated whole.
pub fn revalidates(op: &Op) -> bool {
    any_operator(op, &|op| {
        matches!(&op.kind, OpKind::Program { scope, .. } | OpKind::Scope { scope, .. }
            if scope.revalidation.is_some())
    })
}

/// Whether the query may change existing nodes in place (XQuery Update):
/// an `insert`, `delete`, `replace`, `rename` or `invoke updating`
/// anywhere but in the `modify` clause of a `copy … modify` or
/// `transform with`, whose targets can only be the fresh copies
/// (`XUDY0014`). The bodies of declared functions count wherever they
/// are called from. A host that gives the query only part of a stored
/// document must then give it what the change needs around the changed
/// nodes too, or the whole document, since the changed document is built
/// from the tree the query saw.
pub fn changes_nodes_in_place(op: &Op) -> bool {
    match &op.kind {
        OpKind::Insert { .. }
        | OpKind::Delete(_)
        | OpKind::ReplaceNode { .. }
        | OpKind::ReplaceValue { .. }
        | OpKind::Rename { .. }
        | OpKind::InvokeUpdating { .. } => true,
        OpKind::CopyModify { copies, ret, .. } => {
            copies.iter().any(|(_, e)| changes_nodes_in_place(e)) || changes_nodes_in_place(ret)
        }
        OpKind::TransformWith { base, .. } => changes_nodes_in_place(base),
        _ => children(op).into_iter().any(changes_nodes_in_place),
    }
}
