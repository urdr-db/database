//! P0-08 acceptance test: QT3 `prod-CastExpr*`, `prod-CastableExpr` and
//! the `op-*` comparison sets, run through a small evaluator that knows
//! only what these tests need: literals, constructor functions, `cast`,
//! `castable`, `instance of`, value and general comparisons, `and`, `or`,
//! `if` and a few functions. Tests using anything else are counted as not
//! evaluable here. At least 90% of the evaluable tests must pass.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::any::Any;
use std::collections::BTreeMap;

use urdr_qt3_runner::catalog::{Assertion, Catalog};
use urdr_qt3_runner::run::{Execution, Outcome, Processor, QueryValue, TestRequest, run_case};
use urdr_qt3_runner::spec::Spec;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_syntax::ast::{
    Argument, BinaryOp, Expr, ExprKind, ItemType, Literal, Occurrence, PrologDecl, SequenceType,
};
use urdr_xq_syntax::{Language, Version};
use urdr_xsd_types::{
    AtomicType, AtomicValue, Comparison, PrefixResolver, XdmError, cast, castable, compare, parse,
    to_string,
};

const REQUIRED: f64 = 0.90;
const XS: &str = "http://www.w3.org/2001/XMLSchema";
const FN: &str = "http://www.w3.org/2005/xpath-functions";
/// Implicit timezone of the evaluator: UTC.
const TZ: i16 = 0;

fn is_target_set(name: &str) -> bool {
    name.starts_with("prod-Cast")
        || (name.starts_with("op-")
            && (name.ends_with("-equal")
                || name.ends_with("-less-than")
                || name.ends_with("-greater-than")))
}

type Seq = Vec<AtomicValue>;

enum Fail {
    Error(String),
    Unsupported(String),
}

impl From<XdmError> for Fail {
    fn from(e: XdmError) -> Self {
        Fail::Error(e.code().to_owned())
    }
}

type R<T> = Result<T, Fail>;

fn unsupported<T>(why: impl Into<String>) -> R<T> {
    Err(Fail::Unsupported(why.into()))
}

fn err<T>(code: &str) -> R<T> {
    Err(Fail::Error(code.into()))
}

struct Namespaces(Vec<(String, String)>);

impl PrefixResolver for Namespaces {
    fn resolve(&self, prefix: &str) -> Option<String> {
        self.0
            .iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.clone())
    }
}

struct Eval {
    ns: Namespaces,
}

fn atomic_type(uri: Option<&str>, local: &str) -> R<AtomicType> {
    if uri != Some(XS) {
        return unsupported(format!("type {local}"));
    }
    match AtomicType::from_local_name(local) {
        Some(t) => Ok(t),
        None if matches!(
            local,
            "NMTOKENS" | "IDREFS" | "ENTITIES" | "error" | "numeric"
        ) =>
        {
            unsupported(format!("type xs:{local}"))
        }
        None => err("XPST0051"),
    }
}

fn ebv(s: &Seq) -> R<bool> {
    match s.as_slice() {
        [] => Ok(false),
        [v] => match v.payload() {
            urdr_xdm::Payload::Boolean(b) => Ok(*b),
            urdr_xdm::Payload::String(s) if v.type_annotation() != AtomicType::QName => {
                Ok(!s.is_empty())
            }
            _ if v.is_numeric() => Ok(cast(v, AtomicType::Boolean, &urdr_xsd_types::NoPrefixes)
                .map(|b| matches!(b.payload(), urdr_xdm::Payload::Boolean(true)))?),
            _ => err("FORG0006"),
        },
        _ => err("FORG0006"),
    }
}

fn one(s: Seq) -> R<Option<AtomicValue>> {
    match s.len() {
        0 => Ok(None),
        1 => Ok(s.into_iter().next()),
        _ => err("XPTY0004"),
    }
}

fn boolean(b: bool) -> Seq {
    vec![AtomicValue::boolean(b)]
}

