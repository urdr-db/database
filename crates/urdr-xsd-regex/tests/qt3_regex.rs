//! P0-11 acceptance test: the QT3 regex test sets at the unit level.
//!
//! The test sets `fn-matches`, `fn-matches.re`, `fn-replace` and
//! `fn-tokenize` are run through a tiny evaluator that knows just enough of
//! XPath to call the regex functions: string and integer literals,
//! variables, sequences, `and`/`or`, comparisons, quantified, `if`, `let`
//! and `for`, and a handful of string functions. Queries that need more are
//! counted as not evaluable; every query it can evaluate must pass.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::any::Any;
use std::collections::BTreeMap;

use urdr_qt3_runner::catalog::{Assertion, Catalog};
use urdr_qt3_runner::run::{Execution, Outcome, Processor, QueryValue, TestRequest, run_case};
use urdr_qt3_runner::spec::Spec;
use urdr_xq_syntax::ast::{Argument, Module};
use urdr_xq_syntax::ast::{BinaryOp, Clause, Expr, ExprKind, Literal};
use urdr_xq_syntax::{Language, ParseOptions, Version, parse};
use urdr_xsd_regex::Regex;

const SETS: &[&str] = &["fn-matches", "fn-matches.re", "fn-replace", "fn-tokenize"];

#[derive(Debug, Clone, PartialEq)]
enum V {
    S(String),
    I(i64),
    B(bool),
}

impl V {
    fn string(&self) -> String {
        match self {
            V::S(s) => s.clone(),
            V::I(i) => i.to_string(),
            V::B(b) => b.to_string(),
        }
    }
}

type Seq = Vec<V>;

enum Fail {
    /// The query needs more than this evaluator offers.
    Unsupported(String),
    /// A dynamic error with its code.
    Error(String),
}

type R<T> = Result<T, Fail>;

fn unsupported<T>(what: impl Into<String>) -> R<T> {
    Err(Fail::Unsupported(what.into()))
}

fn ebv(s: &Seq) -> R<bool> {
    match s.as_slice() {
        [] => Ok(false),
        [V::B(b)] => Ok(*b),
        [V::S(s)] => Ok(!s.is_empty()),
        [V::I(i)] => Ok(*i != 0),
        _ => unsupported("effective boolean value of a sequence"),
    }
}

fn one_string(s: &Seq) -> R<String> {
    match s.as_slice() {
        [] => Ok(String::new()),
        [v] => Ok(v.string()),
        _ => Err(Fail::Error("XPTY0004".into())),
    }
}

/// An argument of type `xs:string` (exactly one).
fn exactly_one(s: &Seq) -> R<String> {
    match s.as_slice() {
        [v] => Ok(v.string()),
        _ => Err(Fail::Error("XPTY0004".into())),
    }
}

fn regex(pattern: &str, flags: &str) -> R<Regex> {
    Regex::new(pattern, flags).map_err(|e| Fail::Error(e.code().into()))
}

struct Eval {
    vars: Vec<(String, Seq)>,
}

