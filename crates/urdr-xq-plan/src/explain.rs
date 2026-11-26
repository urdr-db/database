//! `EXPLAIN` text output.

use std::fmt::Write;

use urdr_xdm::NodeKind;
use urdr_xsd_types::Comparison;

use crate::{Clause, IndexPath, NodeOrder, NodeTest, Op, OpKind, RangeBound, VarSource};

/// Writes a plan as indented text, one operator per line.
///
/// ```text
/// Path
///   Root
///   AxisStep descendant::lemma
/// ```
#[must_use]
pub fn explain(op: &Op) -> String {
    let mut out = String::new();
    write(op, 0, &mut out);
    out
}

fn kind_name(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Document => "document-node()",
        NodeKind::Element => "element()",
        NodeKind::Attribute => "attribute()",
        NodeKind::Text => "text()",
        NodeKind::Namespace => "namespace-node()",
        NodeKind::ProcessingInstruction => "processing-instruction()",
        NodeKind::Comment => "comment()",
    }
}

fn test_text(test: &NodeTest) -> String {
    match test {
        NodeTest::AnyKind => "node()".into(),
        NodeTest::Kind(k) => kind_name(*k).into(),
        NodeTest::Pi(t) => format!("processing-instruction({t})"),
        NodeTest::Name {
            namespace, local, ..
        } => {
            let local = local.as_deref().unwrap_or("*");
            match namespace.as_deref() {
                None if local == "*" => "*".into(),
                None => format!("*:{local}"),
                Some("") => local.into(),
                Some(ns) => format!("Q{{{ns}}}{local}"),
            }
        }
        NodeTest::Document(inner) => format!("document-node({})", test_text(inner)),
        NodeTest::Typed {
            test,
            namespace,
            local,
            nillable,
            ..
        } => format!(
            "{} as Q{{{namespace}}}{local}{}",
            test_text(test),
            if *nillable { "?" } else { "" }
        ),
        NodeTest::Schema { kind, decls } => format!(
            "schema-{}({})",
            if *kind == NodeKind::Attribute {
                "attribute"
            } else {
                "element"
            },
            decls
                .first()
                .map(|d| format!("Q{{{}}}{}", d.namespace, d.local))
                .unwrap_or_default()
        ),
    }
}

fn comparison(op: Comparison, general: bool) -> &'static str {
    match (op, general) {
        (Comparison::Eq, true) => "=",
        (Comparison::Ne, true) => "!=",
        (Comparison::Lt, true) => "<",
        (Comparison::Le, true) => "<=",
        (Comparison::Gt, true) => ">",
        (Comparison::Ge, true) => ">=",
        (Comparison::Eq, false) => "eq",
        (Comparison::Ne, false) => "ne",
        (Comparison::Lt, false) => "lt",
        (Comparison::Le, false) => "le",
        (Comparison::Gt, false) => "gt",
        (Comparison::Ge, false) => "ge",
    }
}

