//! `fn:load-xquery-module` (Functions and Operators 3.1, section 16.3.2):
//! loads a library module while the query runs and returns its public
//! variables and functions in a map.
//!
//! The module comes from the host's [`ModuleSource`]
//! (`DynamicContext::modules`); without one the function is switched off
//! and every call fails with `FOQM0006`, so a query cannot make the server
//! read files. The module is
//! analyzed and planned like an `import module`, then runs as a program of
//! its own within the query: its functions keep their own prolog, global
//! variables and context item, and its function items may be called from
//! the query like any other.
//!
//! The host is told the static base URI of the code that makes the call,
//! so a relative location hint means what the `at` location of an `import
//! module` there would: in a library module, a place next to that module.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{AtomicType, AtomicValue, FunctionItem, Item, Payload, QName, Sequence, XdmMap};
use urdr_xq_analyze::{ModuleResolver, StaticContext, analyze_program, ns};
use urdr_xq_plan::{LowerOptions, Op, OpKind, Span, VarName, lower_with};
use urdr_xq_syntax::ast::{Annotation, Module, PrologDecl};
use urdr_xq_syntax::{Language, Version};

use crate::eval::{Cx, R, start_program, values};
use crate::functions::Callable;
use crate::{DynamicError, ModuleSource};

fn error(code: &'static str, message: impl Into<String>, span: Span) -> DynamicError {
    DynamicError::w3c(code, message, span)
}

/// What the caller asked for in the options map.
#[derive(Default)]
struct Options {
    hints: Vec<String>,
    context_item: Option<Item>,
    variables: HashMap<VarName, Sequence>,
}

