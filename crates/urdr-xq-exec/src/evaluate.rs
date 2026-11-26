//! `xpath:evaluate($expression, $options)` (decision `xsl-evaluate`):
//! compiles an XPath 3.1 expression while the query runs and evaluates
//! it. `xsl:evaluate` runs on it.
//!
//! The options map gives the expression's static context: namespaces,
//! default element namespace, static base URI, default collation, the
//! names of its variables, and function items it may call by name; with
//! `schema-aware` the expression also sees the schema components of the
//! calling module. The decimal formats are those of the calling module. The dynamic context
//! is the caller's, with the context item and variable values from the
//! options.
//!
//! The expression is compiled into an inline function whose parameters
//! are its variables and, when there is one, the context item. Each
//! expression and static context is compiled once per run, so evaluating
//! it again with other values reuses the plan. A function item in the
//! `functions` option becomes a declared function of the expression's
//! module that calls the item, so both `f:name(...)` and `f:name#2`
//! reach it.
//!
//! The `function-lookup` option (decision `evaluate-function-lookup`) is
//! a function of a name and an arity that `fn:function-lookup` in the
//! expression asks when it finds no function itself: `xsl:evaluate`
//! gives the XSLT functions this way, which the engine does not have.
//! Its value belongs to the call, so each call hands it to the
//! expression's program ([`crate::eval::set_lookup`]) and it is no part
//! of the key the compiled expression is kept under.
//!
//! Static errors in the expression are raised with their own codes
//! (`XPST0003`, `XPST0008`, `XPST0017` and so on); dynamic errors come
//! from running it.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use urdr_xdm::{AtomicType, AtomicValue, FunctionItem, Item, Payload, Sequence, XdmMap};
use urdr_xq_analyze::{NoModules, StaticContext};
use urdr_xq_plan::{LowerOptions, Span, VarName, lower_with};
use urdr_xq_syntax::ast::{Argument, BinaryOp, Expr, ExprKind, Name, Param, PrologDecl};
use urdr_xq_syntax::{Language, ParseOptions, Version};

use crate::DynamicError;
use crate::eval::{Cx, R, start_program, values};
use crate::functions::{Callable, apply};

/// The namespace of the names the compiled module uses for itself: the
/// function items, their parameters and the context item.
const HIDDEN: &str = "urn:urdr:xpath:hidden";

/// At most this many expressions are kept compiled per run; others are
/// compiled on each call.
const CACHE_LIMIT: usize = 256;

fn error(code: &'static str, message: impl Into<String>, span: Span) -> DynamicError {
    DynamicError::w3c(code, message, span)
}

/// What the options map gives.
#[derive(Default)]
struct Options {
    /// Prefixed namespaces, `(prefix, uri)`.
    namespaces: Vec<(String, String)>,
    /// The default element namespace: the `""` entry of `namespaces`.
    default_element_namespace: String,
    base_uri: Option<String>,
    default_collation: Option<String>,
    /// Variables, sorted by name, so compiled parameters come in a fixed
    /// order.
    variables: Vec<(VarName, Sequence)>,
    /// Named function items, one per name and arity.
    functions: Vec<FunctionItem>,
    context_item: Option<Item>,
    /// The expression sees the schema components of the calling module:
    /// its types, element and attribute declarations.
    schema_aware: bool,
    /// What `fn:function-lookup` in the expression asks when it finds no
    /// function itself: a function of a name and an arity.
    lookup: Option<Item>,
}