fn write(op: &Op, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    let mut line = |s: &str| {
        let _ = writeln!(out, "{pad}{s}");
    };
    match &op.kind {
        OpKind::Empty => line("Empty"),
        OpKind::Literal(v) => line(&format!(
            "Literal {} {:?}",
            v.type_annotation(),
            urdr_xsd_types::to_string(v)
        )),
        OpKind::ContextItem => line("ContextItem"),
        OpKind::Position => line("Position"),
        OpKind::Last => line("Last"),
        OpKind::Root => line("Root"),
        OpKind::Sequence(items) => {
            line("Sequence");
            for i in items {
                write(i, depth + 1, out);
            }
        }
        OpKind::AxisStep {
            axis,
            test,
            predicates,
        } => {
            line(&format!("AxisStep {}::{}", axis.name(), test_text(test)));
            for p in predicates {
                let _ = writeln!(out, "{pad}  Predicate");
                write(p, depth + 2, out);
            }
        }
        OpKind::Path { input, step } => {
            line("Path");
            write(input, depth + 1, out);
            write(step, depth + 1, out);
        }
        OpKind::Filter { input, predicate } => {
            line("Filter");
            write(input, depth + 1, out);
            write(predicate, depth + 1, out);
        }
        OpKind::GeneralComparison { op: c, lhs, rhs } => {
            line(&format!("GeneralComparison {}", comparison(*c, true)));
            write(lhs, depth + 1, out);
            write(rhs, depth + 1, out);
        }
        OpKind::ValueComparison { op: c, lhs, rhs } => {
            line(&format!("ValueComparison {}", comparison(*c, false)));
            write(lhs, depth + 1, out);
            write(rhs, depth + 1, out);
        }
        OpKind::And(a, b) | OpKind::Or(a, b) => {
            line(if matches!(op.kind, OpKind::And(..)) {
                "And"
            } else {
                "Or"
            });
            write(a, depth + 1, out);
            write(b, depth + 1, out);
        }
        OpKind::IndexScan {
            id,
            path,
            source,
            value,
            ..
        } => {
            line(&format!("IndexScan #{id} path-index {}", path.text()));
            if let Some(source) = source {
                let _ = writeln!(out, "{pad}  From");
                write(source, depth + 2, out);
            }
            if let Some(v) = value {
                let test = match (v.test, v.folded) {
                    (crate::ValueTest::Equal, false) => "equal to",
                    (crate::ValueTest::StartsWith, false) => "starting with",
                    (crate::ValueTest::Equal, true) => "folded equal to",
                    (crate::ValueTest::StartsWith, true) => "folded starting with",
                };
                let on = v.step.as_ref().map_or_else(
                    || ".".to_owned(),
                    |s| {
                        crate::IndexPath {
                            steps: vec![s.clone()],
                        }
                        .text()[1..]
                            .to_owned()
                    },
                );
                let _ = writeln!(out, "{pad}  Value-index {on} {test}");
                write(&v.value, depth + 2, out);
            }
        }
        OpKind::FullTextScan {
            id,
            index,
            source,
            paths,
            query,
            options,
            limit,
            ..
        } => {
            let paths: Vec<String> = paths.iter().map(IndexPath::text).collect();
            line(&format!(
                "FullTextScan #{id} fulltext-index {index} {}",
                paths.join(" | ")
            ));
            let _ = writeln!(out, "{pad}  From");
            write(source, depth + 2, out);
            let _ = writeln!(out, "{pad}  Query");
            write(query, depth + 2, out);
            if let Some(limit) = limit {
                let _ = writeln!(out, "{pad}  Limit {limit}");
            }
            if let Some(o) = options {
                let _ = writeln!(out, "{pad}  Options");
                write(o, depth + 2, out);
            }
        }
        OpKind::RangeScan {
            id,
            name,
            lower,
            upper,
            fallback,
            ..
        } => {
            line(&format!("RangeScan #{id} range-index {name}"));
            for (label, bound) in [("Lower", lower), ("Upper", upper)] {
                let (how, values) = match bound {
                    RangeBound::Unbounded => continue,
                    RangeBound::Included(v) => ("included", v),
                    RangeBound::Excluded(v) => ("excluded", v),
                };
                let _ = writeln!(out, "{pad}  {label} {how}");
                for v in values {
                    write(v, depth + 2, out);
                }
            }
            write(fallback, depth + 1, out);
        }
        OpKind::Variable { name, source } => match source {
            VarSource::External { default, .. } => {
                line(&format!("Variable {name} external"));
                if let Some(d) = default {
                    let _ = writeln!(out, "{pad}  Default");
                    write(d, depth + 2, out);
                }
            }
            VarSource::Declared { value, .. } => {
                line(&format!("Variable {name}"));
                write(value, depth + 1, out);
            }
        },
        OpKind::LocalVariable(v) => line(&format!("LocalVariable {}", v.name)),
        OpKind::Flwor { clauses, ret } => {
            line("Flwor");
            for c in clauses {
                clause(c, depth + 1, out);
            }
            let _ = writeln!(out, "{pad}  Return");
            write(ret, depth + 2, out);
        }
        OpKind::Quantified {
            every,
            bindings,
            satisfies,
        } => {
            line(if *every { "Every" } else { "Some" });
            for (v, _, e) in bindings {
                let _ = writeln!(out, "{pad}  In {}", v.name);
                write(e, depth + 2, out);
            }
            let _ = writeln!(out, "{pad}  Satisfies");
            write(satisfies, depth + 2, out);
        }
        other => {
            line(&label(other));
            for c in crate::visit::children(op) {
                write(c, depth + 1, out);
            }
        }
    }
}