/// Runs `fn:load-xquery-module($uri, $options?)`.
pub(crate) fn load_xquery_module(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let uri = match args.first().map(Vec::as_slice) {
        Some([Item::Atomic(a)]) if a.as_str().is_some() => {
            a.as_str().unwrap_or_default().trim().to_owned()
        }
        _ => {
            return Err(error(
                "XPTY0004",
                "the module URI must be one xs:string",
                span,
            ));
        }
    };
    if uri.is_empty() {
        return Err(error("FOQM0001", "the module URI is empty", span));
    }
    let options = match args.get(1).map(Vec::as_slice) {
        None => Options::default(),
        Some([Item::Map(m)]) => options(m, span)?,
        Some(_) => return Err(error("XPTY0004", "the options must be one map", span)),
    };
    let Some(source) = cx.q.ctx.modules.clone() else {
        // Functions and Operators 3.1, section 16.3.2: `FOQM0006` when
        // "use of the function has been disabled".
        return Err(error(
            "FOQM0006",
            "fn:load-xquery-module is not available here: this host offers no XQuery modules",
            span,
        ));
    };
    let resolver = Resolver(&*source);
    let base = cx.base_uri().map(|b| &**b);
    match resolver.library(&uri, &options.hints, base) {
        Ok(found) if !found.is_empty() => {}
        Ok(_) => {
            return Err(error(
                "FOQM0002",
                format!("no module with namespace '{uri}' was found"),
                span,
            ));
        }
        Err(why) => {
            return Err(error(
                "FOQM0002",
                format!("no module with namespace '{uri}' was found: {why}"),
                span,
            ));
        }
    }
    // First the module's public names, then a main module that reads its
    // variables: `[$m:a, $m:b, ...]`. The hints go in the import, so the
    // host finds the module where the caller said, and the import has the
    // caller's base URI, so a relative hint finds the same module.
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.base_uri = base.map(str::to_owned);
    let at = if options.hints.is_empty() {
        String::new()
    } else {
        let hints: Vec<String> = options
            .hints
            .iter()
            .map(|h| format!("\"{}\"", escape(h)))
            .collect();
        format!(" at {}", hints.join(", "))
    };
    let import = format!("import module namespace m = \"{}\"{at};\n", escape(&uri));
    let program = analyze_program(&format!("{import}()"), &ctx, &resolver).map_err(|e| {
        error(
            "FOQM0003",
            format!(
                "the module '{uri}' has a static error: {} {}",
                e.code(),
                e.message()
            ),
            span,
        )
    })?;
    let public = Public::of(&program.libraries, &uri);
    let body = public
        .variables
        .iter()
        .map(|v| format!("$m:{v}"))
        .collect::<Vec<_>>()
        .join(", ");
    let program = analyze_program(&format!("{import}[{body}]"), &ctx, &resolver)
        .map_err(|e| error("FOQM0003", e.message().to_owned(), span))?;
    let places = crate::module_places(&program.sources);
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            libraries: &program.libraries,
            places: &places,
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    )
    .map_err(DynamicError::from)?;

    let inner = start_program(&plan, options.context_item, options.variables, cx, span)?;
    let values = match values(body_of(&plan), &inner)?.as_slice() {
        [Item::Array(a)] => a.members().to_vec(),
        _ => Vec::new(),
    };
    let mut variables = XdmMap::new();
    for (local, value) in public.variables.iter().zip(values) {
        variables.insert(
            AtomicValue::qname(QName::new(Some(&uri), None, local)),
            value,
        );
    }
    let mut functions = XdmMap::new();
    for (local, arities) in &public.functions {
        let name = QName::new(Some(&uri), None, local);
        let mut by_arity = XdmMap::new();
        for &arity in arities {
            let Some(index) = inner.q.functions.iter().position(|f| {
                *f.name.namespace == *uri && *f.name.local == **local && f.params.len() == arity
            }) else {
                continue;
            };
            let item = FunctionItem::new(
                Some(name.clone()),
                arity,
                std::rc::Rc::new(Callable::User(
                    crate::eval::Home::of(&inner),
                    index,
                    Arc::new(crate::functions::declared_signature(
                        &inner.q.functions[index].params,
                        inner.q.functions[index].ret.as_ref(),
                    )),
                )),
            );
            by_arity.insert(
                AtomicValue::integer(i64::try_from(arity).unwrap_or(i64::MAX)),
                Sequence::one(Item::Function(item)),
            );
        }
        functions.insert(AtomicValue::qname(name), Sequence::one(Item::Map(by_arity)));
    }
    let mut result = XdmMap::new();
    result.insert(
        AtomicValue::string("variables"),
        Sequence::one(Item::Map(variables)),
    );
    result.insert(
        AtomicValue::string("functions"),
        Sequence::one(Item::Map(functions)),
    );
    Ok(vec![Item::Map(result)])
}

/// The query body of a lowered main module.
pub(crate) fn body_of(plan: &Op) -> &Op {
    match &plan.kind {
        OpKind::Program { body, .. } => body,
        _ => plan,
    }
}