/// Runs `xpath:evaluate($expression, $options?)`.
pub(crate) fn evaluate(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let expression = match args.first().map(Vec::as_slice) {
        Some([Item::Atomic(a)]) if a.as_str().is_some() => a.as_str().unwrap_or_default(),
        _ => {
            return Err(error(
                "XPTY0004",
                "the expression must be one xs:string",
                span,
            ));
        }
    };
    let options = match args.get(1).map(Vec::as_slice) {
        None => Options::default(),
        Some([Item::Map(m)]) => options(m, span)?,
        Some(_) => return Err(error("XPTY0004", "the options must be one map", span)),
    };
    let key = cache_key(expression, &options, cx);
    let cached = key
        .as_ref()
        .and_then(|k| cx.q.compiled.borrow().get(k).cloned());
    let compiled = match cached {
        Some(f) => f,
        None => {
            let f = compile(expression, &options, cx, span)?;
            if let Some(k) = key {
                let mut cache = cx.q.compiled.borrow_mut();
                if cache.len() < CACHE_LIMIT {
                    cache.insert(k, f.clone());
                }
            }
            f
        }
    };
    let mut call_args: Vec<Vec<Item>> = options
        .variables
        .into_iter()
        .map(|(_, v)| v.iter().cloned().collect())
        .collect();
    if let Some(item) = options.context_item {
        call_args.push(vec![item]);
    }
    // The value belongs to the call and not to the compiled expression:
    // the expression's program has it from now on.
    if let Some(more) = options.lookup
        && let Item::Function(f) = &compiled
        && let Some(Callable::Closure(_, _, home, _)) = f.body().downcast_ref::<Callable>()
    {
        crate::eval::set_lookup(*home, more, cx);
    }
    apply(&compiled, call_args, cx, span)
}

/// The key the compiled expression is kept under: the expression, its
/// static context and the calling program, whose decimal formats it
/// has. `None` when a function item is not a declared function, whose
/// identity could not be told apart from another's.
fn cache_key(expression: &str, o: &Options, cx: &Cx<'_>) -> Option<String> {
    let mut key = String::new();
    let _ = write!(key, "{}\u{0}{expression}\u{0}", cx.q.program);
    for (p, u) in &o.namespaces {
        let _ = write!(key, "{p}={u} ");
    }
    let _ = write!(
        key,
        "\u{0}{}\u{0}{}\u{0}{}\u{0}",
        o.default_element_namespace,
        o.base_uri.as_deref().unwrap_or("\u{1}"),
        o.default_collation.as_deref().unwrap_or("\u{1}")
    );
    for (name, _) in &o.variables {
        let _ = write!(key, "Q{{{}}}{} ", name.namespace, name.local);
    }
    key.push('\u{0}');
    for f in &o.functions {
        let Some(Callable::User(home, index, _)) = f.body().downcast_ref::<Callable>() else {
            return None;
        };
        let _ = write!(key, "{}:{}:{index} ", home.run, home.program);
    }
    key.push(if o.context_item.is_some() { '1' } else { '0' });
    key.push(if o.lookup.is_some() { '1' } else { '0' });
    key.push(if o.schema_aware { '1' } else { '0' });
    Some(key)
}

