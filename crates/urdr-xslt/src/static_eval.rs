//! Static expressions: `use-when`, static parameters and variables, and
//! shadow attributes (section 3.13 of the specification). They are
//! evaluated while the stylesheet is compiled, on the shared XPath engine.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{SentSequence, Sequence};
use urdr_xq_analyze::{ExpandedName, NoModules, StaticContext};
use urdr_xq_exec::{DynamicContext, KeptRun, VarName, evaluate_to_sequence};
use urdr_xq_plan::LowerOptions;
use urdr_xq_syntax::ast::{Argument, Expr, ExprKind, Literal, Module};
use urdr_xq_syntax::{Language, Span, Version};

use crate::error::XsltError;
use crate::names::{FN_NS, XSLT_NS};
use crate::xpath::{NameContext, R, resolve_qname, walk_exprs};

/// The static variables and parameters in scope, by expanded name.
#[derive(Debug, Clone, Default)]
pub struct StaticScope {
    /// Values of static variables and parameters declared so far.
    pub values: HashMap<(String, String), Sequence>,
    /// The text of the stylesheet modules read so far, by URI: a static
    /// expression can read them with `doc`, as `doc('')` reads the module
    /// it is written in. Other documents are not available to static
    /// expressions.
    pub modules: HashMap<String, Arc<[u8]>>,
}

impl StaticScope {
    /// The values, as a compiled stylesheet keeps them.
    pub fn kept(&self) -> KeptStatics {
        let mut sending = urdr_xdm::Sending::new();
        KeptStatics {
            values: self
                .values
                .iter()
                .map(|(name, value)| (name.clone(), value.to_sent_in(&mut sending)))
                .collect(),
        }
    }
}

/// The values of a compiled stylesheet's static variables and parameters,
/// by expanded name, in the form that crosses threads (decision
/// `values-per-thread`): the stylesheet may be kept for requests that run
/// on other threads.
#[derive(Debug, Clone, Default)]
pub struct KeptStatics {
    /// The values the static variables and parameters were given when the
    /// stylesheet was compiled.
    pub values: HashMap<(String, String), SentSequence>,
}

/// What the static expressions of a stylesheet get from the host that
/// compiles it.
#[derive(Debug, Clone, Default)]
pub struct StaticHost {
    /// Runs `fn:transform` (decision `static-expressions-transform`).
    /// `None`, the default, leaves the function without a processor, as
    /// in a query of a host that offers none (`urdr:NIMP0001`).
    pub transformer: Option<Arc<dyn urdr_xq_exec::Transformer>>,
    /// Stops a static expression that runs too long or takes too much
    /// memory, with what it calls. The default never stops one.
    pub interrupt: urdr_xq_exec::Interrupt,
}

/// The namespace of the variables that stand for `doc` calls in a static
/// expression.
const STATIC_NS: &str = "urn:urdr:xslt:static";

/// Replaces each `doc('uri')` in `expr` that names a module of the
/// stylesheet (relative to `base_uri`) by a variable, and gives the
/// variables with their document nodes.
fn module_documents(
    expr: &mut Expr,
    scope: &StaticScope,
    base_uri: Option<&str>,
) -> Vec<((String, String), Sequence)> {
    let mut found: Vec<((String, String), Sequence)> = Vec::new();
    if scope.modules.is_empty() {
        return found;
    }
    let _ = walk_exprs(expr, &mut |x| {
        let ExprKind::FunctionCall { name, args } = &x.kind else {
            return Ok(());
        };
        let is_doc = name.local == "doc"
            && (name.uri.as_deref() == Some(FN_NS) || name.uri.is_none() && name.prefix.is_none());
        let [
            Argument::Expr(Expr {
                kind: ExprKind::Literal(Literal::String(href)),
                ..
            }),
        ] = args.as_slice()
        else {
            return Ok(());
        };
        if !is_doc {
            return Ok(());
        }
        let uri = match base_uri {
            Some(b) => {
                urdr_xml_parse::uri::resolve_reference(href, b).unwrap_or_else(|| href.clone())
            }
            None => href.clone(),
        };
        let Some(text) = scope.modules.get(&uri) else {
            return Ok(());
        };
        let options = urdr_xml_parse::ParseOptions {
            base_uri: Some(&uri),
            ..urdr_xml_parse::ParseOptions::default()
        };
        let Ok(tree) = urdr_xml_parse::tree::parse_tree(text, options) else {
            return Ok(());
        };
        let variable = (STATIC_NS.to_owned(), format!("doc{}", found.len()));
        x.kind = ExprKind::VarRef(urdr_xq_syntax::ast::Name {
            prefix: None,
            uri: Some(variable.0.clone()),
            local: variable.1.clone(),
            span: x.span,
        });
        found.push((
            variable,
            Sequence::one(urdr_xdm::Item::Node(tree.root_handle())),
        ));
        Ok(())
    });
    found
}