fn value_comparison(op: BinaryOp) -> Option<Comparison> {
    Some(match op {
        BinaryOp::ValEq | BinaryOp::GenEq => Comparison::Eq,
        BinaryOp::ValNe | BinaryOp::GenNe => Comparison::Ne,
        BinaryOp::ValLt | BinaryOp::GenLt => Comparison::Lt,
        BinaryOp::ValLe | BinaryOp::GenLe => Comparison::Le,
        BinaryOp::ValGt | BinaryOp::GenGt => Comparison::Gt,
        BinaryOp::ValGe | BinaryOp::GenGe => Comparison::Ge,
        _ => return None,
    })
}

fn untyped_to_string(v: AtomicValue) -> AtomicValue {
    if v.type_annotation() == AtomicType::UntypedAtomic {
        AtomicValue::string(v.as_str().unwrap_or_default())
    } else {
        v
    }
}

/// General comparison of one pair (XPath 3.1, 3.7.2).
fn general_pair(a: &AtomicValue, b: &AtomicValue, op: Comparison) -> R<bool> {
    let untyped = |v: &AtomicValue| v.type_annotation() == AtomicType::UntypedAtomic;
    let convert = |u: &AtomicValue, other: &AtomicValue| -> R<AtomicValue> {
        if !untyped(u) {
            return Ok(u.clone());
        }
        if untyped(other)
            || other.as_str().is_some() && other.type_annotation() != AtomicType::QName
        {
            return Ok(AtomicValue::string(u.as_str().unwrap_or_default()));
        }
        if other.is_numeric() {
            return Ok(cast(u, AtomicType::Double, &urdr_xsd_types::NoPrefixes)?);
        }
        Ok(cast(
            u,
            other.type_annotation().primitive(),
            &urdr_xsd_types::NoPrefixes,
        )?)
    };
    let (x, y) = (convert(a, b)?, convert(b, a)?);
    Ok(compare(&x, &y, op, TZ)?)
}

impl Eval {
    fn call(&mut self, uri: Option<&str>, local: &str, args: &[Argument]) -> R<Seq> {
        let mut a = Vec::new();
        for arg in args {
            match arg {
                Argument::Expr(e) => a.push(self.expr(e)?),
                Argument::Placeholder(_) => return unsupported("partial application"),
            }
        }
        if uri == Some(XS) {
            let ty = atomic_type(uri, local)?;
            if a.len() != 1 {
                return err("XPST0017");
            }
            return Ok(match one(a.pop().unwrap_or_default())? {
                None => Vec::new(),
                Some(v) => vec![self.cast(&v, ty)?],
            });
        }
        if uri != Some(FN) {
            return unsupported(format!("function {local}"));
        }
        Ok(match (local, a.len()) {
            ("true", 0) => boolean(true),
            ("false", 0) => boolean(false),
            ("not", 1) => boolean(!ebv(&a[0])?),
            ("boolean", 1) => boolean(ebv(&a[0])?),
            ("string", 1) => vec![AtomicValue::string(
                one(a.pop().unwrap_or_default())?
                    .map(|v| to_string(&v))
                    .unwrap_or_default(),
            )],
            ("data", 1) => a.pop().unwrap_or_default(),
            ("count", 1) => vec![AtomicValue::integer(a[0].len() as i64)],
            ("empty", 1) => boolean(a[0].is_empty()),
            ("exists", 1) => boolean(!a[0].is_empty()),
            ("concat", _) => {
                let mut out = String::new();
                for s in a {
                    if let Some(v) = one(s)? {
                        out.push_str(&to_string(&v));
                    }
                }
                vec![AtomicValue::string(out)]
            }
            _ => return unsupported(format!("function {local}#{}", a.len())),
        })
    }

    fn cast(&self, v: &AtomicValue, ty: AtomicType) -> R<AtomicValue> {
        Ok(cast(v, ty, &self.ns)?)
    }