/// Compiles the expression into a function item, in a program of its
/// own within the run.
fn compile(expression: &str, o: &Options, cx: &Cx<'_>, span: Span) -> R<Item> {
    let static_error = |code: &'static str, message: &str| {
        error(
            code,
            format!("the evaluated expression has a static error: {message}"),
            span,
        )
    };
    let parse_options = ParseOptions {
        language: Language::XPath,
        version: Version::V3_1,
        xml11: false,
        update: false,
    };
    let mut module = urdr_xq_syntax::parse(expression, parse_options)
        .map_err(|e| static_error(e.code(), e.message()))?;
    let Some(body) = module.body.take() else {
        return Err(static_error("XPST0003", "it is empty"));
    };
    let at = |kind: ExprKind| Expr {
        kind,
        span: Span::default(),
    };
    let hidden = |local: String| Name {
        prefix: None,
        uri: Some(HIDDEN.to_owned()),
        local,
        span: Span::default(),
    };
    // The decimal formats of the calling module.
    for d in cx.q.scope.decimal_formats.iter() {
        module.prolog.push(PrologDecl::DecimalFormat {
            name: d.name.as_ref().map(|n| Name {
                prefix: None,
                uri: Some(n.namespace.to_string()),
                local: n.local.to_string(),
                span: Span::default(),
            }),
            properties: d.properties.clone(),
            span: Span::default(),
        });
    }
    // Each function item is an external variable, and a declared function
    // of its name that calls it.
    let mut externals = HashMap::new();
    for (i, f) in o.functions.iter().enumerate() {
        let Some(name) = f.name() else { continue };
        let item = hidden(format!("f{i}"));
        externals.insert(
            VarName {
                namespace: Arc::from(HIDDEN),
                local: Arc::from(item.local.as_str()),
            },
            Sequence::one(Item::Function(f.clone())),
        );
        module.prolog.push(PrologDecl::Variable {
            annotations: Vec::new(),
            name: item.clone(),
            ty: None,
            external: true,
            value: None,
            span: Span::default(),
        });
        let params: Vec<Name> = (0..f.arity()).map(|j| hidden(format!("a{j}"))).collect();
        module.prolog.push(PrologDecl::Function {
            annotations: Vec::new(),
            name: Name {
                prefix: None,
                uri: Some(name.namespace().unwrap_or("").to_owned()),
                local: name.local_name().to_owned(),
                span: Span::default(),
            },
            params: params
                .iter()
                .map(|n| Param {
                    name: n.clone(),
                    ty: None,
                })
                .collect(),
            ret: None,
            external: false,
            body: Some(at(ExprKind::DynamicCall {
                base: Box::new(at(ExprKind::VarRef(item))),
                args: params
                    .into_iter()
                    .map(|n| Argument::Expr(at(ExprKind::VarRef(n))))
                    .collect(),
            })),
            span: Span::default(),
        });
    }
    // The body: a function of the variables and the context item.
    let mut params: Vec<Param> = o
        .variables
        .iter()
        .map(|(n, _)| Param {
            name: Name {
                prefix: None,
                uri: Some(n.namespace.to_string()),
                local: n.local.to_string(),
                span: Span::default(),
            },
            ty: None,
        })
        .collect();
    let body = if o.context_item.is_some() {
        let context = hidden("context".to_owned());
        params.push(Param {
            name: context.clone(),
            ty: None,
        });
        // `$context ! (body)`: the context item, at position 1 of 1.
        at(ExprKind::Binary {
            op: BinaryOp::SimpleMap,
            lhs: Box::new(at(ExprKind::VarRef(context))),
            rhs: Box::new(body),
        })
    } else {
        body
    };
    module.body = Some(at(ExprKind::InlineFunction {
        annotations: Vec::new(),
        params,
        ret: None,
        body: Some(Box::new(body)),
    }));

    let collations: Vec<(String, String)> =
        cx.q.host_collations()
            .iter()
            .map(|(u, k)| (u.to_string(), k.to_string()))
            .collect();
    let mut sc = StaticContext::new(Language::XPath, Version::V3_1);
    sc.namespaces.extend(o.namespaces.iter().cloned());
    sc.default_element_namespace
        .clone_from(&o.default_element_namespace);
    sc.base_uri.clone_from(&o.base_uri);
    sc.default_collation.clone_from(&o.default_collation);
    sc.collations = collations.iter().map(|(u, _)| u.clone()).collect();
    let schemas: &[Arc<urdr_xml_validate::xsd::Schema>] = if o.schema_aware {
        &cx.q.scope.schemas.0
    } else {
        &[]
    };
    sc.schema = schemas.first().cloned();
    urdr_xq_analyze::analyze(&mut module, &sc, &NoModules)
        .map_err(|e| static_error(e.code(), e.message()))?;
    let plan = lower_with(
        &module,
        &LowerOptions {
            namespaces: &o.namespaces,
            base_uri: o.base_uri.as_deref(),
            default_collation: o.default_collation.as_deref(),
            libraries: &[],
            places: &[],
            collations: &collations,
            schemas,
            no_builtin_schemas: !cx.q.scope.builtin_schemas,
            strip_keeps_ids: cx.q.scope.strip_keeps_ids,
            typed_copy_clauses: cx.q.scope.typed_copy_clauses,
            rising_maps: cx.q.scope.rising_maps.as_deref(),
            // The expression reads the documents the code that compiles
            // it reads.
            documents: cx.scope().documents,
        },
    )
    .map_err(|e| {
        let e = DynamicError::from(e);
        DynamicError { span, ..e }
    })?;
    let inner = start_program(&plan, None, externals, cx, span)?;
    match values(crate::load::body_of(&plan), &inner)?.as_slice() {
        [f @ Item::Function(_)] => Ok(f.clone()),
        _ => Err(error(
            "XPTY0004",
            "the evaluated expression did not compile to a function",
            span,
        )),
    }
}

