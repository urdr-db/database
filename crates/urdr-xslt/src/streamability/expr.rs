//! Streamability of expressions, patterns and function calls (sections
//! 19.8.8 to 19.8.10).

use urdr_xq_syntax::ast::{
    Argument, ArrowTarget, Axis, BinaryOp, Clause, DirAttrPart, DirAttribute, DirContent, Expr,
    ExprKind, ItemType, KeySpecifier, KindTest, Literal, Name, NodeTest, PathRoot, SequenceType,
    Step, StepKind, StringPart,
};

use super::instr::{Analyzer, Category};
use super::{
    AccPlace, Binding, BuiltIn, Ctx, Operand, Posture, Ps, Sweep, UType, Usage, built_in, general,
    general_ps, type_adjusted, type_usage,
};
use crate::names::{FN_NS, XS_NS};

/// The namespace of a function name: unprefixed names are in the default
/// function namespace.
pub(super) fn fn_uri(n: &Name) -> &str {
    match (&n.uri, &n.prefix) {
        (Some(u), _) => u,
        (None, None) => FN_NS,
        (None, Some(_)) => "",
    }
}

/// The namespace of a variable name.
pub(super) fn var_uri(n: &Name) -> &str {
    n.uri.as_deref().unwrap_or("")
}

/// Built-in functions whose argument defaults to the context item, with
/// the arity of the defaulted form.
const CONTEXT_DEFAULTED: &[(&str, usize)] = &[
    ("base-uri", 0),
    ("data", 0),
    ("document-uri", 0),
    ("generate-id", 0),
    ("has-children", 0),
    ("local-name", 0),
    ("name", 0),
    ("namespace-uri", 0),
    ("nilled", 0),
    ("node-name", 0),
    ("normalize-space", 0),
    ("number", 0),
    ("path", 0),
    ("string", 0),
    ("string-length", 0),
    ("copy-of", 0),
    ("snapshot", 0),
    ("lang", 1),
    ("id", 1),
    ("idref", 1),
    ("element-with-id", 1),
    ("unparsed-entity-uri", 1),
    ("unparsed-entity-public-id", 1),
];

/// Whether a call on the built-in function `local` with `arity` arguments
/// depends on the focus.
fn focus_dependent(local: &str, arity: usize) -> bool {
    CONTEXT_DEFAULTED.contains(&(local, arity))
        || matches!(
            (local, arity),
            ("position" | "last" | "root", 0)
                | ("key", 2)
                | ("accumulator-before" | "accumulator-after", 1)
        )
}

/// Whether `t` is `document-node(element(...))` or
/// `document-node(schema-element(...))`.
fn document_element_test(t: &SequenceType) -> bool {
    matches!(
        t,
        SequenceType::Item(ItemType::Kind(KindTest::Document(Some(_))), _)
    )
}

/// The node kinds an axis reaches from a context of type `cit`, and the
/// node test keeps: the static type of an axis step (section 19.1.1).
pub(super) fn step_type(axis: Axis, test: &NodeTest, cit: UType) -> UType {
    let cit = cit.intersect(UType::NODES);
    if cit.is_empty() {
        return UType::NONE;
    }
    let content = UType::ELEMENT
        .union(UType::TEXT)
        .union(UType::COMMENT)
        .union(UType::PI);
    let down = if cit.meets(UType::PARENTS) {
        content
    } else {
        UType::NONE
    };
    let up = if cit == UType::DOCUMENT {
        UType::NONE
    } else {
        UType::PARENTS
    };
    let reach = match axis {
        Axis::SelfAxis => cit,
        Axis::Attribute if cit.meets(UType::ELEMENT) => UType::ATTRIBUTE,
        Axis::Namespace if cit.meets(UType::ELEMENT) => UType::NAMESPACE,
        Axis::Attribute | Axis::Namespace => UType::NONE,
        Axis::Child | Axis::Descendant => down,
        Axis::DescendantOrSelf => down.union(cit),
        Axis::FollowingSibling | Axis::PrecedingSibling | Axis::Following | Axis::Preceding => {
            if cit == UType::DOCUMENT {
                UType::NONE
            } else {
                content
            }
        }
        Axis::Parent | Axis::Ancestor => up,
        Axis::AncestorOrSelf => up.union(cit),
    };
    let tested = match test {
        NodeTest::Kind(k) => UType::kind(k),
        NodeTest::Name(_) => match axis {
            Axis::Attribute => UType::ATTRIBUTE,
            Axis::Namespace => UType::NAMESPACE,
            _ => UType::ELEMENT,
        },
    };
    reach.intersect(tested)
}

/// The posture and sweep of an axis step from the table of section
/// 19.8.8.11, before predicates.
fn axis_transition(posture: Posture, axis: Axis, elements: bool) -> (Posture, Sweep) {
    use Axis::*;
    use Posture::*;
    use Sweep::*;
    match (posture, axis) {
        (Climbing, SelfAxis | Parent | AncestorOrSelf | Ancestor)
        | (Striding | Crawling, Parent | AncestorOrSelf | Ancestor) => (Climbing, Motionless),
        (Climbing | Striding | Crawling, Attribute | Namespace) | (Striding, SelfAxis) => {
            (Striding, Motionless)
        }
        (Striding, Child) => (Striding, Consuming),
        (Striding, Descendant | DescendantOrSelf) if elements => (Crawling, Consuming),
        (Striding, Descendant | DescendantOrSelf) => (Striding, Consuming),
        (Crawling, SelfAxis) if elements => (Crawling, Motionless),
        (Crawling, SelfAxis) => (Striding, Motionless),
        _ => (Roaming, FreeRanging),
    }
}

