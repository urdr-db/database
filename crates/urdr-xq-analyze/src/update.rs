//! The static rules of the XQuery Update Facility 3.0 (section 2.4.1 of the
//! Note): which expressions are *updating*, *simple* or *vacuous*, and
//! where each may appear.
//!
//! An updating expression (`insert`, `delete`, `replace`, `rename`, a call
//! of an `%updating` function, `invoke updating`) produces changes instead
//! of a value. A vacuous expression (`()`, a call of `fn:error`) produces
//! neither, so it may stand where either is expected. Every operand of every
//! other expression must be simple (`XUST0001`), except the branches of
//! conditional expressions and the operands of the comma operator, which may
//! be updating or vacuous all together; the `modify` clause of a copy
//! expression must be updating or vacuous (`XUST0002`).
//!
//! The rules run after name resolution, so every name in the tree has its
//! namespace URI.

use std::collections::HashSet;

use urdr_xq_syntax::Span;
use urdr_xq_syntax::ast::*;

use crate::error::StaticError;
use crate::names::{ExpandedName, ns};

type R<T = ()> = Result<T, StaticError>;

/// What kind of result an expression has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Category {
    /// A value and no changes.
    Simple,
    /// Changes and the empty sequence.
    Updating,
    /// The empty sequence or an error: neither a value nor changes.
    Vacuous,
}

use Category::{Simple, Updating, Vacuous};

/// Whether `annotations` include `%updating`.
pub(crate) fn is_updating(annotations: &[Annotation]) -> bool {
    annotations
        .iter()
        .any(|a| a.name.uri.as_deref() == Some(ns::XQUERY) && a.name.local == "updating")
}

fn expanded(name: &Name) -> ExpandedName {
    ExpandedName::new(name.uri.clone().unwrap_or_default(), name.local.clone())
}

/// The `%updating` functions declared in `modules`, by name and arity.
pub(crate) fn updating_functions<'m>(
    modules: impl IntoIterator<Item = &'m Module>,
) -> HashSet<(ExpandedName, usize)> {
    let mut out = HashSet::new();
    for m in modules {
        for d in &m.prolog {
            if let PrologDecl::Function {
                annotations,
                name,
                params,
                ..
            } = d
                && is_updating(annotations)
            {
                out.insert((expanded(name), params.len()));
            }
        }
    }
    out
}

/// Checks the update rules on one module: its declarations and, for a main
/// module, its body, which may be updating.
pub(crate) fn check_module(module: &Module, updating: &HashSet<(ExpandedName, usize)>) -> R {
    let rules = Rules { updating };
    for d in &module.prolog {
        match d {
            PrologDecl::Function {
                annotations,
                ret,
                body,
                span,
                ..
            } => {
                if is_updating(annotations) {
                    if ret.is_some() {
                        return err(
                            "XUST0028",
                            *span,
                            "an updating function cannot declare a return type",
                        );
                    }
                    if let Some(b) = body {
                        rules.updating_or_vacuous(b)?;
                    }
                } else if let Some(b) = body {
                    rules.simple(b)?;
                }
            }
            PrologDecl::Variable { value: Some(v), .. }
            | PrologDecl::ContextItem { value: Some(v), .. } => rules.simple(v)?,
            _ => {}
        }
    }
    if let Some(body) = &module.body {
        rules.expr(body)?;
    }
    Ok(())
}

fn err<T>(code: &'static str, span: Span, message: impl Into<String>) -> R<T> {
    Err(StaticError::new(code, message, span))
}

struct Rules<'a> {
    updating: &'a HashSet<(ExpandedName, usize)>,
}