/// The `xsl` system properties, as `available-system-properties` lists
/// them.
pub(crate) const PROPERTIES: &[&str] = &[
    "version",
    "vendor",
    "vendor-url",
    "product-name",
    "product-version",
    "is-schema-aware",
    "supports-serialization",
    "supports-backwards-compatibility",
    "supports-namespace-axis",
    "supports-streaming",
    "supports-dynamic-evaluation",
    "supports-higher-order-functions",
    "xpath-version",
    "xsd-version",
];

/// Values of `system-property` for the `xsl` properties (section 20.4.3).
#[must_use]
pub fn system_property(local: &str) -> &'static str {
    match local {
        "version" => "3.0",
        "vendor" => "Urdr",
        "vendor-url" => "https://github.com/silencesys/dh--urdr",
        "product-name" => "Urdr",
        "product-version" => env!("CARGO_PKG_VERSION"),
        "is-schema-aware" => "yes",
        // Streamed modes run in the streaming executor (decision
        // `xslt-streaming-executor`); `docs/xslt.md` lists what still
        // reads the whole document.
        "supports-streaming"
        | "supports-serialization"
        | "supports-namespace-axis"
        | "supports-backwards-compatibility"
        | "supports-higher-order-functions"
        | "supports-dynamic-evaluation" => "yes",
        "xpath-version" => "3.1",
        "xsd-version" => "1.1",
        _ => "",
    }
}

/// The types built into a schema-aware processor besides the atomic
/// ones: `xs:anyType`, `xs:anySimpleType`, `xs:untyped` and the list types.
pub(crate) const NON_ATOMIC_BUILTIN_TYPES: &[&str] = &[
    "anyType",
    "anySimpleType",
    "untyped",
    "NMTOKENS",
    "IDREFS",
    "ENTITIES",
];

/// `type-available`: a built-in type, or a type `schema` defines.
pub(crate) fn type_available(
    uri: &str,
    local: &str,
    schema: Option<&urdr_xml_validate::xsd::Schema>,
) -> bool {
    (uri == crate::names::XS_NS
        && (urdr_xdm::AtomicType::from_local_name(local).is_some()
            || NON_ATOMIC_BUILTIN_TYPES.contains(&local)))
        || schema.is_some_and(|s| s.type_named(uri, local).is_some())
}

/// Whether `xsl:local` names an element this processor implements, for
/// `element-available`.
#[must_use]
pub fn element_available(local: &str) -> bool {
    crate::names::element(local).is_some()
}

/// XSLT functions a static expression may call, and whether a call with
/// `arity` arguments exists.
pub(crate) fn xslt_function(local: &str, arity: usize) -> bool {
    match local {
        "system-property" | "element-available" | "type-available" => arity == 1,
        "function-available" => arity == 1 || arity == 2,
        "available-system-properties" => arity == 0,
        _ => false,
    }
}

fn string_arg(args: &[Argument]) -> Option<&str> {
    match args.first() {
        Some(Argument::Expr(Expr {
            kind: ExprKind::Literal(Literal::String(s)),
            ..
        })) => Some(s),
        _ => None,
    }
}

fn integer_arg(args: &[Argument]) -> Option<usize> {
    match args.get(1) {
        Some(Argument::Expr(Expr {
            kind: ExprKind::Literal(Literal::Integer(s)),
            ..
        })) => s.parse().ok(),
        _ => None,
    }
}

fn literal(kind: ExprKind, span: Span) -> Expr {
    Expr::new(kind, span)
}

fn string(s: &str, span: Span) -> Expr {
    literal(ExprKind::Literal(Literal::String(s.to_owned())), span)
}

fn boolean(b: bool, span: Span) -> Expr {
    let name = urdr_xq_syntax::ast::Name {
        prefix: None,
        uri: Some(FN_NS.to_owned()),
        local: if b { "true" } else { "false" }.to_owned(),
        span,
    };
    literal(
        ExprKind::FunctionCall {
            name,
            args: Vec::new(),
        },
        span,
    )
}