/// The direct sub-expressions of `e`.
pub(super) fn children(e: &Expr) -> Vec<&Expr> {
    fn args(a: &[Argument]) -> impl Iterator<Item = &Expr> {
        a.iter().filter_map(|a| match a {
            Argument::Expr(e) => Some(e),
            Argument::Placeholder(_) => None,
        })
    }
    let mut out: Vec<&Expr> = Vec::new();
    match &e.kind {
        ExprKind::Sequence(v) | ExprKind::SquareArray(v) => out.extend(v),
        ExprKind::Literal(_)
        | ExprKind::VarRef(_)
        | ExprKind::ContextItem
        | ExprKind::NamedFunctionRef { .. }
        | ExprKind::DirComment(_)
        | ExprKind::DirPi { .. } => {}
        ExprKind::FunctionCall { args: a, .. } => out.extend(args(a)),
        ExprKind::InlineFunction { body, .. } => out.extend(body.as_deref()),
        ExprKind::Map(entries) => {
            for (k, v) in entries {
                out.push(k);
                out.push(v);
            }
        }
        ExprKind::CurlyArray(b)
        | ExprKind::Ordered(b)
        | ExprKind::Unordered(b)
        | ExprKind::CompDocument(b)
        | ExprKind::CompText(b)
        | ExprKind::CompComment(b) => out.extend(b.as_deref()),
        ExprKind::CompElement(_, b)
        | ExprKind::CompAttribute(_, b)
        | ExprKind::CompNamespace(_, b)
        | ExprKind::CompPi(_, b) => out.extend(b.as_deref()),
        ExprKind::UnaryLookup(k) => {
            if let KeySpecifier::Expr(k) = k {
                out.push(k);
            }
        }
        ExprKind::Lookup { base, key } => {
            out.push(base);
            if let KeySpecifier::Expr(k) = key {
                out.push(k);
            }
        }
        ExprKind::Filter { base, predicate } => {
            out.push(base);
            out.push(predicate);
        }
        ExprKind::DynamicCall { base, args: a } => {
            out.push(base);
            out.extend(args(a));
        }
        ExprKind::Path { steps, .. } => {
            for s in steps {
                match &s.kind {
                    StepKind::Axis { predicates, .. } => out.extend(predicates),
                    StepKind::Expr(e) => out.push(e),
                }
            }
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            out.push(lhs);
            out.push(rhs);
        }
        ExprKind::Unary { expr, .. } => out.push(expr),
        ExprKind::Arrow {
            base,
            target,
            args: a,
        } => {
            out.push(base);
            if let ArrowTarget::Expr(t) = target {
                out.push(t);
            }
            out.extend(args(a));
        }
        ExprKind::InstanceOf(x, _)
        | ExprKind::TreatAs(x, _)
        | ExprKind::CastableAs(x, _)
        | ExprKind::CastAs(x, _) => out.push(x),
        ExprKind::If {
            cond,
            then,
            otherwise,
        } => {
            out.push(cond);
            out.push(then);
            out.push(otherwise);
        }
        ExprKind::Switch {
            operand,
            cases,
            default,
        } => {
            out.push(operand);
            for c in cases {
                out.extend(&c.operands);
                out.push(&c.ret);
            }
            out.push(default);
        }
        ExprKind::Typeswitch {
            operand,
            cases,
            default,
            ..
        } => {
            out.push(operand);
            for c in cases {
                out.push(&c.ret);
            }
            out.push(default);
        }
        ExprKind::Quantified {
            bindings,
            satisfies,
            ..
        } => {
            out.extend(bindings.iter().map(|b| &b.2));
            out.push(satisfies);
        }
        ExprKind::Flwor { clauses, ret } => {
            for c in clauses {
                match c {
                    Clause::For(bs) => out.extend(bs.iter().map(|b| &b.expr)),
                    Clause::Let(bs) => out.extend(bs.iter().map(|b| &b.expr)),
                    Clause::Window(w) => {
                        out.push(&w.expr);
                        out.push(&w.start.when);
                        if let Some((_, end)) = &w.end {
                            out.push(&end.when);
                        }
                    }
                    Clause::Where(x) => out.push(x),
                    Clause::GroupBy(specs) => {
                        out.extend(specs.iter().filter_map(|s| s.expr.as_ref()))
                    }
                    Clause::OrderBy { specs, .. } => out.extend(specs.iter().map(|s| &s.expr)),
                    Clause::Count(_) => {}
                    Clause::ForScore { binding, .. } => out.push(&binding.expr),
                    Clause::LetScore { expr, .. } => out.push(expr),
                }
            }
            out.push(ret);
        }
        ExprKind::TryCatch { body, catches } => {
            out.extend(body.as_deref());
            out.extend(catches.iter().map(|c| &c.body));
        }
        ExprKind::Extension { body, .. } => out.extend(body.as_deref()),
        ExprKind::Validate { body, .. } => out.push(body),
        ExprKind::StringConstructor(parts) => {
            for p in parts {
                if let StringPart::Interpolation(Some(x)) = p {
                    out.push(x);
                }
            }
        }
        ExprKind::DirElement {
            attributes,
            content,
            ..
        } => {
            for a in attributes {
                let DirAttribute { value, .. } = a;
                for v in value {
                    if let DirAttrPart::Enclosed(Some(x)) = v {
                        out.push(x);
                    }
                }
            }
            for c in content {
                match c {
                    DirContent::Enclosed(Some(x)) | DirContent::Constructor(x) => out.push(x),
                    _ => {}
                }
            }
        }
        ExprKind::Insert { source, target, .. } => {
            out.push(source);
            out.push(target);
        }
        ExprKind::Delete { target, .. } => out.push(target),
        ExprKind::Replace {
            target,
            replacement,
            ..
        } => {
            out.push(target);
            out.push(replacement);
        }
        ExprKind::Rename { target, name } => {
            out.push(target);
            out.push(name);
        }
        ExprKind::CopyModify {
            bindings,
            modify,
            ret,
        } => {
            out.extend(bindings.iter().map(|b| &b.1));
            out.push(modify);
            out.push(ret);
        }
        ExprKind::TransformWith { base, modify } => {
            out.push(base);
            out.extend(modify.as_deref());
        }
        ExprKind::InvokeUpdating { function, args } => {
            out.push(function);
            out.extend(args);
        }
        ExprKind::FtContains { expr, ignore, .. } => {
            out.push(expr);
            out.extend(ignore.as_deref());
        }
    }
    out
}

/// Whether `e` contains (at any depth) a reference to a streaming
/// parameter in scope in `cx`.
pub(super) fn refers_to_streaming(e: &Expr, cx: &Ctx) -> bool {
    if let ExprKind::VarRef(n) = &e.kind
        && matches!(
            cx.vars.get(var_uri(n), &n.local),
            Some(Binding::Streaming(..))
        )
    {
        return true;
    }
    children(e).into_iter().any(|c| refers_to_streaming(c, cx))
}

/// Whether `e` calls `{fn}local` with `arity` arguments anywhere, unless
/// within a predicate when `skip_predicates`.
pub(super) fn calls(e: &Expr, names: &[(&str, usize)], skip_predicates: bool) -> bool {
    if let ExprKind::FunctionCall { name, args } = &e.kind
        && fn_uri(name) == FN_NS
        && names.contains(&(name.local.as_str(), args.len()))
    {
        return true;
    }
    if let ExprKind::NamedFunctionRef { name, arity } = &e.kind
        && fn_uri(name) == FN_NS
        && names
            .iter()
            .any(|(l, a)| *l == name.local && arity.parse::<usize>().ok() == Some(*a))
    {
        return true;
    }
    if skip_predicates {
        match &e.kind {
            ExprKind::Filter { base, .. } => return calls(base, names, true),
            ExprKind::Path { steps, .. } => {
                return steps.iter().any(|s| match &s.kind {
                    StepKind::Expr(x) => calls(x, names, true),
                    StepKind::Axis { .. } => false,
                });
            }
            _ => {}
        }
    }
    children(e)
        .into_iter()
        .any(|c| calls(c, names, skip_predicates))
}