fn node_name(name: &crate::NodeName) -> String {
    match name {
        crate::NodeName::Static(n) => n.to_string(),
        crate::NodeName::Computed { .. } => "(computed)".into(),
    }
}

/// The line for operators whose operands are simply listed below.
fn label(kind: &OpKind) -> String {
    match kind {
        OpKind::If { .. } => "If".into(),
        OpKind::Program { functions, .. } => format!("Program ({} functions)", functions.len()),
        OpKind::Scope { .. } => "Scope".into(),
        OpKind::Collation { uri, .. } => format!(
            "Default collation {}",
            uri.as_deref().unwrap_or("codepoint")
        ),
        OpKind::Compat { xpath1, .. } => format!(
            "XPath 1.0 compatibility {}",
            if *xpath1 { "on" } else { "off" }
        ),
        OpKind::UserCall { function, args } => format!("UserCall #{function}/{}", args.len()),
        OpKind::FunctionRef(crate::FunctionRef::User(i)) => format!("FunctionRef #{i}"),
        OpKind::FunctionRef(
            crate::FunctionRef::Builtin(f, n) | crate::FunctionRef::Focused(f, n),
        ) => {
            format!("FunctionRef {}#{n}", f.local)
        }
        OpKind::FunctionRef(crate::FunctionRef::ErrorConstructor) => {
            "FunctionRef xs:error#1".into()
        }
        OpKind::FunctionRef(crate::FunctionRef::Constructor(t)) => {
            format!("FunctionRef xs:{}#1", t.local_name())
        }
        OpKind::FunctionRef(crate::FunctionRef::ListConstructor(t)) => {
            format!(
                "FunctionRef xs:{}#1",
                crate::list_type_name(*t).unwrap_or_default()
            )
        }
        OpKind::InlineFunction(f) => format!("InlineFunction/{}", f.params.len()),
        OpKind::DynamicCall { args, .. } => format!("DynamicCall/{}", args.len()),
        OpKind::PartialApply { args, .. } => format!(
            "PartialApply/{}",
            args.iter().filter(|a| a.is_none()).count()
        ),
        OpKind::ElementConstructor { name, .. } => format!("Element {}", node_name(name)),
        OpKind::AttributeConstructor { name, .. } => format!("Attribute {}", node_name(name)),
        OpKind::PiConstructor { target, .. } => {
            format!("ProcessingInstruction {}", node_name(target))
        }
        OpKind::NamespaceConstructor { prefix, .. } => format!("Namespace {}", node_name(prefix)),
        OpKind::DocumentConstructor { .. } => "Document".into(),
        OpKind::TextConstructor(_) => "Text".into(),
        OpKind::CommentConstructor(_) => "Comment".into(),
        OpKind::MapConstructor(entries) => format!("Map/{}", entries.len()),
        OpKind::ArrayConstructor { curly, .. } => {
            if *curly { "CurlyArray" } else { "SquareArray" }.into()
        }
        OpKind::Lookup { key, .. } => match key {
            crate::LookupKey::Wildcard => "Lookup *".into(),
            crate::LookupKey::Name(n) => format!("Lookup {n}"),
            crate::LookupKey::Integer(i) => format!("Lookup {i}"),
            crate::LookupKey::Expr(_) => "Lookup (expr)".into(),
        },
        OpKind::Call { function, args } => format!(
            "Call {}:{}#{}",
            match function.namespace {
                urdr_xq_functions::Namespace::Fn => "fn",
                urdr_xq_functions::Namespace::Math => "math",
                urdr_xq_functions::Namespace::Map => "map",
                urdr_xq_functions::Namespace::Array => "array",
                urdr_xq_functions::Namespace::Ft => "ft",
                urdr_xq_functions::Namespace::Validate => "validate",
                urdr_xq_functions::Namespace::Xpath => "xpath",
                urdr_xq_functions::Namespace::Urdr => "urdr",
                urdr_xq_functions::Namespace::File => "file",
            },
            function.local,
            args.len()
        ),
        OpKind::Arithmetic { op, .. } => format!("Arithmetic {}", op.symbol()),
        OpKind::Unary { negate, .. } => format!("Unary {}", if *negate { "-" } else { "+" }),
        OpKind::Range(..) => "Range".into(),
        OpKind::Concat(_) => "Concat".into(),
        OpKind::SetOperation { op, .. } => {
            format!("SetOperation {}", format!("{op:?}").to_lowercase())
        }
        OpKind::NodeComparison { op, .. } => format!(
            "NodeComparison {}",
            match op {
                NodeOrder::Is => "is",
                NodeOrder::Precedes => "<<",
                NodeOrder::Follows => ">>",
            }
        ),
        OpKind::SimpleMap { .. } => "SimpleMap".into(),
        OpKind::InstanceOf { .. } => "InstanceOf".into(),
        OpKind::TreatAs { .. } => "TreatAs".into(),
        OpKind::Cast {
            target,
            castable,
            optional,
            list,
            ..
        } => format!(
            "{} {target}{}{}",
            if *castable { "Castable" } else { "Cast" },
            if *list { "+" } else { "" },
            if *optional { "?" } else { "" }
        ),
        OpKind::Validate { mode, .. } => match mode {
            crate::ValidateMode::Strict => "Validate".into(),
            crate::ValidateMode::Lax => "Validate lax".into(),
            crate::ValidateMode::Type(t) => format!("Validate type {t}"),
        },
        OpKind::CastSchema {
            target,
            castable,
            optional,
            ..
        } => format!(
            "{} {target}{}",
            if *castable { "Castable" } else { "Cast" },
            if *optional { "?" } else { "" }
        ),
        OpKind::CastNumeric {
            castable, optional, ..
        } => format!(
            "{} xs:numeric{}",
            if *castable { "Castable" } else { "Cast" },
            if *optional { "?" } else { "" }
        ),
        OpKind::CastError {
            castable, optional, ..
        } => format!(
            "{} xs:error{}",
            if *castable { "Castable" } else { "Cast" },
            if *optional { "?" } else { "" }
        ),
        OpKind::Switch { .. } => "Switch".into(),
        OpKind::Typeswitch {
            named: Some(named), ..
        } => format!("Typeswitch (first {} cases by element name)", named.count),
        OpKind::Typeswitch { .. } => "Typeswitch".into(),
        OpKind::TryCatch { .. } => "TryCatch".into(),
        other => format!("{other:?}")
            .split([' ', '(', '{'])
            .next()
            .unwrap_or("?")
            .to_owned(),
    }
}