/// Replaces calls to the XSLT functions a static expression may use
/// (`system-property`, `element-available`, `function-available`,
/// `type-available`, `available-system-properties`) by their values.
/// Their arguments must be string literals here when `strict`; otherwise
/// a call with another argument is left as it is. `type-available` also
/// finds the types of `schema`, the imported schema.
pub(crate) fn substitute_xslt_functions(
    e: &mut Expr,
    ctx: &NameContext,
    strict: bool,
    schema: Option<&urdr_xml_validate::xsd::Schema>,
) -> R {
    walk_exprs(e, &mut |e: &mut Expr| {
        let span = e.span;
        let ExprKind::FunctionCall { name, args } = &e.kind else {
            return Ok(());
        };
        let in_fn = name.uri.as_deref().is_none_or(|u| u == FN_NS) && name.prefix.is_none()
            || name.uri.as_deref() == Some(FN_NS);
        if !in_fn || !xslt_function(&name.local, args.len()) {
            return Ok(());
        }
        let not_literal = || {
            (
                XsltError::new(
                    "XTDE1390",
                    format!(
                        "the argument of {}() must be a string literal here",
                        name.local
                    ),
                ),
                span,
            )
        };
        let replacement = match name.local.as_str() {
            "available-system-properties" => {
                let items = PROPERTIES
                    .iter()
                    .map(|n| {
                        let qname = urdr_xq_syntax::ast::Name {
                            prefix: None,
                            uri: Some(FN_NS.to_owned()),
                            local: "QName".to_owned(),
                            span,
                        };
                        literal(
                            ExprKind::FunctionCall {
                                name: qname,
                                args: vec![
                                    Argument::Expr(string(XSLT_NS, span)),
                                    Argument::Expr(string(&format!("xsl:{n}"), span)),
                                ],
                            },
                            span,
                        )
                    })
                    .collect();
                literal(ExprKind::Sequence(items), span)
            }
            local => {
                let Some(arg) = string_arg(args) else {
                    return if strict { Err(not_literal()) } else { Ok(()) };
                };
                // Unprefixed function names are in the default function
                // namespace.
                // and type names in the default namespace for elements
                // and types. An unprefixed instruction name is in the
                // default namespace declared where the expression is
                // (`xmlns="..."`, section 3.13.3).
                let default = match local {
                    "function-available" => Some(FN_NS),
                    "type-available" => Some(ctx.default_element_namespace.as_str()),
                    "element-available" => ctx.lookup(""),
                    _ => None,
                };
                // Each function has its own code for a bad name.
                let code = match local {
                    "function-available" => "XTDE1400",
                    "element-available" => "XTDE1440",
                    "type-available" => "XTDE1428",
                    _ => "XTDE1390",
                };
                let qname = resolve_qname(arg, ctx, default).map_err(|_| {
                    (
                        XsltError::new(
                            code,
                            format!("'{arg}' is not a valid QName with a declared prefix"),
                        ),
                        span,
                    )
                })?;
                match local {
                    "system-property" => string(
                        if qname.uri == XSLT_NS {
                            system_property(&qname.local)
                        } else {
                            ""
                        },
                        span,
                    ),
                    "element-available" => boolean(
                        (qname.uri == XSLT_NS && element_available(&qname.local))
                            // EXSLT's `exsl:document` (decision
                            // `exsl-document`).
                            || (qname.uri == crate::generate::EXSLT_COMMON_NS
                                && qname.local == "document"),
                        span,
                    ),
                    "type-available" => {
                        boolean(type_available(&qname.uri, &qname.local, schema), span)
                    }
                    _ => {
                        let arity = integer_arg(args);
                        // Outside static expressions, stylesheet functions
                        // and a computed arity are for the call to decide
                        // when it runs.
                        let builtin = [XSLT_NS, FN_NS, crate::generate::EXSLT_COMMON_NS]
                            .contains(&qname.uri.as_str());
                        if !strict && (!builtin || (args.len() == 2 && arity.is_none())) {
                            return Ok(());
                        }
                        let available = if qname.uri == XSLT_NS || qname.uri == FN_NS {
                            xslt_function(&qname.local, arity.unwrap_or(1))
                                || (qname.local == "stream-available"
                                    && arity.is_none_or(|a| a == 1))
                                // The functions that need a stylesheet's
                                // dynamic context are not available in a
                                // static expression.
                                || (!strict
                                    && crate::generate::is_xslt_function(&qname.local, arity))
                                || urdr_xq_functions::lookup(FN_NS, &qname.local, Version::V3_1)
                                    .is_some_and(|f| arity.is_none_or(|a| f.accepts(a)))
                        } else if qname.uri == crate::generate::EXSLT_COMMON_NS {
                            qname.local == "node-set" && arity.is_none_or(|a| a == 1)
                        } else {
                            urdr_xq_functions::lookup(&qname.uri, &qname.local, Version::V3_1)
                                .is_some_and(|f| arity.is_none_or(|a| f.accepts(a)))
                        };
                        boolean(available, span)
                    }
                }
            }
        };
        *e = replacement;
        Ok(())
    })
}