/// Whether `e`, with its own focus, uses the focus: a context item
/// expression, an axis step or a call on a focus-dependent function, not
/// counting operands that set a focus of their own.
fn uses_focus(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::ContextItem | ExprKind::UnaryLookup(_) => true,
        ExprKind::Path { root, steps } => {
            *root != PathRoot::Relative
                || match steps.first().map(|s| &s.kind) {
                    Some(StepKind::Expr(x)) => uses_focus(x),
                    _ => true,
                }
        }
        ExprKind::Filter { base, .. } => uses_focus(base),
        ExprKind::Binary {
            op: BinaryOp::SimpleMap,
            lhs,
            ..
        } => uses_focus(lhs),
        ExprKind::InlineFunction { .. } => false,
        ExprKind::FunctionCall { name, args } => {
            (fn_uri(name) == FN_NS && focus_dependent(&name.local, args.len()))
                || children(e).into_iter().any(uses_focus)
        }
        _ => children(e).into_iter().any(uses_focus),
    }
}

impl Analyzer<'_> {
    /// The posture, sweep and static type of an outermost expression.
    pub(super) fn top(&self, e: &Expr, cx: &Ctx) -> Ps {
        self.expr(e, &cx.top())
    }

    /// The posture, sweep and static type of an expression.
    pub(super) fn expr(&self, e: &Expr, cx: &Ctx) -> Ps {
        self.expr_as(e, cx, false)
    }

    /// As [`Analyzer::expr`]; `predicate` says `e` is a predicate, whose
    /// arithmetic is numeric if it succeeds.
    fn expr_as(&self, e: &Expr, cx: &Ctx, predicate: bool) -> Ps {
        use Usage::*;
        let t = |x: &Expr| self.expr(x, cx);
        match &e.kind {
            ExprKind::Sequence(items) => {
                let ops: Vec<Operand> = items
                    .iter()
                    .map(|x| Operand::new(t(x), Transmission))
                    .collect();
                let ty = ops.iter().fold(UType::NONE, |a, o| a.union(o.ps.ty));
                general_ps(&ops, false, ty)
            }
            ExprKind::Literal(l) => Ps::grounded(match l {
                Literal::Integer(_) | Literal::Decimal(_) => UType::DECIMAL,
                Literal::Double(_) => UType::DOUBLE,
                Literal::String(_) => UType::STRING,
            }),
            ExprKind::VarRef(n) => match cx.vars.get(var_uri(n), &n.local) {
                Some(Binding::Plain(ty, _)) => Ps::grounded(*ty),
                Some(Binding::Streaming(p, s, ty)) => Ps::new(*p, *s, *ty),
                None => Ps::grounded(self.global_type(var_uri(n), &n.local)),
            },
            ExprKind::ContextItem => Ps::new(cx.posture, Sweep::Motionless, cx.ty),
            ExprKind::FunctionCall { name, args } => {
                let args: Vec<Option<&Expr>> = args
                    .iter()
                    .map(|a| match a {
                        Argument::Expr(x) => Some(x),
                        Argument::Placeholder(_) => None,
                    })
                    .collect();
                self.call(name, &args, cx)
            }
            ExprKind::NamedFunctionRef { name, arity } => {
                let arity = arity.parse().unwrap_or(0);
                if fn_uri(name) == FN_NS
                    && focus_dependent(&name.local, arity)
                    && cx.posture != Posture::Grounded
                {
                    Ps::roaming(UType::FUNCTION)
                } else {
                    Ps::grounded(UType::FUNCTION)
                }
            }
            ExprKind::InlineFunction { params, body, .. } => {
                let mut inner = cx.clone();
                for p in params {
                    inner.vars = inner.vars.bind(
                        var_uri(&p.name),
                        &p.name.local,
                        Binding::Plain(UType::ANY, None),
                    );
                }
                if body
                    .as_deref()
                    .is_some_and(|b| refers_to_streaming(b, &inner))
                {
                    Ps::roaming(UType::FUNCTION)
                } else {
                    Ps::grounded(UType::FUNCTION)
                }
            }
            ExprKind::Map(entries) => {
                let mut sweep = Sweep::Motionless;
                for (k, v) in entries {
                    let (p, s) = general(
                        &[
                            Operand::new(t(k), Absorption),
                            Operand::new(t(v), Navigation),
                        ],
                        false,
                    );
                    if p == Posture::Roaming || s == Sweep::FreeRanging {
                        return Ps::roaming(UType::FUNCTION);
                    }
                    sweep = sweep.max(s);
                }
                Ps::new(Posture::Grounded, sweep, UType::FUNCTION)
            }
            ExprKind::SquareArray(items) => {
                let ops: Vec<Operand> = items
                    .iter()
                    .map(|x| Operand::new(t(x), Navigation))
                    .collect();
                general_ps(&ops, false, UType::FUNCTION)
            }
            ExprKind::CurlyArray(b) => {
                let ops: Vec<Operand> = b.iter().map(|x| Operand::new(t(x), Navigation)).collect();
                general_ps(&ops, false, UType::FUNCTION)
            }
            ExprKind::UnaryLookup(key) => {
                let base = Ps::new(cx.posture, Sweep::Motionless, cx.ty);
                self.lookup(base, key, cx)
            }
            ExprKind::Lookup { base, key } => self.lookup(t(base), key, cx),
            ExprKind::Filter { base, predicate } => {
                let b = t(base);
                self.filter(b, predicate, cx)
            }
            ExprKind::DynamicCall { base, args } => {
                let args: Vec<&Expr> = args
                    .iter()
                    .filter_map(|a| match a {
                        Argument::Expr(x) => Some(x),
                        Argument::Placeholder(_) => None,
                    })
                    .collect();
                self.dynamic_call(base, &args, cx)
            }
            ExprKind::Path { root, steps } => self.path(*root, steps, cx),
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, cx, predicate),
            ExprKind::Unary { expr, .. } => {
                general_ps(&[Operand::new(t(expr), Absorption)], false, UType::NUMERIC)
            }
            ExprKind::Arrow { base, target, args } => {
                let mut all: Vec<Option<&Expr>> = vec![Some(base)];
                all.extend(args.iter().map(|a| match a {
                    Argument::Expr(x) => Some(x),
                    Argument::Placeholder(_) => None,
                }));
                match target {
                    ArrowTarget::Name(name) => self.call(name, &all, cx),
                    ArrowTarget::Expr(f) => {
                        let all: Vec<&Expr> = all.into_iter().flatten().collect();
                        self.dynamic_call(f, &all, cx)
                    }
                }
            }
            ExprKind::InstanceOf(x, ty) => {
                let u = if document_element_test(ty) {
                    Absorption
                } else {
                    Inspection
                };
                general_ps(&[Operand::new(t(x), u)], false, UType::BOOLEAN)
            }
            ExprKind::TreatAs(x, ty) => {
                let x = t(x);
                if document_element_test(ty) {
                    Ps::roaming(UType::of(ty))
                } else {
                    general_ps(&[Operand::new(x, Transmission)], false, UType::of(ty))
                }
            }
            ExprKind::CastableAs(x, _) => {
                general_ps(&[Operand::new(t(x), Absorption)], false, UType::BOOLEAN)
            }
            ExprKind::CastAs(x, st) => general_ps(
                &[Operand::new(t(x), Absorption)],
                false,
                UType::atomic(st.name.uri.as_deref().unwrap_or(XS_NS), &st.name.local),
            ),
            ExprKind::If {
                cond,
                then,
                otherwise,
            } => {
                let a = t(then);
                let b = t(otherwise);
                general_ps(
                    &[
                        Operand::new(t(cond), Inspection),
                        Operand::new(a, Transmission).choice(),
                        Operand::new(b, Transmission).choice(),
                    ],
                    false,
                    a.ty.union(b.ty),
                )
            }
            ExprKind::Quantified {
                bindings,
                satisfies,
                ..
            } => self.quantified(bindings, satisfies, cx),
            ExprKind::Flwor { clauses, ret } => self.flwor(clauses, ret, cx),
            // XQuery-only expressions do not occur in XPath; pass the
            // operands on.
            _ => {
                let ops: Vec<Operand> = children(e)
                    .into_iter()
                    .map(|x| Operand::new(t(x), Transmission))
                    .collect();
                general_ps(&ops, false, UType::ANY)
            }
        }
    }

    fn lookup(&self, base: Ps, key: &KeySpecifier, cx: &Ctx) -> Ps {
        let mut ops = vec![Operand::new(base, Usage::Inspection)];
        if let KeySpecifier::Expr(k) = key {
            ops.push(Operand::new(self.expr(k, cx), Usage::Absorption));
        }
        general_ps(&ops, false, UType::ANY)
    }

    /// A filter expression `B[P]` (section 19.8.8.12).
    fn filter(&self, b: Ps, predicate: &Expr, cx: &Ctx) -> Ps {
        if b.is_free() {
            return Ps::roaming(b.ty);
        }
        let p = self.expr_as(predicate, &cx.focus(b.posture, b.ty), true);
        if b.posture == Posture::Crawling && p.ty.within(UType::NUMERIC) && !uses_focus(predicate) {
            return Ps::new(Posture::Striding, b.sweep, b.ty);
        }
        if p.is_motionless() && !p.is_free() {
            return b;
        }
        Ps::roaming(b.ty)
    }

    fn binary(&self, op: BinaryOp, lhs: &Expr, rhs: &Expr, cx: &Ctx, predicate: bool) -> Ps {
        use BinaryOp::*;
        use Usage::*;
        let two = |u: Usage, ty: UType| {
            general_ps(
                &[
                    Operand::new(self.expr(lhs, cx), u),
                    Operand::new(self.expr(rhs, cx), u),
                ],
                false,
                ty,
            )
        };
        match op {
            Or | And => two(Inspection, UType::BOOLEAN),
            GenEq | GenNe | GenLt | GenLe | GenGt | GenGe | ValEq | ValNe | ValLt | ValLe
            | ValGt | ValGe => two(Absorption, UType::BOOLEAN),
            Is | Precedes | Follows => two(Inspection, UType::BOOLEAN),
            Concat => two(Absorption, UType::STRING),
            Range => two(Absorption, UType::DECIMAL),
            Add | Sub | Mul | Div | IDiv | Mod => two(
                Absorption,
                if predicate {
                    UType::NUMERIC
                } else {
                    UType::ATOMIC
                },
            ),
            Union | Intersect | Except => {
                let a = self.expr(lhs, cx);
                let b = self.expr(rhs, cx);
                let ty = match op {
                    Union => a.ty.union(b.ty),
                    Intersect => a.ty.intersect(b.ty),
                    _ => a.ty,
                };
                // Nodes of `A except B` and `A intersect B` are nodes of
                // `A`: with a motionless `B`, they keep the posture of `A`.
                if op != Union && b.is_motionless() && !b.is_free() && !a.is_free() {
                    return a.with_ty(ty);
                }
                // Nodes at one depth below the same start cannot contain
                // one another, so their union is striding, as the spec's note
                // on `(author | editor)` allows.
                if op == Union
                    && a.posture == Posture::Striding
                    && b.posture == Posture::Striding
                    && !a.is_free()
                    && !b.is_free()
                    && child_depth(lhs).is_some()
                    && child_depth(lhs) == child_depth(rhs)
                {
                    return Ps::new(Posture::Striding, a.sweep.max(b.sweep), ty);
                }
                union_rules(a, b).with_ty(ty)
            }
            SimpleMap => {
                let a = self.expr(lhs, cx);
                if a.is_free() {
                    return Ps::roaming(UType::ANY);
                }
                let b = self.expr(rhs, &cx.focus(a.posture, a.ty));
                Ps::new(b.posture, a.sweep.max(b.sweep), b.ty)
            }
        }
    }

    fn quantified(
        &self,
        bindings: &[(Name, Option<SequenceType>, Expr)],
        satisfies: &Expr,
        cx: &Ctx,
    ) -> Ps {
        let Some(((name, _, s), rest)) = bindings.split_first() else {
            return self.expr(satisfies, &cx.repeated());
        };
        let sp = self.expr(s, cx);
        let mut inner = cx.repeated();
        // Beyond the spec's rules (section 19.10): streamed nodes may be
        // tested one at a time when the test stays on each node, as
        // `exists(E[C])` with the node as the context item may. The
        // variable then stands for a streamed node the test may inspect.
        let streamed = matches!(sp.posture, Posture::Striding | Posture::Crawling) && !sp.is_free();
        let binding = if streamed {
            Binding::Streaming(Posture::Striding, Sweep::Motionless, sp.ty)
        } else {
            Binding::Plain(sp.ty, None)
        };
        inner.vars = inner.vars.bind(var_uri(name), &name.local, binding);
        let c = if rest.is_empty() {
            self.expr(satisfies, &inner)
        } else {
            self.quantified(rest, satisfies, &inner)
        };
        if streamed {
            return if c.is_grounded() && c.is_motionless() {
                Ps::new(Posture::Grounded, sp.sweep, UType::BOOLEAN)
            } else {
                Ps::roaming(UType::BOOLEAN)
            };
        }
        general_ps(
            &[
                Operand::new(sp, Usage::Navigation),
                Operand::new(c, Usage::Inspection).higher(),
            ],
            false,
            UType::BOOLEAN,
        )
    }

    fn flwor(&self, clauses: &[Clause], ret: &Expr, cx: &Ctx) -> Ps {
        // `for` and `let` bindings one at a time, innermost last.
        enum B<'a> {
            For(&'a Name, &'a Expr),
            Let(&'a Name, &'a Expr),
        }
        let mut bs = Vec::new();
        for c in clauses {
            match c {
                Clause::For(v) => bs.extend(v.iter().map(|b| B::For(&b.var, &b.expr))),
                Clause::Let(v) => bs.extend(v.iter().map(|b| B::Let(&b.var, &b.expr))),
                // Other clauses are XQuery only.
                _ => return Ps::roaming(UType::ANY),
            }
        }
        fn go(a: &Analyzer<'_>, bs: &[B<'_>], ret: &Expr, cx: &Ctx) -> Ps {
            let Some((b, rest)) = bs.split_first() else {
                return a.expr(ret, cx);
            };
            let (name, s, repeat) = match b {
                B::For(n, s) => (*n, *s, true),
                B::Let(n, s) => (*n, *s, false),
            };
            let sp = a.expr(s, cx);
            if repeat && !sp.is_grounded() {
                return Ps::roaming(UType::ANY);
            }
            let mut inner = if repeat { cx.repeated() } else { cx.clone() };
            inner.vars = inner
                .vars
                .bind(var_uri(name), &name.local, Binding::Plain(sp.ty, None));
            let r = go(a, rest, ret, &inner);
            let mut ro = Operand::new(r, Usage::Transmission);
            if repeat {
                ro = ro.higher();
            }
            general_ps(&[Operand::new(sp, Usage::Navigation), ro], false, r.ty)
        }
        go(self, &bs, ret, cx)
    }

    fn dynamic_call(&self, base: &Expr, args: &[&Expr], cx: &Ctx) -> Ps {
        let b = self.expr(base, cx);
        // The signature, when the function is a variable of a declared
        // function, map or array type.
        let declared = match &base.kind {
            ExprKind::VarRef(n) => match cx.vars.get(var_uri(n), &n.local) {
                Some(Binding::Plain(_, Some(t))) => Some(t.clone()),
                None => self.global_decl_type(var_uri(n), &n.local),
                _ => None,
            },
            _ => None,
        };
        let (usages, ret): (Vec<Usage>, UType) = match &declared {
            Some(SequenceType::Item(ItemType::Function { params, ret, .. }, _)) => (
                params.iter().map(|p| type_usage(Some(p))).collect(),
                UType::of(ret),
            ),
            Some(SequenceType::Item(
                ItemType::AnyMap | ItemType::Map(..) | ItemType::AnyArray | ItemType::Array(_),
                _,
            )) => (vec![Usage::Absorption; args.len()], UType::ANY),
            _ => (Vec::new(), UType::ANY),
        };
        let mut ops = vec![Operand::new(b, Usage::Inspection)];
        for (i, a) in args.iter().enumerate() {
            let u = usages.get(i).copied().unwrap_or(Usage::Navigation);
            ops.push(Operand::new(self.expr(a, cx), u));
        }
        general_ps(&ops, false, ret)
    }

    /// `root(X)`, and the root of a path starting with `/` (section
    /// 19.8.9.18).
    fn root_of(&self, x: Ps, cx: &Ctx) -> Ps {
        if x.posture == Posture::Striding && !x.ty.is_empty() && x.ty.within(UType::DOCUMENT) {
            return x.with_ty(UType::DOCUMENT);
        }
        // head((X)/ancestor-or-self::node())
        if x.is_free() {
            return Ps::roaming(UType::NODES);
        }
        let any = NodeTest::Kind(KindTest::AnyKind);
        let a = self.axis_step(Axis::AncestorOrSelf, &any, &[], &cx.focus(x.posture, x.ty));
        let path = Ps::new(a.posture, x.sweep.max(a.sweep), a.ty);
        general_ps(
            &[Operand::new(path, Usage::Transmission)],
            true,
            UType::PARENTS,
        )
    }

    /// A path expression (section 19.8.8.10).
    fn path(&self, root: PathRoot, steps: &[Step], cx: &Ctx) -> Ps {
        let any = NodeTest::Kind(KindTest::AnyKind);
        let mut left = match root {
            PathRoot::Relative => None,
            PathRoot::Root | PathRoot::RootDescendants => {
                let dot = Ps::new(cx.posture, Sweep::Motionless, cx.ty);
                let r = self.root_of(dot, cx).with_ty(UType::DOCUMENT);
                Some(if root == PathRoot::RootDescendants {
                    self.join(r, cx, root, &[], |c| {
                        self.axis_step(Axis::DescendantOrSelf, &any, &[], c)
                    })
                } else {
                    r
                })
            }
        };
        for (i, step) in steps.iter().enumerate() {
            let Some(mut l) = left else {
                left = Some(self.step(step, cx));
                continue;
            };
            if step.descendants {
                // `//child::x[p]` is `/descendant::x[p]` when no predicate
                // depends on position.
                if let StepKind::Axis {
                    axis: Axis::Child,
                    test,
                    predicates,
                } = &step.kind
                    && predicates.iter().all(|p| self.non_positional(p, cx))
                {
                    left = Some(self.join(l, cx, root, &steps[..=i], |c| {
                        self.axis_step(Axis::Descendant, test, predicates, c)
                    }));
                    continue;
                }
                l = self.join(l, cx, root, &steps[..i], |c| {
                    self.axis_step(Axis::DescendantOrSelf, &any, &[], c)
                });
            }
            left = Some(self.join(l, cx, root, &steps[..=i], |c| self.step(step, c)));
        }
        left.unwrap_or_else(|| Ps::grounded(UType::NONE))
    }

    /// Whether a predicate cannot depend on the position of the item it
    /// filters: it does not call `position()` or `last()` and cannot be
    /// a number.
    fn non_positional(&self, p: &Expr, cx: &Ctx) -> bool {
        !calls(p, &[("position", 0), ("last", 0)], true)
            && !self
                .expr_as(p, &cx.focus(Posture::Grounded, UType::NODES), true)
                .ty
                .meets(UType::NUMERIC)
    }

    /// `L/R`: `right` is evaluated with the focus `left` gives; `prefix`
    /// is the path so far, for the scanning-expression rule.
    fn join(
        &self,
        left: Ps,
        cx: &Ctx,
        root: PathRoot,
        prefix: &[Step],
        right: impl Fn(&Ctx) -> Ps,
    ) -> Ps {
        if left.is_free() {
            return Ps::roaming(UType::ANY);
        }
        let r = right(&cx.focus(left.posture, left.ty));
        let sweep = left.sweep.max(r.sweep);
        if r.posture == Posture::Roaming && self.scanning(root, prefix, cx) {
            let posture = if r.ty.meets(UType::ELEMENT) {
                Posture::Crawling
            } else {
                Posture::Striding
            };
            return Ps::new(posture, left.sweep.max(Sweep::Consuming), r.ty);
        }
        Ps::new(r.posture, sweep, r.ty)
    }

    /// Whether the path `root` `prefix` is a scanning expression: one that
    /// has the form of a motionless pattern.
    fn scanning(&self, root: PathRoot, prefix: &[Step], cx: &Ctx) -> bool {
        // `./p` selects what `p` does.
        let prefix = match prefix.split_first() {
            Some((first, rest))
                if root == PathRoot::Relative
                    && !rest.is_empty()
                    && matches!(&first.kind, StepKind::Expr(e) if e.kind == ExprKind::ContextItem) =>
            {
                rest
            }
            _ => prefix,
        };
        !prefix.is_empty() && self.path_pattern(root, prefix, cx)
    }

    fn step(&self, step: &Step, cx: &Ctx) -> Ps {
        match &step.kind {
            StepKind::Axis {
                axis,
                test,
                predicates,
            } => self.axis_step(*axis, test, predicates, cx),
            StepKind::Expr(e) => self.expr(e, cx),
        }
    }

    /// An axis step (section 19.8.8.11).
    pub(super) fn axis_step(
        &self,
        axis: Axis,
        test: &NodeTest,
        predicates: &[Expr],
        cx: &Ctx,
    ) -> Ps {
        let ty = step_type(axis, test, cx.ty);
        match cx.posture {
            Posture::Grounded => return Ps::grounded(ty),
            Posture::Roaming => return Ps::roaming(ty),
            _ => {}
        }
        if ty.is_empty() {
            return Ps::grounded(UType::NONE);
        }
        let (posture, sweep) = axis_transition(cx.posture, axis, ty.meets(UType::ELEMENT));
        if posture == Posture::Roaming {
            return Ps::roaming(ty);
        }
        let pcx = cx.focus(posture, ty);
        if cx.posture == Posture::Striding
            && matches!(axis, Axis::Descendant | Axis::DescendantOrSelf)
            && predicates
                .iter()
                .any(|p| self.expr_as(p, &pcx, true).ty.within(UType::NUMERIC) && !uses_focus(p))
        {
            return Ps::new(Posture::Striding, Sweep::Consuming, ty);
        }
        for p in predicates {
            let pp = self.expr_as(p, &pcx, true);
            if !pp.is_motionless() || pp.is_free() {
                return Ps::roaming(ty);
            }
        }
        Ps::new(posture, sweep, ty)
    }

    /// A call on a static function `name` (section 19.8.8.16).
    pub(super) fn call(&self, name: &Name, args: &[Option<&Expr>], cx: &Ctx) -> Ps {
        let uri = fn_uri(name);
        let local = name.local.as_str();
        if uri == XS_NS {
            let ops: Vec<Operand> = args
                .iter()
                .flatten()
                .map(|a| Operand::new(self.expr(a, cx), Usage::Absorption))
                .collect();
            return general_ps(&ops, false, UType::atomic(uri, local));
        }
        if let Some(f) = self.function(uri, local, args.len()) {
            return self.function_call(f, args, cx);
        }
        if let Some(b) = built_in(uri, local, args.len()) {
            if args.iter().any(Option::is_none) {
                // A partial application.
                if focus_dependent(local, args.len()) && cx.posture != Posture::Grounded {
                    return Ps::roaming(UType::FUNCTION);
                }
                let ops: Vec<Operand> = args
                    .iter()
                    .zip(b.usages)
                    .filter_map(|(a, u)| a.map(|a| Operand::new(self.expr(a, cx), *u)))
                    .collect();
                return general_ps(&ops, false, UType::FUNCTION);
            }
            let args: Vec<&Expr> = args.iter().flatten().copied().collect();
            if uri == FN_NS {
                return self.built_in_call(b, &args, cx);
            }
            return self.plain_call(b, &args, None, cx);
        }
        // An extension function: its streamability is implementation
        // defined; Urdr's own functions atomize their arguments.
        let ops: Vec<Operand> = args
            .iter()
            .flatten()
            .map(|a| Operand::new(self.expr(a, cx), Usage::Absorption))
            .collect();
        general_ps(&ops, false, UType::ANY)
    }

    /// A call on a built-in function by the general rules, with
    /// `context` as the operand for a defaulted context item argument.
    fn plain_call(&self, b: &BuiltIn, args: &[&Expr], context: Option<Ps>, cx: &Ctx) -> Ps {
        let mut ops: Vec<Operand> = args
            .iter()
            .zip(b.usages.iter().chain(std::iter::repeat(&Usage::Absorption)))
            .map(|(a, u)| Operand::new(self.expr(a, cx), *u))
            .collect();
        if let Some(c) = context {
            let u = b
                .usages
                .get(args.len())
                .copied()
                .unwrap_or(Usage::Inspection);
            ops.push(Operand::new(c, u));
        }
        let transmitted = ops
            .iter()
            .filter(|o| o.usage == Usage::Transmission)
            .fold(None, |a: Option<UType>, o| {
                Some(a.unwrap_or(UType::NONE).union(o.ps.ty))
            });
        let ty = transmitted.map_or(b.result, |t| b.result.intersect(t));
        general_ps(&ops, b.max_one, ty)
    }

    /// A call on a function in the `fn` namespace, with the special rules
    /// of section 19.8.9.
    fn built_in_call(&self, b: &BuiltIn, args: &[&Expr], cx: &Ctx) -> Ps {
        let dot = Ps::new(cx.posture, Sweep::Motionless, cx.ty);
        let n = args.len();
        match (b.local, n) {
            ("accumulator-after", 1) => self.accumulator_after(args[0], cx),
            ("accumulator-before", 1) => {
                if self.expr(args[0], cx).is_motionless() {
                    Ps::grounded(UType::ANY)
                } else {
                    Ps::roaming(UType::ANY)
                }
            }
            ("current", 0) => {
                if let Some(t) = cx.pattern {
                    return Ps::new(Posture::Climbing, Sweep::Motionless, t);
                }
                let (posture, ty) = cx.outer;
                if posture == Posture::Grounded {
                    Ps::grounded(ty)
                } else if cx.higher {
                    Ps::new(Posture::Climbing, Sweep::Motionless, ty)
                } else {
                    Ps::new(posture, Sweep::Motionless, ty)
                }
            }
            ("current-group", 0) => cx.group.unwrap_or_else(|| Ps::roaming(UType::ANY)),
            ("current-grouping-key" | "current-merge-key", 0) => Ps::grounded(UType::ATOMIC),
            ("current-merge-group", _) => Ps::grounded(UType::ANY),
            ("fold-left" | "fold-right" | "for-each" | "filter" | "for-each-pair", _) => {
                let f = args.last().copied();
                let params = f.and_then(inline_params);
                let params = params.as_deref();
                let mut ops = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    let u = if Some(*a) == f {
                        Usage::Inspection
                    } else {
                        match (b.local, i) {
                            ("fold-left", 0) => {
                                type_usage(params.and_then(|p| p.get(1)).copied().flatten())
                            }
                            ("fold-left" | "fold-right", 1) => b.usages[1],
                            ("fold-right", _) => Usage::Navigation,
                            _ => type_usage(params.and_then(|p| p.get(i)).copied().flatten()),
                        }
                    };
                    ops.push(Operand::new(self.expr(a, cx), u));
                }
                general_ps(&ops, false, UType::ANY)
            }
            ("last", 0) => {
                if matches!(
                    cx.posture,
                    Posture::Striding | Posture::Crawling | Posture::Roaming
                ) {
                    Ps::roaming(UType::DECIMAL)
                } else {
                    Ps::grounded(UType::DECIMAL)
                }
            }
            ("position", 0) => Ps::grounded(UType::DECIMAL),
            ("outermost", 1) => {
                let x = self.expr(args[0], cx);
                let ps = general_ps(
                    &[Operand::new(x, Usage::Transmission)],
                    false,
                    x.ty.intersect(UType::NODES),
                );
                if ps.posture == Posture::Crawling {
                    Ps {
                        posture: Posture::Striding,
                        ..ps
                    }
                } else {
                    ps
                }
            }
            ("root", 0) => self.root_of(dot, cx),
            ("root", 1) => {
                let x = self.expr(args[0], cx);
                self.root_of(x, cx)
            }
            _ => {
                if CONTEXT_DEFAULTED.contains(&(b.local, n))
                    && let Some(full) = built_in(FN_NS, b.local, n + 1)
                {
                    return self.plain_call(full, args, Some(dot), cx);
                }
                self.plain_call(b, args, None, cx)
            }
        }
    }

    /// `accumulator-after()` (section 19.8.9.1).
    fn accumulator_after(&self, name: &Expr, cx: &Ctx) -> Ps {
        let any = UType::ANY;
        if !self.expr(name, cx).is_motionless() {
            return Ps::roaming(any);
        }
        if cx.posture == Posture::Grounded || !cx.ty.meets(UType::PARENTS) {
            return Ps::grounded(any);
        }
        match cx.acc {
            AccPlace::Rule { end: false } | AccPlace::Outside | AccPlace::OtherFocus => {
                Ps::roaming(any)
            }
            AccPlace::Rule { end: true } | AccPlace::Sequence { after: true } => Ps::grounded(any),
            AccPlace::Sequence { after: false } => {
                Ps::new(Posture::Grounded, Sweep::Consuming, any)
            }
        }
    }

    /// A call on a stylesheet function (section 19.8.5).
    fn function_call(
        &self,
        f: &super::instr::Function<'_>,
        args: &[Option<&Expr>],
        cx: &Ctx,
    ) -> Ps {
        let ret = f.ret.map_or(UType::ANY, UType::of);
        if args.is_empty() {
            return Ps::grounded(ret);
        }
        let ps: Vec<Option<Ps>> = args.iter().map(|a| a.map(|a| self.expr(a, cx))).collect();
        let usage = |i: usize| type_usage(f.params.get(i).copied().flatten());
        if args.iter().any(Option::is_none) {
            // A partial application.
            if f.category != Category::Unclassified && ps[0].is_some_and(|p| !p.is_grounded()) {
                return Ps::roaming(UType::FUNCTION);
            }
            let ops: Vec<Operand> = ps
                .iter()
                .enumerate()
                .filter_map(|(i, p)| p.map(|p| Operand::new(p, usage(i))))
                .collect();
            return general_ps(&ops, false, UType::FUNCTION);
        }
        let ps: Vec<Ps> = ps.into_iter().flatten().collect();
        let rest = |first: Usage| -> Vec<Operand> {
            ps.iter()
                .enumerate()
                .map(|(i, p)| Operand::new(*p, if i == 0 { first } else { usage(i) }))
                .collect()
        };
        match f.category {
            Category::Unclassified => general_ps(&rest(usage(0)), false, ret),
            Category::Absorbing => {
                if ps[0].posture == Posture::Crawling {
                    return Ps::roaming(ret);
                }
                general_ps(&rest(Usage::Absorption), false, ret)
            }
            Category::Inspection => general_ps(&rest(Usage::Inspection), false, ret),
            Category::Filter => general_ps(
                &rest(Usage::Transmission),
                false,
                ret.intersect(ps[0].ty.union(UType::ATOMIC)),
            ),
            Category::ShallowDescent | Category::DeepDescent => {
                let t0 = f.params.first().copied().flatten();
                let p0 = type_adjusted(ps[0], t0);
                if !matches!(p0.posture, Posture::Striding | Posture::Grounded) {
                    return Ps::roaming(ret);
                }
                let others: Vec<Operand> = ps[1..]
                    .iter()
                    .enumerate()
                    .map(|(i, p)| Operand::new(*p, usage(i + 1)))
                    .collect();
                let (p1, s1) = general(&others, false);
                if p1 != Posture::Grounded
                    || p0.sweep == Sweep::FreeRanging
                    || s1 == Sweep::FreeRanging
                    || (p0.sweep == Sweep::Consuming && s1 == Sweep::Consuming)
                {
                    return Ps::roaming(ret);
                }
                if p0.posture == Posture::Grounded {
                    return Ps::new(Posture::Grounded, p0.sweep.max(s1), ret);
                }
                let posture = if f.category == Category::DeepDescent {
                    Posture::Crawling
                } else {
                    p0.posture
                };
                let t0 = t0.map_or(UType::ANY, UType::of);
                let sweep = if !t0.meets(UType::PARENTS) || !ps[0].ty.meets(UType::PARENTS) {
                    p0.sweep
                } else {
                    Sweep::Consuming
                };
                Ps::new(posture, sweep, ret)
            }
            Category::Ascent => {
                let (p0, s0) = general(&rest(Usage::Inspection), false);
                if p0 == Posture::Roaming || s0 != Sweep::Motionless {
                    Ps::roaming(ret)
                } else if ps[0].posture == Posture::Grounded {
                    // The rule asks whether P0 is grounded, but the general
                    // rules with an inspected argument never answer anything
                    // else, which would leave its last case (climbing) dead
                    // and let a caller navigate down from an ancestor the
                    // function returned. So the question is put to the first
                    // argument itself: only a node that is not streamed
                    // gives a grounded call.
                    Ps::grounded(ret)
                } else {
                    Ps::new(Posture::Climbing, Sweep::Motionless, ret)
                }
            }
        }
    }

    /// Whether a pattern is motionless (section 19.8.10).
    pub(super) fn pattern_motionless(&self, p: &Expr, cx: &Ctx) -> bool {
        if refers_to_streaming(p, cx) {
            return false;
        }
        let mut pcx = cx.clone();
        pcx.pattern = Some(self.match_type(p));
        self.pattern(p, &pcx)
    }

    fn pattern(&self, p: &Expr, cx: &Ctx) -> bool {
        match &p.kind {
            ExprKind::Binary {
                op: BinaryOp::Union | BinaryOp::Intersect | BinaryOp::Except,
                lhs,
                rhs,
            } => self.pattern(lhs, cx) && self.pattern(rhs, cx),
            ExprKind::Sequence(v) if v.len() == 1 => self.pattern(&v[0], cx),
            ExprKind::ContextItem => true,
            ExprKind::Filter { base, predicate } => {
                self.pattern(base, cx)
                    && self.pattern_predicate(predicate, self.match_type(base), cx)
            }
            ExprKind::Path { root, steps } => self.path_pattern(*root, steps, cx),
            // A step on its own, such as a kind test.
            _ => false,
        }
    }

    /// Whether `root` `steps` is a motionless path pattern.
    fn path_pattern(&self, root: PathRoot, steps: &[Step], cx: &Ctx) -> bool {
        let mut ty = if root == PathRoot::Relative {
            UType::ANY
        } else {
            UType::DOCUMENT
        };
        for s in steps {
            let StepKind::Axis {
                axis,
                test,
                predicates,
            } = &s.kind
            else {
                // A rooted path (`$v/x`, `doc(...)/x`) or an expression
                // step.
                return false;
            };
            if !matches!(
                axis,
                Axis::Child
                    | Axis::Descendant
                    | Axis::Attribute
                    | Axis::SelfAxis
                    | Axis::DescendantOrSelf
                    | Axis::Namespace
            ) {
                return false;
            }
            ty = pattern_step_type(*axis, test, if s.descendants { UType::ANY } else { ty });
            if !predicates.iter().all(|p| self.pattern_predicate(p, ty, cx)) {
                return false;
            }
        }
        true
    }

    /// Whether a top-level predicate of a pattern is motionless and not
    /// positional.
    fn pattern_predicate(&self, p: &Expr, ty: UType, cx: &Ctx) -> bool {
        if calls(
            p,
            &[("position", 0), ("last", 0), ("function-lookup", 2)],
            true,
        ) {
            return false;
        }
        let mut pcx = cx.focus(Posture::Striding, ty);
        pcx.outer = (Posture::Striding, ty);
        let ps = self.expr_as(p, &pcx, true);
        ps.is_motionless() && !ps.is_free() && !ps.ty.meets(UType::NUMERIC)
    }

    /// The match type of a pattern: the static type of its equivalent
    /// expression.
    pub(super) fn match_type(&self, p: &Expr) -> UType {
        match &p.kind {
            ExprKind::Binary { op, lhs, rhs } => {
                let (a, b) = (self.match_type(lhs), self.match_type(rhs));
                match op {
                    BinaryOp::Union => a.union(b),
                    BinaryOp::Intersect => a.intersect(b),
                    BinaryOp::Except => a,
                    _ => UType::ANY,
                }
            }
            ExprKind::Sequence(v) if v.len() == 1 => self.match_type(&v[0]),
            ExprKind::Path { root, steps } => {
                let mut ty = if *root == PathRoot::Relative {
                    UType::ANY
                } else {
                    UType::DOCUMENT
                };
                for s in steps {
                    ty = match &s.kind {
                        StepKind::Axis { axis, test, .. } => pattern_step_type(
                            *axis,
                            test,
                            if s.descendants { UType::ANY } else { ty },
                        ),
                        StepKind::Expr(_) => UType::NODES,
                    };
                }
                ty
            }
            ExprKind::VarRef(_) | ExprKind::FunctionCall { .. } => UType::NODES,
            _ => UType::ANY,
        }
    }
}