    fn expr(&mut self, e: &Expr) -> R<Seq> {
        match &e.kind {
            ExprKind::Literal(l) => Ok(vec![match l {
                Literal::String(s) => AtomicValue::string(s.as_str()),
                Literal::Integer(i) => parse(AtomicType::Integer, i, &self.ns)?,
                Literal::Decimal(d) => parse(AtomicType::Decimal, d, &self.ns)?,
                Literal::Double(d) => parse(AtomicType::Double, d, &self.ns)?,
            }]),
            ExprKind::Sequence(items) => {
                let mut out = Vec::new();
                for x in items {
                    out.extend(self.expr(x)?);
                }
                Ok(out)
            }
            ExprKind::FunctionCall { name, args } => {
                self.call(name.uri.as_deref(), &name.local, args)
            }
            ExprKind::CastAs(x, t) | ExprKind::CastableAs(x, t) => {
                let ty = atomic_type(t.name.uri.as_deref(), &t.name.local)?;
                if matches!(ty, AtomicType::AnyAtomicType | AtomicType::Notation) {
                    return err("XPST0080");
                }
                let castable_expr = matches!(e.kind, ExprKind::CastableAs(..));
                let value = self.expr(x)?;
                if castable_expr {
                    return Ok(boolean(match value.len() {
                        0 => t.optional,
                        1 => castable(&value[0], ty, &self.ns),
                        _ => false,
                    }));
                }
                match one(value)? {
                    None if t.optional => Ok(Vec::new()),
                    None => err("XPTY0004"),
                    Some(v) => Ok(vec![self.cast(&v, ty)?]),
                }
            }
            ExprKind::InstanceOf(x, t) => {
                let value = self.expr(x)?;
                Ok(boolean(match t.as_ref() {
                    SequenceType::Empty => value.is_empty(),
                    SequenceType::Item(item, occ) => {
                        let count_ok = match occ {
                            Occurrence::One => value.len() == 1,
                            Occurrence::Optional => value.len() <= 1,
                            Occurrence::ZeroOrMore => true,
                            Occurrence::OneOrMore => !value.is_empty(),
                        };
                        let items_ok = match item {
                            ItemType::AnyItem => true,
                            ItemType::Atomic(n) => {
                                let ty = atomic_type(n.uri.as_deref(), &n.local)?;
                                value.iter().all(|v| v.type_annotation().is_subtype_of(ty))
                            }
                            _ => return unsupported("item type"),
                        };
                        count_ok && items_ok
                    }
                }))
            }
            ExprKind::Unary { negate, expr } => {
                let Some(v) = one(self.expr(expr)?)? else {
                    return Ok(Vec::new());
                };
                let v = if v.type_annotation() == AtomicType::UntypedAtomic {
                    self.cast(&v, AtomicType::Double)?
                } else {
                    v
                };
                if !v.is_numeric() {
                    return err("XPTY0004");
                }
                if !negate {
                    return Ok(vec![v]);
                }
                use urdr_xdm::Payload;
                let n = match v.payload() {
                    Payload::Integer(i) => AtomicValue::integer(i.neg()),
                    Payload::Decimal(d) => AtomicValue::decimal(d.neg()),
                    Payload::Float(f) => AtomicValue::float(-f),
                    Payload::Double(d) => AtomicValue::double(-d),
                    _ => return err("XPTY0004"),
                };
                Ok(vec![n])
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let l = self.expr(lhs)?;
                match op {
                    BinaryOp::And => {
                        if !ebv(&l)? {
                            return Ok(boolean(false));
                        }
                        Ok(boolean(ebv(&self.expr(rhs)?)?))
                    }
                    BinaryOp::Or => {
                        if ebv(&l)? {
                            return Ok(boolean(true));
                        }
                        Ok(boolean(ebv(&self.expr(rhs)?)?))
                    }
                    BinaryOp::ValEq
                    | BinaryOp::ValNe
                    | BinaryOp::ValLt
                    | BinaryOp::ValLe
                    | BinaryOp::ValGt
                    | BinaryOp::ValGe => {
                        let r = self.expr(rhs)?;
                        let (Some(x), Some(y)) = (one(l)?, one(r)?) else {
                            return Ok(Vec::new());
                        };
                        let cmp = value_comparison(*op).unwrap_or(Comparison::Eq);
                        Ok(boolean(compare(
                            &untyped_to_string(x),
                            &untyped_to_string(y),
                            cmp,
                            TZ,
                        )?))
                    }
                    BinaryOp::GenEq
                    | BinaryOp::GenNe
                    | BinaryOp::GenLt
                    | BinaryOp::GenLe
                    | BinaryOp::GenGt
                    | BinaryOp::GenGe => {
                        let r = self.expr(rhs)?;
                        let cmp = value_comparison(*op).unwrap_or(Comparison::Eq);
                        for x in &l {
                            for y in &r {
                                if general_pair(x, y, cmp)? {
                                    return Ok(boolean(true));
                                }
                            }
                        }
                        Ok(boolean(false))
                    }
                    other => unsupported(format!("operator {other:?}")),
                }
            }
            ExprKind::If {
                cond,
                then,
                otherwise,
            } => {
                if ebv(&self.expr(cond)?)? {
                    self.expr(then)
                } else {
                    self.expr(otherwise)
                }
            }
            other => unsupported(format!(
                "expression {}",
                format!("{other:?}")
                    .split(['(', ' ', '{'])
                    .next()
                    .unwrap_or("")
            )),
        }
    }
}