/// Reads the options map. Unknown keys are ignored.
fn options(map: &XdmMap, span: Span) -> R<Options> {
    let mut out = Options::default();
    let wrong = |what: &str| {
        error(
            "XPTY0004",
            format!("the option {what} has the wrong type"),
            span,
        )
    };
    let one_string = |v: &Sequence, what: &str| -> R<String> {
        match v.iter().collect::<Vec<_>>().as_slice() {
            [Item::Atomic(a)] if a.as_str().is_some() => {
                Ok(a.as_str().unwrap_or_default().to_owned())
            }
            _ => Err(wrong(what)),
        }
    };
    if let Some(v) = map.get(&AtomicValue::string("namespaces")) {
        let items: Vec<&Item> = v.iter().collect();
        let [Item::Map(ns)] = items.as_slice() else {
            return Err(wrong("namespaces"));
        };
        for (prefix, uri) in ns.iter() {
            let Some(prefix) = prefix.as_str() else {
                return Err(wrong("namespaces"));
            };
            let uri = one_string(uri, "namespaces")?;
            if prefix.is_empty() {
                out.default_element_namespace = uri;
            } else {
                out.namespaces.push((prefix.to_owned(), uri));
            }
        }
        out.namespaces.sort();
    }
    if let Some(v) = map.get(&AtomicValue::string("base-uri")) {
        out.base_uri = Some(one_string(v, "base-uri")?);
    }
    if let Some(v) = map.get(&AtomicValue::string("default-collation")) {
        out.default_collation = Some(one_string(v, "default-collation")?);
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
            out.variables.push((
                VarName {
                    namespace: Arc::from(q.namespace().unwrap_or("")),
                    local: Arc::from(q.local_name()),
                },
                value.clone(),
            ));
        }
        out.variables
            .sort_by(|a, b| (&*a.0.namespace, &*a.0.local).cmp(&(&*b.0.namespace, &*b.0.local)));
    }
    if let Some(v) = map.get(&AtomicValue::string("functions")) {
        for item in v.iter() {
            let Item::Function(f) = item else {
                return Err(wrong("functions"));
            };
            let Some(name) = f.name() else {
                return Err(wrong("functions"));
            };
            let same = |g: &FunctionItem| g.name() == Some(name) && g.arity() == f.arity();
            if !out.functions.iter().any(same) {
                out.functions.push(f.clone());
            }
        }
    }
    if let Some(v) = map.get(&AtomicValue::string("function-lookup")) {
        match v.iter().collect::<Vec<_>>().as_slice() {
            [item @ Item::Function(f)] if f.arity() == 2 => out.lookup = Some((*item).clone()),
            _ => return Err(wrong("function-lookup")),
        }
    }
    if let Some(v) = map.get(&AtomicValue::string("context-item")) {
        match v.len() {
            0 => {}
            1 => out.context_item = v.iter().next().cloned(),
            _ => return Err(wrong("context-item")),
        }
    }
    if let Some(v) = map.get(&AtomicValue::string("schema-aware")) {
        out.schema_aware = match v.iter().collect::<Vec<_>>().as_slice() {
            [Item::Atomic(a)] => match a.payload() {
                Payload::Boolean(b) => *b,
                _ => return Err(wrong("schema-aware")),
            },
            _ => return Err(wrong("schema-aware")),
        };
    }
    Ok(out)
}