/// Reads the options map (F&O 3.1, section 16.3.2). Unknown keys and
/// `vendor-options` are ignored.
fn options(map: &XdmMap, span: Span) -> R<Options> {
    let mut out = Options::default();
    let wrong = |what: &str| {
        error(
            "XPTY0004",
            format!("the option {what} has the wrong type"),
            span,
        )
    };
    if let Some(v) = map.get(&AtomicValue::string("xquery-version")) {
        let version = match v.iter().collect::<Vec<_>>().as_slice() {
            [Item::Atomic(a)] if a.is_numeric() => urdr_xsd_types::to_string(a),
            _ => return Err(wrong("xquery-version")),
        };
        // Urdr runs XQuery 3.1, which also runs 1.0 and 3.0 modules.
        if !matches!(version.as_str(), "1" | "1.0" | "3" | "3.0" | "3.1") {
            return Err(error(
                "FOQM0006",
                format!("no processor for XQuery version {version} is available"),
                span,
            ));
        }
    }
    if let Some(v) = map.get(&AtomicValue::string("location-hints")) {
        for item in v.iter() {
            match item {
                Item::Atomic(a) if a.as_str().is_some() => {
                    out.hints.push(a.as_str().unwrap_or_default().to_owned());
                }
                _ => return Err(wrong("location-hints")),
            }
        }
    }
    if let Some(v) = map.get(&AtomicValue::string("context-item")) {
        match v.len() {
            0 => {}
            1 => out.context_item = v.iter().next().cloned(),
            _ => return Err(wrong("context-item")),
        }
    }
    // Urdr has no vendor options, but they must be a map(xs:QName, item()*).
    if let Some(v) = map.get(&AtomicValue::string("vendor-options")) {
        let items: Vec<&Item> = v.iter().collect();
        let [Item::Map(vendor)] = items.as_slice() else {
            return Err(wrong("vendor-options"));
        };
        if vendor
            .keys()
            .any(|k| k.type_annotation() != AtomicType::QName)
        {
            return Err(wrong("vendor-options"));
        }
    }
    if let Some(v) = map.get(&AtomicValue::string("variables")) {
        let items: Vec<&Item> = v.iter().collect();
        let [Item::Map(vars)] = items.as_slice() else {
            return Err(wrong("variables"));
        };
        for (key, value) in vars.iter() {
            let Payload::QName(q) = key.payload() else {
                return Err(wrong("variables"));
            };
            if key.type_annotation() != AtomicType::QName {
                return Err(wrong("variables"));
            }
            out.variables.insert(
                VarName {
                    namespace: Arc::from(q.namespace().unwrap_or("")),
                    local: Arc::from(q.local_name()),
                },
                value.clone(),
            );
        }
    }
    Ok(out)
}

/// The public variables and functions a module's files declare.
#[derive(Default)]
struct Public {
    /// Local names, in declaration order.
    variables: Vec<String>,
    /// Local names with their arities, in declaration order.
    functions: Vec<(String, Vec<usize>)>,
}

impl Public {
    fn of(libraries: &[Module], uri: &str) -> Self {
        let mut out = Public::default();
        let own = |m: &&Module| {
            m.module_decl
                .as_ref()
                .is_some_and(|d| collapse(&d.uri) == uri)
        };
        for module in libraries.iter().filter(own) {
            for decl in &module.prolog {
                match decl {
                    PrologDecl::Variable {
                        annotations, name, ..
                    } if !private(annotations) => out.variables.push(name.local.clone()),
                    PrologDecl::Function {
                        annotations,
                        name,
                        params,
                        ..
                    } if !private(annotations) => {
                        match out.functions.iter_mut().find(|(n, _)| *n == name.local) {
                            Some((_, arities)) => arities.push(params.len()),
                            None => out.functions.push((name.local.clone(), vec![params.len()])),
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }
}

fn private(annotations: &[Annotation]) -> bool {
    annotations
        .iter()
        .any(|a| a.name.uri.as_deref() == Some(ns::XQUERY) && a.name.local == "private")
}

/// A URI as the analyzer compares it: whitespace collapsed.
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Escapes a URI for a string literal in generated XQuery.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;")
}

/// The host's modules as the analyzer asks for them.
struct Resolver<'s>(&'s dyn ModuleSource);

impl ModuleResolver for Resolver<'_> {
    fn resolve(&self, namespace: &str, locations: &[String]) -> Vec<String> {
        self.0.resolve(namespace, locations)
    }

    fn library(
        &self,
        namespace: &str,
        locations: &[String],
        base: Option<&str>,
    ) -> Result<Vec<urdr_xq_analyze::LibrarySource>, String> {
        self.0.library(namespace, locations, base)
    }

    fn schema(
        &self,
        namespace: &str,
        locations: &[String],
    ) -> Result<Option<Arc<urdr_xml_validate::xsd::Schema>>, urdr_xq_analyze::SchemaImportError>
    {
        self.0.schema(namespace, locations)
    }
}