fn eval_query(src: &str, language: Language, env: &[(String, String)]) -> R<Seq> {
    let mut ctx = StaticContext::new(language, Version::V3_1);
    ctx.namespaces.extend(env.iter().cloned());
    let module =
        analyze_query(src, &ctx, &NoModules).map_err(|e| Fail::Error(e.code().to_owned()))?;
    let mut ns: Vec<(String, String)> = ctx.namespaces.clone();
    ns.push((String::new(), String::new()));
    for decl in &module.prolog {
        match decl {
            PrologDecl::Namespace { prefix, uri, .. } => ns.push((prefix.clone(), uri.clone())),
            _ => return unsupported("prolog"),
        }
    }
    let Some(body) = &module.body else {
        return unsupported("no body");
    };
    Eval { ns: Namespaces(ns) }.expr(body)
}

struct Value(Seq);

impl QueryValue for Value {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn as_boolean(&self) -> Option<bool> {
        match self.0.as_slice() {
            [v] => match v.payload() {
                urdr_xdm::Payload::Boolean(b) => Some(*b),
                _ => None,
            },
            _ => None,
        }
    }
    fn string_value(&self) -> String {
        self.0.iter().map(to_string).collect::<Vec<_>>().join(" ")
    }
    fn serialize(&self) -> Result<String, String> {
        Err("serialization is not supported here".into())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Mini {
    language: Language,
    env: Vec<(String, String)>,
    unsupported: Option<String>,
}

fn same(a: &AtomicValue, b: &AtomicValue) -> bool {
    let nan = |v: &AtomicValue| {
        matches!(v.payload(), urdr_xdm::Payload::Double(d) if d.is_nan())
            || matches!(v.payload(), urdr_xdm::Payload::Float(f) if f.is_nan())
    };
    (nan(a) && nan(b))
        || compare(
            &untyped_to_string(a.clone()),
            &untyped_to_string(b.clone()),
            Comparison::Eq,
            TZ,
        )
        .unwrap_or(false)
}

impl Processor for Mini {
    fn name(&self) -> String {
        "xsd-types unit evaluator".into()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        match kind {
            "feature" => matches!(value, "higherOrderFunctions"),
            "xml-version" => !(value.contains("1.1") || value.contains("1.0:4-")),
            // XML Schema 1.1 (decision D15).
            "xsd-version" => value == "1.1",
            _ => true,
        }
    }

    fn execute(&mut self, request: &TestRequest<'_>) -> Execution {
        if request
            .environment
            .is_some_and(|e| !e.schemas.is_empty() || !e.sources.is_empty())
        {
            self.unsupported = Some("environment".into());
            return Execution::Unsupported("environment".into());
        }
        let env: Vec<(String, String)> = request
            .environment
            .map(|e| {
                e.namespaces
                    .iter()
                    .map(|n| (n.prefix.clone(), n.uri.clone()))
                    .collect()
            })
            .unwrap_or_default();
        self.env.clone_from(&env);
        match eval_query(&request.query, self.language, &env) {
            Ok(v) => Execution::Value(Box::new(Value(v))),
            Err(Fail::Error(code)) => Execution::Error {
                code,
                message: String::new(),
            },
            Err(Fail::Unsupported(why)) => {
                self.unsupported = Some(why.clone());
                Execution::Unsupported(why)
            }
        }
    }

    fn check(&mut self, value: &dyn QueryValue, assertion: &Assertion) -> Result<bool, String> {
        let Some(Value(actual)) = value.as_any().downcast_ref::<Value>() else {
            return Err("foreign value".into());
        };
        let env = self.env.clone();
        let expected = |src: &str, lang| match eval_query(src, lang, &env) {
            Ok(v) => Ok(v),
            Err(Fail::Error(c)) => Err(format!("expected value raised {c}")),
            Err(Fail::Unsupported(w)) => Err(format!("unsupported: {w}")),
        };
        match assertion {
            Assertion::AssertEq(src) | Assertion::AssertDeepEq(src) => {
                let e = expected(src, self.language)?;
                Ok(e.len() == actual.len() && e.iter().zip(actual).all(|(x, y)| same(x, y)))
            }
            Assertion::AssertType(t) => {
                let (name, occ) = match t.trim().strip_suffix(['?', '*', '+']) {
                    Some(n) => (n, t.trim().chars().last()),
                    None => (t.trim(), None),
                };
                let Some(local) = name.strip_prefix("xs:") else {
                    return Err(format!("unsupported: type {t}"));
                };
                let Some(ty) = AtomicType::from_local_name(local) else {
                    return Err(format!("unsupported: type {t}"));
                };
                let count_ok = match occ {
                    None => actual.len() == 1,
                    Some('?') => actual.len() <= 1,
                    Some('+') => !actual.is_empty(),
                    _ => true,
                };
                Ok(count_ok && actual.iter().all(|v| v.type_annotation().is_subtype_of(ty)))
            }
            other => Err(format!("unsupported assertion {other:?}")),
        }
    }
}

#[test]
fn qt3_cast_and_compare() {
    let dir = urdr_qt3_runner::qt3_dir();
    if !dir.join("catalog.xml").is_file() {
        assert!(
            !urdr_qt3_runner::testdata_required(),
            "QT3 suite not found in {}",
            dir.display()
        );
        eprintln!("SKIPPED: QT3 suite not found in {}", dir.display());
        return;
    }
    let catalog = Catalog::load(&dir).expect("catalog loads");
    let mut passed = 0;
    let mut not_evaluable: BTreeMap<String, usize> = BTreeMap::new();
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for set in catalog.test_sets.iter().filter(|s| is_target_set(&s.name)) {
        for case in &set.test_cases {
            let mut result = None;
            for (spec, language) in [
                (Spec::XQ31, Language::XQuery),
                (Spec::XP31, Language::XPath),
            ] {
                let mut p = Mini {
                    language,
                    env: Vec::new(),
                    unsupported: None,
                };
                let outcome = run_case(&catalog, set, case, spec, &mut p);
                if !matches!(outcome, Outcome::NotApplicable(_)) {
                    result = Some((outcome, p.unsupported));
                    break;
                }
            }
            match result {
                None => {}
                Some((_, Some(why))) => *not_evaluable.entry(why).or_default() += 1,
                Some((Outcome::Pass, None)) => passed += 1,
                Some((Outcome::Error(why), None)) if why.contains("unsupported") => {
                    *not_evaluable.entry(why).or_default() += 1;
                }
                Some((outcome, None)) => failures
                    .entry(set.name.clone())
                    .or_default()
                    .push(format!("{}: {outcome:?}", case.name)),
            }
        }
    }
    let failed: usize = failures.values().map(Vec::len).sum();
    let skipped: usize = not_evaluable.values().sum();
    let share = passed as f64 / (passed + failed) as f64;
    println!(
        "cast and comparison sets: {passed} passed, {failed} failed ({:.1}%), {skipped} not evaluable here",
        share * 100.0
    );
    let mut reasons: Vec<_> = not_evaluable.iter().collect();
    reasons.sort_by(|a, b| b.1.cmp(a.1));
    for (why, n) in reasons.iter().take(15) {
        println!("  {n:5} not evaluable: {why}");
    }
    for (set, list) in &failures {
        println!("{set}: {} failed", list.len());
        for f in list.iter().take(8) {
            println!("    {f}");
        }
    }
    assert!(share >= REQUIRED, "only {:.1}% pass", share * 100.0);
}