fn clause(c: &Clause, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    let mut line = |s: &str| {
        let _ = writeln!(out, "{pad}{s}");
    };
    match c {
        Clause::For {
            var,
            position,
            score,
            input,
            ..
        } => {
            let mut l = format!("For {}", var.name);
            if let Some(p) = position {
                l.push_str(&format!(" at {}", p.name));
            }
            if let Some(s) = score {
                l.push_str(&format!(" score {}", s.name));
            }
            line(&l);
            write(input, depth + 1, out);
        }
        Clause::Let { var, value, .. } => {
            line(&format!("Let {}", var.name));
            write(value, depth + 1, out);
        }
        Clause::Where(e) => {
            line("Where");
            write(e, depth + 1, out);
        }
        Clause::Count(v) => line(&format!("Count {}", v.name)),
        Clause::Window(w) => {
            let kind = if w.tumbling { "Tumbling" } else { "Sliding" };
            line(&format!("{kind}Window {}", w.var.name));
            write(&w.input, depth + 1, out);
            write(&w.start.when, depth + 1, out);
            if let Some((_, e)) = &w.end {
                write(&e.when, depth + 1, out);
            }
        }
        Clause::OrderBy { specs, .. } => {
            line("OrderBy");
            for s in specs {
                write(&s.key, depth + 1, out);
            }
        }
        Clause::GroupBy { keys, .. } => {
            let names: Vec<String> = keys.iter().map(|(v, _)| v.name.to_string()).collect();
            line(&format!("GroupBy {}", names.join(", ")));
        }
    }
}