impl Eval {
    fn call(&mut self, name: &str, args: &[Argument]) -> R<Seq> {
        let mut a = Vec::new();
        for arg in args {
            match arg {
                Argument::Expr(e) => a.push(self.expr(e)?),
                Argument::Placeholder(_) => return unsupported("partial application"),
            }
        }
        // The input is `xs:string?`; pattern, replacement and flags are
        // `xs:string`.
        let s = |i: usize| {
            if i == 0 {
                one_string(&a[i])
            } else {
                exactly_one(&a[i])
            }
        };
        let r = |e: urdr_xsd_regex::RegexError| Fail::Error(e.code().into());
        Ok(match (name, a.len()) {
            ("matches", 2 | 3) => {
                let flags = if a.len() == 3 { s(2)? } else { String::new() };
                vec![V::B(regex(&s(1)?, &flags)?.is_match(&s(0)?).map_err(r)?)]
            }
            ("replace", 3 | 4) => {
                let flags = if a.len() == 4 { s(3)? } else { String::new() };
                let re = regex(&s(1)?, &flags)?;
                vec![V::S(re.replace(&s(0)?, &s(2)?).map_err(r)?)]
            }
            ("tokenize", 1) => s(0)?
                .split([' ', '\t', '\n', '\r'])
                .filter(|t| !t.is_empty())
                .map(|t| V::S(t.to_owned()))
                .collect(),
            ("tokenize", 2 | 3) => {
                let flags = if a.len() == 3 { s(2)? } else { String::new() };
                let re = regex(&s(1)?, &flags)?;
                let input = s(0)?;
                re.tokenize(&input)
                    .map_err(r)?
                    .into_iter()
                    .map(|t| V::S(t.to_owned()))
                    .collect()
            }
            ("not", 1) => vec![V::B(!ebv(&a[0])?)],
            ("boolean", 1) => vec![V::B(ebv(&a[0])?)],
            ("true", 0) => vec![V::B(true)],
            ("false", 0) => vec![V::B(false)],
            ("count", 1) => vec![V::I(a[0].len() as i64)],
            ("empty", 1) => vec![V::B(a[0].is_empty())],
            ("exists", 1) => vec![V::B(!a[0].is_empty())],
            ("string", 1) => vec![V::S(s(0)?)],
            ("concat", _) => {
                let mut out = String::new();
                for arg in &a {
                    out.push_str(&one_string(arg)?);
                }
                vec![V::S(out)]
            }
            ("string-join", 1 | 2) => {
                let sep = if a.len() == 2 { s(1)? } else { String::new() };
                let parts: Vec<String> = a[0].iter().map(V::string).collect();
                vec![V::S(parts.join(&sep))]
            }
            ("codepoints-to-string", 1) => {
                let mut out = String::new();
                for v in &a[0] {
                    let V::I(i) = v else {
                        return unsupported("codepoints-to-string argument");
                    };
                    let Some(c) = u32::try_from(*i).ok().and_then(char::from_u32) else {
                        return Err(Fail::Error("FOCH0001".into()));
                    };
                    out.push(c);
                }
                vec![V::S(out)]
            }
            _ => return unsupported(format!("function {name}#{}", a.len())),
        })
    }