/// The static type of a step of a pattern: a document node test on the
/// child axis matches document nodes.
fn pattern_step_type(axis: Axis, test: &NodeTest, cit: UType) -> UType {
    if axis == Axis::Child
        && let NodeTest::Kind(KindTest::Document(_)) = test
    {
        return UType::DOCUMENT;
    }
    step_type(axis, test, cit)
}

/// The union rules for `|`, `intersect` and `except` (section 19.8.8.6).
fn union_rules(a: Ps, b: Ps) -> Ps {
    use Posture::*;
    if a.sweep == Sweep::FreeRanging || b.sweep == Sweep::FreeRanging {
        return Ps::roaming(UType::ANY);
    }
    if a.is_still() {
        return b;
    }
    if b.is_still() {
        return a;
    }
    let sweep = a.sweep.max(b.sweep);
    match (a.posture, b.posture) {
        (Climbing, Climbing) => Ps::new(Climbing, sweep, UType::ANY),
        (Striding | Crawling, Striding | Crawling) => Ps::new(Crawling, sweep, UType::ANY),
        _ => Ps::roaming(UType::ANY),
    }
}

/// For a path of child steps only, whether it starts at the root and how
/// many steps it has: the nodes it selects are all at that depth below
/// its start.
fn child_depth(e: &Expr) -> Option<(bool, usize)> {
    match &e.kind {
        ExprKind::Sequence(v) if v.len() == 1 => child_depth(&v[0]),
        ExprKind::Path { root, steps } => {
            let absolute = match root {
                PathRoot::Root => true,
                PathRoot::Relative => false,
                PathRoot::RootDescendants => return None,
            };
            steps
                .iter()
                .all(|s| {
                    !s.descendants
                        && matches!(
                            &s.kind,
                            StepKind::Axis {
                                axis: Axis::Child,
                                ..
                            }
                        )
                })
                .then_some((absolute, steps.len()))
        }
        _ => None,
    }
}

/// The declared parameter types of an inline function expression.
fn inline_params(e: &Expr) -> Option<Vec<Option<&SequenceType>>> {
    match &e.kind {
        ExprKind::InlineFunction { params, .. } => {
            Some(params.iter().map(|p| p.ty.as_ref()).collect())
        }
        _ => None,
    }
}