impl Rules<'_> {
    /// `e` must not be updating (`XUST0001`).
    fn simple(&self, e: &Expr) -> R {
        if self.expr(e)? == Updating {
            return err(
                "XUST0001",
                e.span,
                "an updating expression is not allowed here",
            );
        }
        Ok(())
    }

    fn simple_opt(&self, e: &Option<Box<Expr>>) -> R {
        match e {
            Some(e) => self.simple(e),
            None => Ok(()),
        }
    }

    fn simple_all<'e>(&self, es: impl IntoIterator<Item = &'e Expr>) -> R {
        for e in es {
            self.simple(e)?;
        }
        Ok(())
    }

    fn args(&self, args: &[Argument]) -> R {
        self.simple_all(args.iter().filter_map(|a| match a {
            Argument::Expr(e) => Some(e),
            Argument::Placeholder(_) => None,
        }))
    }

    /// `e` must be updating or vacuous (`XUST0002`).
    fn updating_or_vacuous(&self, e: &Expr) -> R {
        if self.expr(e)? == Simple {
            return err(
                "XUST0002",
                e.span,
                "a simple expression is not allowed here: an updating expression or () is required",
            );
        }
        Ok(())
    }

    /// The category of branches, of which all are updating or vacuous, or
    /// none is updating (`XUST0001`).
    fn branches<'e>(&self, es: impl IntoIterator<Item = &'e Expr>) -> R<Category> {
        let mut updating = None;
        let mut simple = None;
        for e in es {
            match self.expr(e)? {
                Updating => updating = updating.or(Some(e.span)),
                Simple => simple = simple.or(Some(e.span)),
                Vacuous => {}
            }
        }
        match (updating, simple) {
            (Some(_), Some(s)) => err(
                "XUST0001",
                s,
                "a simple expression cannot be combined with an updating one",
            ),
            (Some(_), None) => Ok(Updating),
            (None, Some(_)) => Ok(Simple),
            (None, None) => Ok(Vacuous),
        }
    }

    fn body_opt(&self, e: &Option<Box<Expr>>) -> R<Category> {
        match e {
            Some(e) => self.expr(e),
            None => Ok(Vacuous),
        }
    }

    fn function_call(&self, name: &Name, args: &[Argument]) -> R<Category> {
        self.args(args)?;
        let n = expanded(name);
        if args.iter().any(|a| matches!(a, Argument::Placeholder(_))) {
            // A partial application makes a function item, a value.
            return Ok(Simple);
        }
        if n.ns == ns::FN && n.local == "error" {
            return Ok(Vacuous);
        }
        if updating_builtin(&n, args.len()) {
            return Ok(Updating);
        }
        if self.updating.contains(&(n, args.len())) {
            return Ok(Updating);
        }
        Ok(Simple)
    }

    #[allow(clippy::too_many_lines)]
    fn expr(&self, e: &Expr) -> R<Category> {
        match &e.kind {
            ExprKind::Sequence(items) => self.branches(items),
            ExprKind::Literal(_)
            | ExprKind::VarRef(_)
            | ExprKind::ContextItem
            | ExprKind::NamedFunctionRef { .. }
            | ExprKind::DirComment(_)
            | ExprKind::DirPi { .. } => Ok(Simple),
            ExprKind::FunctionCall { name, args } => self.function_call(name, args),
            ExprKind::InlineFunction {
                annotations, body, ..
            } => {
                if is_updating(annotations) {
                    if let Some(b) = body {
                        self.updating_or_vacuous(b)?;
                    }
                } else {
                    self.simple_opt(body)?;
                }
                Ok(Simple)
            }
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.simple(k)?;
                    self.simple(v)?;
                }
                Ok(Simple)
            }
            ExprKind::SquareArray(items) => {
                self.simple_all(items)?;
                Ok(Simple)
            }
            ExprKind::CurlyArray(body)
            | ExprKind::CompDocument(body)
            | ExprKind::CompText(body)
            | ExprKind::CompComment(body) => {
                self.simple_opt(body)?;
                Ok(Simple)
            }
            ExprKind::Ordered(body) | ExprKind::Unordered(body) => self.body_opt(body),
            ExprKind::Extension { body, .. } => self.body_opt(body),
            ExprKind::UnaryLookup(k) => {
                self.key(k)?;
                Ok(Simple)
            }
            ExprKind::Lookup { base, key } => {
                self.simple(base)?;
                self.key(key)?;
                Ok(Simple)
            }
            ExprKind::Filter { base, predicate } => {
                self.simple(base)?;
                self.simple(predicate)?;
                Ok(Simple)
            }
            ExprKind::DynamicCall { base, args } => {
                self.simple(base)?;
                self.args(args)?;
                Ok(Simple)
            }
            ExprKind::Path { steps, .. } => {
                for s in steps {
                    match &s.kind {
                        StepKind::Axis { predicates, .. } => self.simple_all(predicates)?,
                        StepKind::Expr(e) => self.simple(e)?,
                    }
                }
                Ok(Simple)
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.simple(lhs)?;
                self.simple(rhs)?;
                Ok(Simple)
            }
            ExprKind::Unary { expr, .. } => {
                self.simple(expr)?;
                Ok(Simple)
            }
            ExprKind::Arrow { base, target, args } => {
                self.simple(base)?;
                match target {
                    ArrowTarget::Name(name) => {
                        // `b => f(a)` calls `f(b, a)`.
                        let mut all = Vec::with_capacity(args.len() + 1);
                        all.push(Argument::Expr((**base).clone()));
                        all.extend(args.iter().cloned());
                        self.function_call(name, &all)
                    }
                    ArrowTarget::Expr(f) => {
                        self.simple(f)?;
                        self.args(args)?;
                        Ok(Simple)
                    }
                }
            }
            ExprKind::InstanceOf(x, _)
            | ExprKind::TreatAs(x, _)
            | ExprKind::CastableAs(x, _)
            | ExprKind::CastAs(x, _) => {
                self.simple(x)?;
                Ok(Simple)
            }
            ExprKind::If {
                cond,
                then,
                otherwise,
            } => {
                self.simple(cond)?;
                self.branches([&**then, &**otherwise])
            }
            ExprKind::Switch {
                operand,
                cases,
                default,
            } => {
                self.simple(operand)?;
                for c in cases {
                    self.simple_all(&c.operands)?;
                }
                self.branches(cases.iter().map(|c| &c.ret).chain([&**default]))
            }
            ExprKind::Typeswitch {
                operand,
                cases,
                default,
                ..
            } => {
                self.simple(operand)?;
                self.branches(cases.iter().map(|c| &c.ret).chain([&**default]))
            }
            ExprKind::Quantified {
                bindings,
                satisfies,
                ..
            } => {
                self.simple_all(bindings.iter().map(|(_, _, x)| x))?;
                self.simple(satisfies)?;
                Ok(Simple)
            }
            ExprKind::Flwor { clauses, ret } => {
                for c in clauses {
                    self.clause(c)?;
                }
                self.expr(ret)
            }
            ExprKind::TryCatch { body, catches } => {
                let empty = Expr::new(ExprKind::Sequence(Vec::new()), e.span);
                let body = body.as_deref().unwrap_or(&empty);
                self.branches(std::iter::once(body).chain(catches.iter().map(|c| &c.body)))
            }
            ExprKind::Validate { body, .. } => {
                self.simple(body)?;
                Ok(Simple)
            }
            ExprKind::FtContains {
                expr,
                selection,
                ignore,
            } => {
                self.simple(expr)?;
                self.simple_all(selection.exprs())?;
                if let Some(i) = ignore {
                    self.simple(i)?;
                }
                Ok(Simple)
            }
            ExprKind::StringConstructor(parts) => {
                for p in parts {
                    if let StringPart::Interpolation(x) = p {
                        self.simple_opt(x)?;
                    }
                }
                Ok(Simple)
            }
            ExprKind::DirElement {
                attributes,
                content,
                ..
            } => {
                for a in attributes {
                    for p in &a.value {
                        if let DirAttrPart::Enclosed(x) = p {
                            self.simple_opt(x)?;
                        }
                    }
                }
                for c in content {
                    match c {
                        DirContent::Enclosed(x) => self.simple_opt(x)?,
                        DirContent::Constructor(x) => self.simple(x)?,
                        _ => {}
                    }
                }
                Ok(Simple)
            }
            ExprKind::CompElement(name, body)
            | ExprKind::CompAttribute(name, body)
            | ExprKind::CompNamespace(name, body)
            | ExprKind::CompPi(name, body) => {
                if let CompName::Expr(x) = name {
                    self.simple(x)?;
                }
                self.simple_opt(body)?;
                Ok(Simple)
            }
            ExprKind::Insert { source, target, .. } => {
                self.simple(source)?;
                self.simple(target)?;
                Ok(Updating)
            }
            ExprKind::Delete { target, .. } => {
                self.simple(target)?;
                Ok(Updating)
            }
            ExprKind::Replace {
                target,
                replacement,
                ..
            } => {
                self.simple(target)?;
                self.simple(replacement)?;
                Ok(Updating)
            }
            ExprKind::Rename { target, name } => {
                self.simple(target)?;
                self.simple(name)?;
                Ok(Updating)
            }
            ExprKind::CopyModify {
                bindings,
                modify,
                ret,
            } => {
                self.simple_all(bindings.iter().map(|(_, x)| x))?;
                self.updating_or_vacuous(modify)?;
                self.simple(ret)?;
                Ok(Simple)
            }
            ExprKind::TransformWith { base, modify } => {
                self.simple(base)?;
                if let Some(m) = modify {
                    self.updating_or_vacuous(m)?;
                }
                Ok(Simple)
            }
            ExprKind::InvokeUpdating { function, args } => {
                self.simple(function)?;
                self.simple_all(args)?;
                Ok(Updating)
            }
        }
    }

    fn key(&self, k: &KeySpecifier) -> R {
        match k {
            KeySpecifier::Expr(e) => self.simple(e),
            _ => Ok(()),
        }
    }

    fn clause(&self, c: &Clause) -> R {
        match c {
            Clause::For(bindings) => self.simple_all(bindings.iter().map(|b| &b.expr)),
            Clause::Let(bindings) => self.simple_all(bindings.iter().map(|b| &b.expr)),
            Clause::Window(w) => {
                self.simple(&w.expr)?;
                self.simple(&w.start.when)?;
                if let Some((_, end)) = &w.end {
                    self.simple(&end.when)?;
                }
                Ok(())
            }
            Clause::Where(e) => self.simple(e),
            Clause::GroupBy(specs) => self.simple_all(specs.iter().filter_map(|s| s.expr.as_ref())),
            Clause::OrderBy { specs, .. } => self.simple_all(specs.iter().map(|s| &s.expr)),
            Clause::Count(_) => Ok(()),
            Clause::ForScore { binding, .. } => self.simple(&binding.expr),
            Clause::LetScore { expr, .. } => self.simple(expr),
        }
    }
}

/// Whether `name` with `arity` arguments is a built-in updating function:
/// `fn:put` (XQuery Update 3.0, section 6.1), or Urdr's
/// `urdr:delete-document($uri)` and `urdr:rename-document($uri, $to)`
/// (decision U-D4). They exist only with the Update feature.
pub(crate) fn updating_builtin(name: &ExpandedName, arity: usize) -> bool {
    match (name.ns.as_str(), name.local.as_str()) {
        (ns::FN, "put") => matches!(arity, 2 | 3),
        (ns::URDR, "delete-document") => arity == 1,
        (ns::URDR, "rename-document") => arity == 2,
        _ => false,
    }
}