    fn expr(&mut self, e: &Expr) -> R<Seq> {
        match &e.kind {
            ExprKind::Literal(Literal::String(s)) => Ok(vec![V::S(s.clone())]),
            ExprKind::Literal(Literal::Integer(i)) => match i.parse() {
                Ok(i) => Ok(vec![V::I(i)]),
                Err(_) => unsupported("big integer"),
            },
            ExprKind::Sequence(items) => {
                let mut out = Vec::new();
                for x in items {
                    out.extend(self.expr(x)?);
                }
                Ok(out)
            }
            ExprKind::VarRef(n) => match self.vars.iter().rev().find(|(v, _)| *v == n.local) {
                Some((_, s)) => Ok(s.clone()),
                None => unsupported("unbound variable"),
            },
            ExprKind::FunctionCall { name, args } => {
                let fn_ns = name.prefix.is_none() || name.prefix.as_deref() == Some("fn");
                if !fn_ns {
                    return unsupported(format!("function {:?}", name.prefix));
                }
                self.call(&name.local, args)
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let l = self.expr(lhs)?;
                match op {
                    BinaryOp::And => {
                        if !ebv(&l)? {
                            return Ok(vec![V::B(false)]);
                        }
                        Ok(vec![V::B(ebv(&self.expr(rhs)?)?)])
                    }
                    BinaryOp::Or => {
                        if ebv(&l)? {
                            return Ok(vec![V::B(true)]);
                        }
                        Ok(vec![V::B(ebv(&self.expr(rhs)?)?)])
                    }
                    BinaryOp::GenEq | BinaryOp::ValEq | BinaryOp::GenNe | BinaryOp::ValNe => {
                        let r = self.expr(rhs)?;
                        let eq = l.iter().any(|x| r.iter().any(|y| x == y));
                        let ne = l.iter().any(|x| r.iter().any(|y| x != y));
                        Ok(vec![V::B(match op {
                            BinaryOp::GenEq | BinaryOp::ValEq => eq,
                            _ => ne,
                        })])
                    }
                    _ => unsupported(format!("operator {op:?}")),
                }
            }
            ExprKind::Quantified {
                every,
                bindings,
                satisfies,
            } => {
                if bindings.len() != 1 {
                    return unsupported("several quantified bindings");
                }
                let (v, _, x) = &bindings[0];
                let items = self.expr(x)?;
                for item in items {
                    self.vars.push((v.local.clone(), vec![item]));
                    let r = self.expr(satisfies).and_then(|s| ebv(&s));
                    self.vars.pop();
                    if r? != *every {
                        return Ok(vec![V::B(!*every)]);
                    }
                }
                Ok(vec![V::B(*every)])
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
            ExprKind::Flwor { clauses, ret } => self.flwor(clauses, ret),
            ExprKind::CastAs(x, t) if t.name.local == "string" => {
                Ok(vec![V::S(one_string(&self.expr(x)?)?)])
            }
            _ => unsupported("expression"),
        }
    }

    fn flwor(&mut self, clauses: &[Clause], ret: &Expr) -> R<Seq> {
        let Some((first, rest)) = clauses.split_first() else {
            return self.expr(ret);
        };
        match first {
            Clause::Let(bs) if bs.len() == 1 => {
                let v = self.expr(&bs[0].expr)?;
                self.vars.push((bs[0].var.local.clone(), v));
                let r = self.flwor(rest, ret);
                self.vars.pop();
                r
            }
            Clause::For(bs) if bs.len() == 1 && bs[0].position.is_none() => {
                let mut out = Vec::new();
                for item in self.expr(&bs[0].expr)? {
                    self.vars.push((bs[0].var.local.clone(), vec![item]));
                    let r = self.flwor(rest, ret);
                    self.vars.pop();
                    out.extend(r?);
                }
                Ok(out)
            }
            _ => unsupported("FLWOR clause"),
        }
    }
}

fn eval_query(src: &str, language: Language) -> R<Seq> {
    let module: Module = parse(
        src,
        ParseOptions {
            language,
            version: Version::V3_1,
            ..ParseOptions::default()
        },
    )
    .map_err(|e| Fail::Error(e.code().into()))?;
    if !module.prolog.is_empty() {
        return unsupported("prolog");
    }
    let Some(body) = &module.body else {
        return unsupported("no body");
    };
    Eval { vars: Vec::new() }.expr(body)
}

struct Value(Seq);

impl QueryValue for Value {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn as_boolean(&self) -> Option<bool> {
        match self.0.as_slice() {
            [V::B(b)] => Some(*b),
            _ => None,
        }
    }
    fn string_value(&self) -> String {
        self.0.iter().map(V::string).collect::<Vec<_>>().join(" ")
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
    unsupported: Option<String>,
}

impl Processor for Mini {
    fn name(&self) -> String {
        "regex unit evaluator".into()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        match kind {
            "feature" => matches!(value, "higherOrderFunctions"),
            "xml-version" => !(value.contains("1.1") || value.contains("1.0:4-")),
            // Patterns follow XML Schema 1.1, which allows '-' in more
            // places in a character class than 1.0 did.
            "xsd-version" => value == "1.1",
            _ => true,
        }
    }

    fn execute(&mut self, request: &TestRequest<'_>) -> Execution {
        if request.environment.is_some() {
            self.unsupported = Some("environment".into());
            return Execution::Unsupported("environment".into());
        }
        match eval_query(&request.query, self.language) {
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
        let expected = |src: &str, lang| match eval_query(src, lang) {
            Ok(v) => Ok(v),
            Err(Fail::Error(c)) => Err(format!("expected value raised {c}")),
            Err(Fail::Unsupported(w)) => Err(format!("unsupported: {w}")),
        };
        match assertion {
            Assertion::AssertEq(src) | Assertion::AssertDeepEq(src) => {
                Ok(*actual == expected(src, self.language)?)
            }
            other => Err(format!("unsupported assertion {other:?}")),
        }
    }
}

#[test]
fn qt3_regex_sets() {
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
    let mut failures = Vec::new();
    for set in catalog
        .test_sets
        .iter()
        .filter(|s| SETS.contains(&s.name.as_str()))
    {
        for case in &set.test_cases {
            let mut result = None;
            for (spec, language) in [
                (Spec::XQ31, Language::XQuery),
                (Spec::XP31, Language::XPath),
            ] {
                let mut p = Mini {
                    language,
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
                Some((outcome, None)) => failures.push(format!("{}: {outcome:?}", case.name)),
            }
        }
    }
    let skipped: usize = not_evaluable.values().sum();
    println!(
        "regex sets: {passed} passed, {} failed, {skipped} not evaluable here",
        failures.len()
    );
    for (why, n) in &not_evaluable {
        println!("  {n:4} not evaluable: {why}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