/// How many static expressions may be evaluated one inside another: a
/// static expression that runs a transformation (`fn:transform`) has a
/// stylesheet compiled, with static expressions of its own. A stylesheet
/// that transforms itself there would otherwise use up the stack.
const MAX_NESTED: u32 = 8;

thread_local! {
    /// The static expressions being evaluated on this thread.
    static NESTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// One static expression being evaluated, until dropped.
struct Nested;

impl Nested {
    /// `None` when [`MAX_NESTED`] are being evaluated already.
    fn enter() -> Option<Self> {
        NESTED.with(|n| {
            (n.get() < MAX_NESTED).then(|| {
                n.set(n.get() + 1);
                Nested
            })
        })
    }
}

impl Drop for Nested {
    fn drop(&mut self) {
        NESTED.with(|n| n.set(n.get() - 1));
    }
}

/// Evaluates a static expression. Its names must already be resolved
/// ([`crate::xpath::resolve_names`]); `ctx` resolves the QNames passed to
/// `system-property` and its relatives, and `host` is what the
/// expression may use of the host.
///
/// # Errors
/// Static errors of the expression and dynamic errors of its evaluation,
/// with the span they are about.
pub fn evaluate(
    expr: Expr,
    ctx: &NameContext,
    scope: &StaticScope,
    base_uri: Option<&str>,
    host: &StaticHost,
) -> Result<Sequence, (XsltError, Span)> {
    evaluate_with(expr, ctx, scope, base_uri, host, false).map(|(value, _)| value)
}

/// [`evaluate`] for a value that later static expressions read (a static
/// variable or parameter). A function item in it can be called only
/// while its run lives, so with such a value comes the run, to hold
/// until the stylesheet is compiled. A function `fn:transform` returned
/// to the expression is kept with it.
///
/// A compiled stylesheet does not hold the run: when the transformation
/// runs, a call of such a function is `XPTY0004`.
///
/// # Errors
/// As [`evaluate`].
pub fn evaluate_keeping(
    expr: Expr,
    ctx: &NameContext,
    scope: &StaticScope,
    base_uri: Option<&str>,
    host: &StaticHost,
) -> Result<(Sequence, Option<KeptRun>), (XsltError, Span)> {
    evaluate_with(expr, ctx, scope, base_uri, host, true)
}

/// [`evaluate`]; with `keep`, as a run that is kept if the value holds a
/// function item.
fn evaluate_with(
    mut expr: Expr,
    ctx: &NameContext,
    scope: &StaticScope,
    base_uri: Option<&str>,
    host: &StaticHost,
    keep: bool,
) -> Result<(Sequence, Option<KeptRun>), (XsltError, Span)> {
    crate::generate::static_function_refs(&mut expr);
    substitute_xslt_functions(&mut expr, ctx, true, None)?;
    let documents = module_documents(&mut expr, scope, base_uri);
    let span = expr.span;
    let mut module = Module {
        version: None,
        module_decl: None,
        prolog: Vec::new(),
        body: Some(expr),
        span,
    };
    let mut sc = StaticContext::new(Language::XPath, Version::V3_1);
    sc.base_uri = base_uri.map(str::to_owned);
    for (ns, local) in scope.values.keys().chain(documents.iter().map(|(n, _)| n)) {
        sc.variables.push(ExpandedName::new(ns, local));
    }
    urdr_xq_analyze::analyze(&mut module, &sc, &NoModules)
        .map_err(|e| (XsltError::new(e.code(), e.message().to_owned()), e.span()))?;
    let plan = urdr_xq_plan::lower_with(
        &module,
        &LowerOptions {
            namespaces: &[],
            base_uri,
            default_collation: None,
            libraries: &[],
            places: &[],
            schemas: &[],
            collations: &[],
            no_builtin_schemas: true,
            strip_keeps_ids: true,
            typed_copy_clauses: true,
            rising_maps: None,
            documents: 0,
        },
    )
    .map_err(|e| (XsltError::new(e.code, e.message.clone()), e.span))?;
    let mut dc = DynamicContext {
        transformer: host.transformer.clone(),
        interrupt: host.interrupt.clone(),
        ..DynamicContext::default()
    };
    for ((ns, local), value) in scope
        .values
        .iter()
        .chain(documents.iter().map(|(n, v)| (n, v)))
    {
        dc.variables.insert(
            VarName {
                namespace: Arc::from(ns.as_str()),
                local: Arc::from(local.as_str()),
            },
            value.clone(),
        );
    }
    // A transformation the expression runs compiles a stylesheet, whose
    // static expressions may run transformations in turn.
    let _nested = Nested::enter().ok_or_else(|| {
        (
            XsltError::new(
                "LIMT0002",
                "static expressions run transformations nested too deeply",
            ),
            span,
        )
    })?;
    let failed = |e: urdr_xq_exec::DynamicError| {
        let (_, code) = e.code_name();
        (XsltError::new(code.to_owned(), e.message.clone()), e.span)
    };
    if !keep {
        return evaluate_to_sequence(&plan, &dc)
            .map(|value| (value, None))
            .map_err(failed);
    }
    let (value, run) = urdr_xq_exec::evaluate_kept(Arc::new(plan), dc).map_err(failed)?;
    let run = crate::call::holds_function(&value).then_some(run);
    Ok((value, run))
}

/// The effective boolean value of a static expression's result.
///
/// # Errors
/// `FORG0006` if it has none.
pub fn ebv(value: &Sequence) -> Result<bool, XsltError> {
    urdr_xq_functions::builtins::ebv(value)
        .map_err(|e| XsltError::new("FORG0006", e.message().to_owned()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;
    use crate::tree::Pos;
    use crate::xpath::{XPathText, resolve_names};

    fn eval(src: &str, scope: &StaticScope) -> Result<Sequence, XsltError> {
        let ctx = NameContext {
            namespaces: Arc::new(vec![
                ("xsl".into(), XSLT_NS.into()),
                ("xs".into(), crate::names::XS_NS.into()),
            ]),
            default_element_namespace: String::new(),
        };
        let mut x = XPathText::default();
        let mut e = x.expr(src, Pos::default()).map_err(|e| e.0)?;
        resolve_names(&mut e, &ctx).map_err(|e| e.0)?;
        evaluate(e, &ctx, scope, None, &StaticHost::default()).map_err(|e| e.0)
    }

    fn holds(src: &str) -> bool {
        ebv(&eval(src, &StaticScope::default()).unwrap()).unwrap()
    }

    #[test]
    fn xslt_functions() {
        assert!(holds("system-property('xsl:version') = '3.0'"));
        assert!(holds("element-available('xsl:if')"));
        assert!(holds("element-available('xsl:evaluate')"));
        assert!(holds("function-available('concat')"));
        assert!(holds("function-available('abs', 1)"));
        assert!(!holds("function-available('abs', 3)"));
        assert!(holds("function-available('system-property')"));
        assert!(holds("type-available('xs:integer')"));
        assert!(holds("count(available-system-properties()) > 5"));
        assert!(holds("system-property('xsl:supports-streaming') = 'yes'"));
        // By reference and by lookup too.
        assert!(holds("count(available-system-properties#0()) > 5"));
        assert!(holds(
            "count(function-lookup(QName('http://www.w3.org/2005/xpath-functions', \
             'available-system-properties'), 0)()) > 5"
        ));
        assert!(holds(
            "function-lookup(QName('http://www.w3.org/2005/xpath-functions', 'abs'), 1)(-2) = 2"
        ));
    }

    #[test]
    fn static_variables() {
        let mut scope = StaticScope::default();
        scope.values.insert(
            (String::new(), "debug".into()),
            eval("true()", &scope).unwrap(),
        );
        assert!(ebv(&eval("$debug and 1 = 1", &scope).unwrap()).unwrap());
        let err = eval("$other", &scope).unwrap_err();
        assert_eq!(err.code(), "XPST0008");
    }
}
