//! Lowering the analyzed syntax tree to plan operators.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{AtomicType, NodeKind};
use urdr_xml_validate::xsd;
use urdr_xq_syntax::Version;
use urdr_xq_syntax::ast::{
    self, BinaryOp, Expr, ExprKind, KindTest, Literal, Module, PathRoot, PrologDecl, StepKind,
};
use urdr_xsd_types::{Comparison, NoPrefixes};

use crate::{
    ArithOp, Axis, CATCH_VARIABLES, Catch, Clause, ContextItemDecl, CopyNamespaces,
    DecimalFormatDecl, ErrorTest, FunctionRef, InlineFunction, InsertPosition, ItemTest, LocalVar,
    LookupKey, ModulePlace, NodeName, NodeOrder, NodeTest, Occurrence, Op, OpKind, OrderSpec,
    Param, PlanError, SeqType, SetOp, Span, StaticScope, TypeCase, UserFunction, VarName,
    VarSource, Window, WindowCondition,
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
    lower_in(module, &[])
}

/// Lowers a main module whose static context binds `namespaces`, as
/// `(prefix, uri)`, besides the predeclared prefixes: they resolve
/// prefixes that only lowering sees, such as those in `xs:QName('p:n')`
/// and in computed constructor names.
///
/// # Errors
/// As [`lower`].
pub fn lower_in(module: &Module, namespaces: &[(String, String)]) -> R {
    lower_with_base(module, namespaces, None)
}

/// Lowers a main module as [`lower_in`] does, with the static base URI the
/// host gives (`declare base-uri` in the prolog resolves against it).
///
/// # Errors
/// As [`lower`].
pub fn lower_with_base(
    module: &Module,
    namespaces: &[(String, String)],
    base_uri: Option<&str>,
) -> R {
    lower_with(
        module,
        &LowerOptions {
            namespaces,
            base_uri,
            default_collation: None,
            libraries: &[],
            collations: &[],
            ..LowerOptions::default()
        },
    )
}

/// What the host's static context gives lowering.
#[derive(Debug, Clone, Copy, Default)]
pub struct LowerOptions<'a> {
    /// Namespace bindings besides the predeclared prefixes, as
    /// `(prefix, uri)` (see [`lower_in`]).
    pub namespaces: &'a [(String, String)],
    /// The static base URI; `declare base-uri` resolves against it.
    pub base_uri: Option<&'a str>,
    /// The default collation, an absolute URI, unless the query declares
    /// its own (`declare default collation`). `None` for the codepoint
    /// collation. An XPath expression has no prolog, so this is the only
    /// way to give it another default collation.
    pub default_collation: Option<&'a str>,
    /// The library modules the main module imports, analyzed
    /// (`urdr_xq_analyze::analyze_program`). Their functions and variables
    /// are lowered with the main module's.
    pub libraries: &'a [Module],
    /// Where each of [`LowerOptions::libraries`] came from, in the same
    /// order; a library past its end, or with `None`, has the host's base
    /// URI and its errors are not placed. A placed library's
    /// [`ModulePlace::base_uri`] is its static base URI: relative literal
    /// URIs of `fn:doc` and the like in it are resolved against it here,
    /// so a host that reads documents before the query runs finds them.
    pub places: &'a [Option<ModulePlace>],
    /// Collations the host defines under its own URIs, as `(uri, known)`:
    /// `uri` names the collation that `known`, a URI Urdr knows
    /// (`urdr_collation::Collation::from_uri`), names. The plan carries
    /// them to the evaluator.
    pub collations: &'a [(String, String)],
    /// The in-scope schema definitions (`urdr_xq_analyze::Program`'s
    /// `schemas`): the types and declarations sequence types, casts and
    /// constructor functions name.
    pub schemas: &'a [Arc<xsd::Schema>],
    /// The host is not schema-aware (an XSLT stylesheet): the evaluator
    /// uses no built-in schemas, so `fn:json-to-xml` with `validate:
    /// true()` raises `FOJS0004` and `fn:analyze-string` results stay
    /// untyped unless a schema in [`LowerOptions::schemas`] declares them.
    pub no_builtin_schemas: bool,
    /// The host is XSLT, where a copy that loses its types under
    /// `construction strip` keeps the `is-id` and `is-idrefs` properties
    /// of the original (XSLT 3.0, section 11.9.2), so that `fn:id` and
    /// `fn:idref` still find it. XQuery keeps only `xml:id`.
    pub strip_keeps_ids: bool,
    /// The host is XSLT, which makes its deep copies (`xsl:copy-of`,
    /// copies of `xsl:sequence` results) with `transform with {}`: those
    /// copies follow the construction mode, as node constructors copy.
    /// In XQuery the copies of `copy … modify` and `transform with` are
    /// untyped (XQuery Update 3.0, section 5.6).
    pub typed_copy_clauses: bool,
    /// The host is XSLT with `xsl:result-document`: a map that has this
    /// key, found among the items of an element constructor's content, is
    /// left out of the content and follows the element in the
    /// constructor's result, so that it reaches the top of the result
    /// through any number of elements. Such a map inside an array, or in
    /// the content of any other node, is the error it is in XQuery.
    pub rising_maps: Option<&'a str>,
    /// The host's document set the module's code reads
    /// ([`StaticScope::documents`]); 0 for the context's own. An
    /// expression compiled at run time takes it from the code that
    /// compiles it.
    pub documents: u32,
}

/// Lowers a main module with the host's static context.
///
/// # Errors
/// As [`lower`], and `XQST0038` for a default collation Urdr does not know.
pub fn lower_with(module: &Module, options: &LowerOptions<'_>) -> R {
    let namespaces = options.namespaces;
    // `declare base-uri` resolves against the host's base URI, or a
    // library's place.
    let places: Vec<Option<Arc<ModulePlace>>> = std::iter::once(None)
        .chain(
            (0..options.libraries.len())
                .map(|i| options.places.get(i).cloned().flatten().map(Arc::new)),
        )
        .collect();
    let base_uri_of = |module: &Module, place: Option<&Arc<ModulePlace>>| {
        let mut base_uri = match place {
            Some(p) => Some(p.base_uri.to_string()),
            None => options.base_uri.map(str::to_owned),
        };
        for d in &module.prolog {
            if let PrologDecl::BaseUri { uri, .. } = d {
                base_uri = Some(match &base_uri {
                    Some(b) => urdr_xq_functions::builtins::resolve_uri(uri, b)
                        .unwrap_or_else(|_| uri.clone()),
                    None => uri.clone(),
                });
            }
        }
        base_uri.as_deref().map(Arc::from)
    };
    let host_namespaces: Vec<(Arc<str>, Arc<str>)> = PREDECLARED
        .iter()
        .map(|(p, u)| (Arc::from(*p), Arc::from(*u)))
        .chain(
            namespaces
                .iter()
                .map(|(p, u)| (Arc::from(p.as_str()), Arc::from(u.as_str()))),
        )
        .collect();
    let mut l = Lower {
        collations: options
            .collations
            .iter()
            .map(|(u, k)| (Arc::from(u.as_str()), Arc::from(k.as_str())))
            .collect(),
        schemas: options.schemas.iter().cloned().collect(),
        ..Lower::default()
    };
    if let Some(uri) = options.default_collation.filter(|u| *u != CODEPOINT) {
        if !l.knows_collation(uri) {
            return Err(PlanError::w3c(
                "XQST0038",
                format!("the default collation {uri} is not a collation Urdr knows"),
                module.span,
            ));
        }
        l.default_collation = Some(Arc::from(uri));
    }
    // The host's default collation is the default of every module; a
    // module's own `declare default collation` is for that module only
    // (XQuery 3.1, section 4.4).
    let host_collation = l.default_collation.clone();
    // The main module is module 0, the libraries follow. Global variables
    // may refer to ones declared later (XQuery 3.0), in any module: each
    // is lowered when first needed, with the prolog settings of its own
    // module. Functions are numbered first, so that any expression may
    // call any of them.
    let modules: Vec<&Module> = std::iter::once(module)
        .chain(options.libraries.iter())
        .collect();
    let mut function_decls = Vec::new();
    for (m, module) in modules.iter().enumerate() {
        for decl in &module.prolog {
            match decl {
                PrologDecl::Variable { name, .. } => {
                    l.declared.insert(var_name(name), (decl, m));
                }
                PrologDecl::Function { name, params, .. } => {
                    l.functions
                        .insert((var_name(name), params.len()), function_decls.len());
                    function_decls.push((decl, m));
                }
                _ => {}
            }
        }
    }
    // First the settings of every module, which variables need.
    for (m, module) in modules.iter().enumerate() {
        l.namespaces.clone_from(&host_namespaces);
        l.base_uri = base_uri_of(module, places[m].as_ref());
        l.boundary_preserve = false;
        l.copy = CopyNamespaces::default();
        l.empty_greatest = false;
        l.default_collation.clone_from(&host_collation);
        l.module = m;
        if let Some(decl) = &module.module_decl {
            l.namespaces
                .push((Arc::from(decl.prefix.as_str()), Arc::from(decl.uri.trim())));
        }
        for decl in &module.prolog {
            if !matches!(decl, PrologDecl::Variable { .. }) {
                l.declaration(decl)?;
            }
        }
        l.settings.push(l.save());
    }
    // What the evaluator needs of each module's static context. A query
    // with libraries wraps each module's code in its own.
    for (m, (settings, module)) in l.settings.iter().zip(&modules).enumerate() {
        let decimal_formats: Vec<DecimalFormatDecl> = module
            .prolog
            .iter()
            .filter_map(|d| match d {
                PrologDecl::DecimalFormat {
                    name, properties, ..
                } => Some(DecimalFormatDecl {
                    name: name.as_ref().map(var_name),
                    properties: properties.clone(),
                }),
                _ => None,
            })
            .collect();
        l.scopes.push(Arc::new(StaticScope {
            namespaces: settings.namespaces.as_slice().into(),
            decimal_formats: decimal_formats.into(),
            base_uri: settings.base_uri.clone(),
            schemas: crate::Schemas(Arc::clone(&l.schemas)),
            builtin_schemas: !options.no_builtin_schemas,
            strip_keeps_ids: options.strip_keeps_ids,
            typed_copy_clauses: options.typed_copy_clauses,
            rising_maps: options.rising_maps.map(Arc::from),
            documents: options.documents,
            module: places[m].clone(),
            revalidation: module.prolog.iter().find_map(|d| match d {
                PrologDecl::Revalidation {
                    mode: ast::Revalidation::Strict,
                    ..
                } => Some(crate::ValidateMode::Strict),
                PrologDecl::Revalidation {
                    mode: ast::Revalidation::Lax,
                    ..
                } => Some(crate::ValidateMode::Lax),
                _ => None,
            }),
            construction_strip: module.prolog.iter().any(|d| {
                matches!(
                    d,
                    PrologDecl::Construction {
                        preserve: false,
                        ..
                    }
                )
            }),
        }));
    }
    l.scoped = modules.len() > 1;
    l.restore(l.settings[0].clone());
    l.module = 0;
    for (m, module) in modules.iter().enumerate() {
        for decl in &module.prolog {
            if matches!(decl, PrologDecl::Variable { .. }) {
                l.in_module(m, |l| l.declaration(decl))?;
            }
        }
    }
    let mut functions = Vec::with_capacity(function_decls.len());
    for (decl, m) in function_decls {
        functions.push(l.in_module(m, |l| l.function(decl))?);
    }
    let context_item = l.context_item_decl(&modules)?;
    let body = match &module.body {
        Some(body) => l.expr(body)?,
        None => {
            // A query needs a main module (XQuery 3.1, section 5); the
            // specification gives no code for running a library, so this
            // is the grammar error.
            return Err(PlanError::w3c(
                "XPST0003",
                "a library module cannot be run as a query; only a main module can",
                module.span,
            ));
        }
    };
    let scope = Arc::clone(&l.scopes[0]);
    if functions.is_empty()
        && *scope == StaticScope::predeclared()
        && l.default_collation.is_none()
        && l.base_uri.is_none()
        && l.collations.is_empty()
        && context_item.is_none()
    {
        return Ok(body);
    }
    let span = body.span;
    Ok(Op::new(
        OpKind::Program {
            functions: functions.into(),
            default_collation: l.default_collation.clone(),
            scope,
            base_uri: l.base_uri.clone(),
            collations: Arc::clone(&l.collations),
            context_item,
            body: Box::new(body),
        },
        span,
    ))
}

/// A namespace binding, as `(prefix, uri)`.
type Binding = (Arc<str>, Arc<str>);

/// Lowering state: the global variables declared so far, the local
/// variables in scope, and prolog settings.
#[derive(Default)]
struct Lower<'m> {
    /// Global variable declarations of every module, by name, with the
    /// module they are declared in.
    declared: HashMap<VarName, (&'m PrologDecl, usize)>,
    /// The module being lowered: 0 for the main module, then the
    /// libraries in [`LowerOptions::libraries`] order.
    module: usize,
    /// The prolog settings of each module.
    settings: Vec<Settings>,
    /// Global variables being lowered, to find circular definitions.
    in_progress: Vec<VarName>,
    globals: HashMap<VarName, VarSource>,
    /// Local variables in scope, innermost last.
    scope: Vec<LocalVar>,
    /// The next local variable number.
    next_local: u32,
    /// `declare default order empty greatest`.
    empty_greatest: bool,
    /// `declare default collation`, unless it is the codepoint collation.
    default_collation: Option<Arc<str>>,
    /// Declared functions, by name and arity, to their index.
    functions: HashMap<(VarName, usize), usize>,
    /// Statically known namespaces as `(prefix, uri)`, innermost last;
    /// an empty prefix is the default element namespace.
    namespaces: Vec<(Arc<str>, Arc<str>)>,
    /// `declare boundary-space preserve`.
    boundary_preserve: bool,
    /// `declare copy-namespaces`.
    copy: CopyNamespaces,
    /// The computed element or document constructor lowered next is the
    /// one of a `urdr:copy-base-uri` pragma, and this gives the node it
    /// copies.
    copy_base: Option<Box<Op>>,
    /// The static base URI.
    base_uri: Option<Arc<str>>,
    /// Namespace declaration attributes of the enclosing direct element
    /// constructors, innermost last.
    direct_namespaces: Vec<Binding>,
    /// Collations the host defines ([`LowerOptions::collations`]).
    collations: Arc<[(Arc<str>, Arc<str>)]>,
    /// The static context of each module, for the evaluator.
    scopes: Vec<Arc<StaticScope>>,
    /// The query imports library modules: function bodies, inline
    /// function bodies and variable initializers are wrapped in their
    /// module's [`OpKind::Scope`].
    scoped: bool,
    /// The in-scope schema definitions ([`LowerOptions::schemas`]).
    schemas: Arc<[Arc<xsd::Schema>]>,
    /// The construction mode an enclosing `urdr:construction` pragma
    /// sets, `true` for `strip`.
    construction: Option<bool>,
    /// The document set an enclosing `urdr:documents` pragma names
    /// ([`StaticScope::documents`]).
    documents: Option<u32>,
}

/// The prolog settings that differ between modules.
#[derive(Clone)]
struct Settings {
    namespaces: Vec<(Arc<str>, Arc<str>)>,
    base_uri: Option<Arc<str>>,
    boundary_preserve: bool,
    copy: CopyNamespaces,
    empty_greatest: bool,
    default_collation: Option<Arc<str>>,
}

/// Prefixes every query knows (XQuery 3.1, section C.2), and Urdr's `ft`
/// and `urdr`.
pub(crate) const PREDECLARED: [(&str, &str); 11] = [
    ("xml", "http://www.w3.org/XML/1998/namespace"),
    ("xs", XS),
    ("xsi", "http://www.w3.org/2001/XMLSchema-instance"),
    ("fn", "http://www.w3.org/2005/xpath-functions"),
    ("local", "http://www.w3.org/2005/xquery-local-functions"),
    ("math", "http://www.w3.org/2005/xpath-functions/math"),
    ("map", "http://www.w3.org/2005/xpath-functions/map"),
    ("array", "http://www.w3.org/2005/xpath-functions/array"),
    ("err", ERR),
    ("ft", urdr_xq_functions::FT_NAMESPACE),
    ("urdr", urdr_xq_functions::URDR_NAMESPACE),
];

/// A dynamic call, or a partial application if an argument is `?`.
fn dynamic(function: Op, args: Vec<Option<Op>>) -> OpKind {
    if args.iter().all(Option::is_some) {
        OpKind::DynamicCall {
            function: Box::new(function),
            args: args.into_iter().flatten().collect(),
        }
    } else {
        OpKind::PartialApply {
            function: Box::new(function),
            args,
        }
    }
}

/// Resolves prefixes with the statically known namespaces.
struct StaticPrefixes<'a>(&'a [(Arc<str>, Arc<str>)]);

impl urdr_xsd_types::PrefixResolver for StaticPrefixes<'_> {
    fn resolve(&self, prefix: &str) -> Option<String> {
        match self.0.iter().rev().find(|(p, _)| &**p == prefix) {
            Some((_, u)) => Some(u.to_string()),
            None if prefix.is_empty() => Some(String::new()),
            None => None,
        }
    }
}

impl StaticPrefixes<'_> {
    fn resolve_prefix(&self, prefix: &str) -> Option<String> {
        urdr_xsd_types::PrefixResolver::resolve(self, prefix)
    }
}

/// The resolved name of a constructed node.
fn qname(n: &ast::Name) -> urdr_xdm::QName {
    urdr_xdm::QName::new(
        n.uri.as_deref().filter(|u| !u.is_empty()),
        n.prefix.as_deref(),
        &n.local,
    )
}

fn string_literal(s: &str, span: Span) -> Op {
    Op::new(OpKind::Literal(urdr_xdm::AtomicValue::string(s)), span)
}

fn var_name(n: &ast::Name) -> VarName {
    VarName {
        namespace: Arc::from(n.uri.as_deref().unwrap_or("")),
        local: Arc::from(n.local.as_str()),
    }
}

/// The codepoint collation.
const CODEPOINT: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";

/// The namespace of `err:` variables in `catch` clauses.
const ERR: &str = "http://www.w3.org/2005/xqt-errors";

impl<'m> Lower<'m> {
    /// Whether `uri` names a collation Urdr knows or the host defines.
    fn knows_collation(&self, uri: &str) -> bool {
        self.collations.iter().any(|(u, _)| &**u == uri)
            || urdr_collation::Collation::from_uri(uri).is_ok()
    }

    /// The collation of an `order by` or `group by` spec: the one named,
    /// or the default collation; `None` for the codepoint collation.
    /// `XQST0076` for a URI that names no collation Urdr knows.
    fn collation(&self, uri: Option<&str>, span: Span) -> R<Option<Arc<str>>> {
        match uri {
            None => Ok(self.default_collation.clone()),
            Some(CODEPOINT) => Ok(None),
            Some(other) if self.knows_collation(other) => Ok(Some(Arc::from(other))),
            Some(other) => Err(PlanError::w3c(
                "XQST0076",
                format!("{other} is not a collation Urdr knows"),
                span,
            )),
        }
    }

    fn declaration(&mut self, decl: &'m PrologDecl) -> R<()> {
        match decl {
            // Resolved by the analyzer, or with no effect on what the
            // evaluator supports so far: ordering mode (results are always
            // in order, which `unordered` allows), decimal formats and
            // options (used by functions not implemented yet), the base URI.
            PrologDecl::Namespace { prefix, uri, .. } => {
                self.namespaces
                    .push((Arc::from(prefix.as_str()), Arc::from(uri.as_str())));
                Ok(())
            }
            PrologDecl::DefaultNamespace {
                element: true, uri, ..
            } => {
                self.namespaces
                    .push((Arc::from(""), Arc::from(uri.as_str())));
                Ok(())
            }
            PrologDecl::BoundarySpace { preserve, .. } => {
                self.boundary_preserve = *preserve;
                Ok(())
            }
            PrologDecl::CopyNamespaces {
                preserve, inherit, ..
            } => {
                self.copy = CopyNamespaces {
                    preserve: *preserve,
                    inherit: *inherit,
                };
                Ok(())
            }
            // The evaluator reads the construction mode from the module's
            // static scope.
            PrologDecl::Construction { .. }
            | PrologDecl::DefaultNamespace { .. }
            | PrologDecl::OrderingMode { .. }
            | PrologDecl::DecimalFormat { .. }
            | PrologDecl::Option { .. }
            // The analyzer applied the full-text options to each
            // `contains text` of the module.
            | PrologDecl::FtOption { .. }
            | PrologDecl::BaseUri { .. } => Ok(()),
            // The module's static scope holds the mode.
            PrologDecl::Revalidation { .. } => Ok(()),
            PrologDecl::EmptyOrder { greatest, .. } => {
                self.empty_greatest = *greatest;
                Ok(())
            }
            // The prefix of an import is a namespace binding; the module
            // itself is lowered with the libraries.
            PrologDecl::ModuleImport {
                prefix: Some(prefix),
                uri,
                ..
            } => {
                self.namespaces
                    .push((Arc::from(prefix.as_str()), Arc::from(uri.trim())));
                Ok(())
            }
            // The prefix of a schema import is a namespace binding, and
            // `default element namespace` sets that namespace; the
            // analyzer has found the schema.
            PrologDecl::SchemaImport {
                prefix,
                default_element,
                uri,
                ..
            } => {
                let uri: Arc<str> = Arc::from(uri.trim());
                if let Some(p) = prefix {
                    self.namespaces
                        .push((Arc::from(p.as_str()), Arc::clone(&uri)));
                }
                if *default_element {
                    self.namespaces.push((Arc::from(""), uri));
                }
                Ok(())
            }
            // Lowered after the other declarations, by `context_item_decl`.
            PrologDecl::ContextItem { .. } | PrologDecl::ModuleImport { .. } => Ok(()),
            PrologDecl::DefaultCollation { uri, span } => {
                if !self.knows_collation(uri) {
                    return Err(PlanError::w3c(
                        "XQST0038",
                        format!("the default collation {uri} is not a collation Urdr knows"),
                        *span,
                    ));
                }
                // The codepoint collation too: it replaces a default the
                // host gave.
                self.default_collation = (uri != CODEPOINT).then(|| Arc::from(uri.as_str()));
                Ok(())
            }
            // Lowered after the other declarations, by `function`.
            PrologDecl::Function { .. } => Ok(()),
            PrologDecl::Variable {
                name,
                ty,
                external,
                value,
                span,
                ..
            } => {
                // `%public` and `%private` only matter to the analyzer,
                // and other annotations have no effect.
                let key = var_name(name);
                if self.globals.contains_key(&key) {
                    return Ok(());
                }
                if self.in_progress.contains(&key) {
                    return Err(PlanError::w3c(
                        "XQDY0054",
                        format!("the variable {key} depends on itself"),
                        *span,
                    ));
                }
                self.in_progress.push(key);
                // Initializers see only global names.
                let scope = std::mem::take(&mut self.scope);
                let ty = ty
                    .as_ref()
                    .map(|t| seq_type(&self.schemas, t, *span))
                    .transpose();
                let value = ty.and_then(|ty| {
                    let value = match value {
                        Some(v) => Some(Box::new({
                            let v = self.expr(v)?;
                            self.scoped(v)
                        })),
                        None => None,
                    };
                    Ok((ty, value))
                });
                self.scope = scope;
                self.in_progress.pop();
                let (ty, value) = value?;
                let source = match (external, value) {
                    (true, default) => VarSource::External { ty, default },
                    (false, Some(value)) => VarSource::Declared { ty, value },
                    // The parser requires a value for a non-external declaration.
                    (false, None) => VarSource::External { ty, default: None },
                };
                self.globals.insert(var_name(name), source);
                Ok(())
            }
        }
    }

    fn save(&self) -> Settings {
        Settings {
            namespaces: self.namespaces.clone(),
            base_uri: self.base_uri.clone(),
            boundary_preserve: self.boundary_preserve,
            copy: self.copy,
            empty_greatest: self.empty_greatest,
            default_collation: self.default_collation.clone(),
        }
    }

    fn restore(&mut self, s: Settings) {
        self.namespaces = s.namespaces;
        self.base_uri = s.base_uri;
        self.boundary_preserve = s.boundary_preserve;
        self.copy = s.copy;
        self.empty_greatest = s.empty_greatest;
        self.default_collation = s.default_collation;
    }

    /// Whether the code being lowered is a library module's that the host
    /// gave a place ([`LowerOptions::places`]).
    fn placed(&self) -> bool {
        self.scopes
            .get(self.module)
            .is_some_and(|s| s.module.is_some())
    }

    /// `body` under the default collation of the code being lowered, when
    /// that is not the main module's, which the program has
    /// ([`OpKind::Program`]): the code of a library module with a default
    /// collation of its own, or code inside a `urdr:default-collation`
    /// pragma. A function body, an inline function's body and a variable's
    /// initializer run where they are called or first needed, and keep
    /// the default collation of where they are written.
    fn collated(&self, body: Op) -> Op {
        let main = self.settings.first().map(|s| &s.default_collation);
        if main.is_none_or(|m| *m == self.default_collation) {
            return body;
        }
        let span = body.span;
        Op::new(
            OpKind::Collation {
                uri: self.default_collation.clone(),
                body: Box::new(body),
            },
            span,
        )
    }

    /// `body` in the static context of the module being lowered, when the
    /// query has more than one module, and under its default collation
    /// ([`collated`](Self::collated)).
    fn scoped(&self, body: Op) -> Op {
        let body = self.collated(body);
        if !self.scoped {
            return body;
        }
        let span = body.span;
        Op::new(
            OpKind::Scope {
                scope: Arc::clone(&self.scopes[self.module]),
                body: Box::new(body),
            },
            span,
        )
    }

    /// The static context of the code being lowered: the module's, with
    /// what the enclosing `urdr:static-base-uri`, `urdr:construction`
    /// and `urdr:documents` pragmas set.
    fn scope_here(&self) -> StaticScope {
        let mut scope = StaticScope {
            base_uri: self.base_uri.clone(),
            ..self
                .scopes
                .get(self.module)
                .map_or_else(StaticScope::predeclared, |s| (**s).clone())
        };
        if let Some(strip) = self.construction {
            scope.construction_strip = strip;
        }
        if let Some(set) = self.documents {
            scope.documents = set;
        }
        scope
    }

    /// Runs `f` with the prolog settings of module `m`.
    fn in_module<T>(&mut self, m: usize, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if m == self.module {
            return f(self);
        }
        let saved = self.save();
        let outer = std::mem::replace(&mut self.module, m);
        self.restore(self.settings[m].clone());
        let result = f(self);
        self.module = outer;
        self.restore(saved);
        result
    }

    /// The context item declarations: the main module's value, and the
    /// types every module requires of the initial context item.
    fn context_item_decl(&mut self, modules: &[&'m Module]) -> R<Option<ContextItemDecl>> {
        let mut decl: Option<ContextItemDecl> = None;
        for (m, module) in modules.iter().enumerate() {
            for d in &module.prolog {
                let PrologDecl::ContextItem {
                    ty,
                    external,
                    value,
                    span,
                } = d
                else {
                    continue;
                };
                let decl = decl.get_or_insert_with(|| ContextItemDecl {
                    types: Vec::new(),
                    external: true,
                    value: None,
                });
                if let Some(ty) = ty {
                    decl.types.push(item_test(&self.schemas, ty, *span)?);
                }
                // Only the main module may give a value (the analyzer
                // checks it).
                if m == 0 {
                    decl.external = *external;
                    let scope = std::mem::take(&mut self.scope);
                    let v = value.as_ref().map(|v| self.boxed(v)).transpose();
                    self.scope = scope;
                    decl.value = v?;
                }
            }
        }
        Ok(decl)
    }

    /// Brings a new local variable into scope.
    fn bind(&mut self, name: &ast::Name) -> LocalVar {
        self.bind_name(var_name(name))
    }

    fn bind_name(&mut self, name: VarName) -> LocalVar {
        let v = LocalVar {
            id: self.next_local,
            name,
        };
        self.next_local += 1;
        self.scope.push(v.clone());
        v
    }

    fn boxed(&mut self, e: &Expr) -> R<Box<Op>> {
        self.expr(e).map(Box::new)
    }

    fn exprs(&mut self, es: &[Expr]) -> R<Vec<Op>> {
        es.iter().map(|e| self.expr(e)).collect()
    }

    fn optional(&mut self, e: Option<&Expr>, span: Span) -> R {
        match e {
            Some(e) => self.expr(e),
            None => Ok(Op::new(OpKind::Empty, span)),
        }
    }

    /// Lowers a function declaration. The body sees its parameters and
    /// the global names only.
    fn function(&mut self, decl: &PrologDecl) -> R<UserFunction> {
        let PrologDecl::Function {
            annotations,
            name,
            params,
            ret,
            body,
            span,
            ..
        } = decl
        else {
            return Err(PlanError::not_implemented(
                "this declaration",
                prolog_span(decl),
            ));
        };
        let updating = is_updating(annotations);
        let annotated = |n: (&str, &str)| {
            annotations
                .iter()
                .any(|a| a.name.local == n.1 && a.name.uri.as_deref() == Some(n.0))
        };
        let memo = if annotated(crate::MEMO_ANNOTATION) {
            crate::Memo::Always
        } else if annotated(crate::MEMO_UNOBSERVED_ANNOTATION) {
            crate::Memo::Unobserved
        } else {
            crate::Memo::Never
        };
        let scope = std::mem::take(&mut self.scope);
        let result = self.params(params, *span).and_then(|params| {
            let ret = ret
                .as_ref()
                .map(|t| seq_type(&self.schemas, t, *span))
                .transpose()?;
            let body = match body {
                Some(b) => Some(Arc::new({
                    let body = self.expr(b)?;
                    self.scoped(body)
                })),
                // `{}` is the empty sequence; `external` has no body.
                None if matches!(
                    decl,
                    PrologDecl::Function {
                        external: false,
                        ..
                    }
                ) =>
                {
                    Some(Arc::new(Op::new(OpKind::Empty, *span)))
                }
                None => None,
            };
            Ok(UserFunction {
                name: var_name(name),
                params,
                ret,
                body,
                updating,
                memo,
                kept: crate::Kept::default(),
            })
        });
        self.scope = scope;
        result
    }

    /// Brings function parameters into scope.
    fn params(&mut self, params: &[ast::Param], span: Span) -> R<Vec<Param>> {
        params
            .iter()
            .map(|p| {
                let ty =
                    p.ty.as_ref()
                        .map(|t| seq_type(&self.schemas, t, span))
                        .transpose()?;
                Ok(Param {
                    var: self.bind(&p.name),
                    ty,
                })
            })
            .collect()
    }

    #[inline(never)]
    fn inline_function(
        &mut self,
        updating: bool,
        params: &[ast::Param],
        ret: Option<&ast::SequenceType>,
        body: Option<&Expr>,
        span: Span,
    ) -> R<OpKind> {
        let depth = self.scope.len();
        let result = self.params(params, span).and_then(|params| {
            let ret = ret.map(|t| seq_type(&self.schemas, t, span)).transpose()?;
            let body = match body {
                Some(b) => self.expr(b)?,
                None => Op::new(OpKind::Empty, span),
            };
            // Inside `urdr:documents`, the function reads the documents
            // of the code it is written in, wherever it is called.
            let body = if self.documents.is_some() {
                let body = self.collated(body);
                let span = body.span;
                Op::new(
                    OpKind::Scope {
                        scope: Arc::new(self.scope_here()),
                        body: Box::new(body),
                    },
                    span,
                )
            } else {
                self.scoped(body)
            };
            Ok(OpKind::InlineFunction(Arc::new(InlineFunction {
                params,
                ret,
                body: Arc::new(body),
                updating,
            })))
        });
        self.scope.truncate(depth);
        result
    }

    /// The function item `name#arity`, for a partial application.
    fn named_function(&mut self, name: &ast::Name, arity: usize, span: Span) -> R<Op> {
        Ok(Op::new(
            self.function_ref(name, &arity.to_string(), span)?,
            span,
        ))
    }

    /// `name#arity`.
    #[inline(never)]
    fn function_ref(&mut self, name: &ast::Name, arity: &str, span: Span) -> R<OpKind> {
        // The grammar allows only digits, so a failed parse is an arity too
        // large to represent: a numeric overflow.
        let arity: usize = arity.parse().map_err(|_| {
            PlanError::w3c("FOAR0002", format!("the arity {arity} is too large"), span)
        })?;
        if let Some(&i) = self.functions.get(&(var_name(name), arity)) {
            return Ok(OpKind::FunctionRef(FunctionRef::User(i)));
        }
        let uri = name.uri.as_deref().unwrap_or_default();
        if uri == XS && name.local == "error" && arity == 1 {
            return Ok(OpKind::FunctionRef(FunctionRef::ErrorConstructor));
        }
        if uri == XS {
            return match AtomicType::from_local_name(&name.local) {
                Some(t)
                    if arity == 1
                        && !matches!(t, AtomicType::AnyAtomicType | AtomicType::Notation) =>
                {
                    Ok(OpKind::FunctionRef(FunctionRef::Constructor(t)))
                }
                None if arity == 1
                    && let Some(t) = crate::list_item_type(&name.local) =>
                {
                    Ok(OpKind::FunctionRef(FunctionRef::ListConstructor(t)))
                }
                _ => Err(PlanError::w3c(
                    "XPST0017",
                    format!("there is no function xs:{}#{arity}", name.local),
                    span,
                )),
            };
        }
        // The constructor function of a schema-defined simple type.
        if arity == 1
            && uri != FN
            && let Some(t) = crate::type_named(&self.schemas, uri, &name.local)
        {
            return Ok(OpKind::FunctionRef(FunctionRef::SchemaConstructor(
                t,
                urdr_xdm::QName::new((!uri.is_empty()).then_some(uri), None, &name.local),
            )));
        }
        match urdr_xq_functions::lookup(uri, &name.local, Version::V4_0)
            .filter(|f| f.accepts(arity))
        {
            Some(f) if urdr_xq_functions::builtins::keeps_context(f, arity) => {
                Ok(OpKind::FunctionRef(FunctionRef::Focused(f, arity)))
            }
            Some(f) => Ok(OpKind::FunctionRef(FunctionRef::Builtin(f, arity))),
            None => Err(PlanError::not_implemented(
                format!("a reference to the function {}#{arity}", name.local),
                span,
            )),
        }
    }

    fn lookup_key(&mut self, key: &ast::KeySpecifier, span: Span) -> R<LookupKey> {
        Ok(match key {
            ast::KeySpecifier::Wildcard => LookupKey::Wildcard,
            ast::KeySpecifier::Name(n) => LookupKey::Name(Arc::from(n.as_str())),
            ast::KeySpecifier::Integer(i) => LookupKey::Integer(i.parse().map_err(|_| {
                PlanError::w3c(
                    "FOAY0001",
                    format!("the array position {i} is too large"),
                    span,
                )
            })?),
            ast::KeySpecifier::Expr(e) => LookupKey::Expr(self.boxed(e)?),
        })
    }

    /// Lowers call arguments; a placeholder `?` gives `None`.
    fn arguments(&mut self, args: &[ast::Argument]) -> R<Vec<Option<Op>>> {
        args.iter()
            .map(|a| match a {
                ast::Argument::Expr(e) => self.expr(e).map(Some),
                ast::Argument::Placeholder(_) => Ok(None),
            })
            .collect()
    }

    /// A call: a partial application if any argument is a placeholder,
    /// otherwise what `call` makes of the arguments.
    fn call_or_partial(
        &mut self,
        function: impl FnOnce(&mut Self, usize) -> R<Op>,
        call: impl FnOnce(&mut Self, Vec<Op>) -> R<OpKind>,
        args: Vec<Option<Op>>,
    ) -> R<OpKind> {
        if args.iter().all(Option::is_some) {
            return call(self, args.into_iter().flatten().collect());
        }
        Ok(OpKind::PartialApply {
            function: Box::new(function(self, args.len())?),
            args,
        })
    }

    /// A static call of the function `name`: a constructor function, a
    /// focus function or another built-in function.
    fn call(&mut self, name: &ast::Name, mut args: Vec<Op>, span: Span) -> R<OpKind> {
        if let Some(&function) = self.functions.get(&(var_name(name), args.len())) {
            return Ok(OpKind::UserCall { function, args });
        }
        let uri = name.uri.as_deref().unwrap_or_default();
        if uri == XS && args.len() == 1 && name.local == "error" {
            return Ok(OpKind::CastError {
                input: Box::new(args.remove(0)),
                optional: true,
                castable: false,
            });
        }
        if uri == XS && args.len() == 1 && name.local == "numeric" {
            return Ok(OpKind::CastNumeric {
                input: Box::new(args.remove(0)),
                optional: true,
                castable: false,
            });
        }
        if uri == XS && args.len() == 1 {
            // xs:T($v) is $v cast as T? (XPath 3.1, section 3.1.5.2).
            let (target, list) = cast_target(name, span)?;
            return Ok(self.qname_cast(OpKind::Cast {
                input: Box::new(args.remove(0)),
                target,
                optional: true,
                castable: false,
                list,
                namespaces: None,
            }));
        }
        // A constructor function of a schema-defined simple type.
        if uri != XS
            && uri != FN
            && args.len() == 1
            && crate::type_named(&self.schemas, uri, &name.local).is_some()
        {
            return self.cast_schema(Box::new(args.remove(0)), name, true, false, span);
        }
        // `fn:put` exists only with the Update feature, which the analyzer
        // checked.
        if uri == FN && name.local == "put" && matches!(args.len(), 2 | 3) {
            args.truncate(2);
            let uri = Box::new(args.remove(1));
            return Ok(OpKind::Put {
                node: Box::new(args.remove(0)),
                uri,
            });
        }
        // So do Urdr's document functions (decision U-D4).
        if uri == urdr_xq_functions::URDR_NAMESPACE {
            match (name.local.as_str(), args.len()) {
                ("delete-document", 1) => {
                    return Ok(OpKind::DeleteDocument {
                        uri: Box::new(args.remove(0)),
                    });
                }
                ("rename-document", 2) => {
                    let to = Box::new(args.remove(1));
                    return Ok(OpKind::RenameDocument {
                        uri: Box::new(args.remove(0)),
                        to,
                    });
                }
                _ => {}
            }
        }
        let Some(function) = urdr_xq_functions::lookup(uri, &name.local, Version::V4_0)
            .filter(|f| f.accepts(args.len()))
        else {
            return Err(PlanError::not_implemented(
                format!("calling the function {}", name.local),
                span,
            ));
        };
        if function.namespace == urdr_xq_functions::Namespace::Fn && args.is_empty() {
            match function.local {
                "position" => return Ok(OpKind::Position),
                "last" => return Ok(OpKind::Last),
                _ => {}
            }
        }
        if function.namespace == urdr_xq_functions::Namespace::Fn {
            match (function.local, args.len()) {
                ("static-base-uri", 0) => {
                    return Ok(match &self.base_uri {
                        Some(b) => OpKind::Literal(urdr_xdm::AtomicValue::any_uri(Arc::clone(b))),
                        None => OpKind::Empty,
                    });
                }
                (
                    "doc"
                    | "doc-available"
                    | "collection"
                    | "uri-collection"
                    | "unparsed-text"
                    | "unparsed-text-lines"
                    | "unparsed-text-available"
                    | "json-doc",
                    1..,
                ) if self.placed() => {
                    // In a library with a place, a relative literal URI is
                    // resolved now, against the library's base URI, so a
                    // host that reads documents before the query runs
                    // finds them where the call will look.
                    if let Some(base) = &self.base_uri
                        && let Some(Op {
                            kind: OpKind::Literal(v),
                            ..
                        }) = args.first_mut()
                        && let Some(text) = v.as_str()
                        && let Ok(resolved) = urdr_xq_functions::builtins::resolve_uri(text, base)
                    {
                        *v = urdr_xdm::AtomicValue::string(resolved);
                    }
                }
                ("resolve-uri", 1) => {
                    // The second argument is the static base URI, or the
                    // empty sequence when there is none.
                    args.push(Op::new(
                        match &self.base_uri {
                            Some(b) => {
                                OpKind::Literal(urdr_xdm::AtomicValue::any_uri(Arc::clone(b)))
                            }
                            None => OpKind::Empty,
                        },
                        span,
                    ));
                    let Some(function) =
                        urdr_xq_functions::lookup(uri, "resolve-uri", Version::V4_0)
                    else {
                        return Err(PlanError::not_implemented("resolve-uri", span));
                    };
                    return Ok(OpKind::Call { function, args });
                }
                _ => {}
            }
        }
        if urdr_xq_functions::builtins::takes_context_item(function, args.len()) {
            let dot = Op::new(OpKind::ContextItem, span);
            // `string-length()` and `normalize-space()` take the string value
            // of the context item, `fn:string(.)`, so a number is no type
            // error; the other functions take the item itself.
            let implicit = match function.local {
                "string-length" | "normalize-space" => {
                    let string = urdr_xq_functions::lookup(FN, "string", Version::V4_0)
                        .ok_or_else(|| PlanError::not_implemented("fn:string", span))?;
                    Op::new(
                        OpKind::Call {
                            function: string,
                            args: vec![dot],
                        },
                        span,
                    )
                }
                _ => dot,
            };
            args.push(implicit);
        }
        if function.local == "format-number"
            && let Some(name) = args.get_mut(2)
        {
            self.decimal_format_name(name);
        }
        Ok(OpKind::Call { function, args })
    }

    /// A string constructor (XQuery 3.1, section 3.10.2) is
    /// `string-join((text, string-join(e1, " "), text, ...), "")`: each
    /// interpolation is atomized and its values joined by a space.
    #[inline(never)]
    fn string_constructor(&mut self, parts: &[ast::StringPart], span: Span) -> R<OpKind> {
        let join = urdr_xq_functions::lookup(FN, "string-join", Version::V4_0)
            .ok_or_else(|| PlanError::not_implemented("fn:string-join", span))?;
        let mut ops = Vec::with_capacity(parts.len());
        for part in parts {
            match part {
                ast::StringPart::Text(t) => ops.push(string_literal(t, span)),
                ast::StringPart::Interpolation(None) => {}
                ast::StringPart::Interpolation(Some(e)) => {
                    let value = self.expr(e)?;
                    ops.push(Op::new(
                        OpKind::Call {
                            function: join,
                            args: vec![value, string_literal(" ", e.span)],
                        },
                        e.span,
                    ));
                }
            }
        }
        Ok(OpKind::Call {
            function: join,
            args: vec![
                Op::new(OpKind::Sequence(ops), span),
                string_literal("", span),
            ],
        })
    }

    /// Resolves the URIs of the thesauri and stop-word lists in a
    /// full-text selection against the static base URI.
    fn resolve_ft_uris(&self, selection: &mut ast::FtSelection<Op>) {
        let Some(base) = self.base_uri.as_deref() else {
            return;
        };
        let resolve = |uri: &mut String| {
            if let Ok(r) = urdr_xq_functions::builtins::resolve_uri(uri, base) {
                *uri = r;
            }
        };
        selection.for_each_option_mut(&mut |o| match o {
            ast::FtMatchOption::Thesaurus(ast::FtThesaurusOption::Thesauri { ids, .. }) => {
                for id in ids {
                    resolve(&mut id.uri);
                }
            }
            ast::FtMatchOption::StopWords(ast::FtStopWordOption::StopWords {
                base: b,
                changes,
            }) => {
                for sw in b.iter_mut().chain(changes.iter_mut().map(|(_, sw)| sw)) {
                    if let ast::FtStopWords::At(uri, _) = sw {
                        resolve(uri);
                    }
                }
            }
            _ => {}
        });
    }

    /// Lowers one expression.
    ///
    /// Lowering recurses once per nesting level of the query, so this
    /// function only chooses: each group of expressions is lowered by its
    /// own function, which is never inlined here. The stack then holds, for
    /// each level, the few values that level needs and not room for every
    /// kind of expression (see `tests/nesting_stack.rs`).
    ///
    /// A function for a group answers "not implemented" for a kind outside
    /// its group, which this function never sends it.
    fn expr(&mut self, e: &Expr) -> R {
        let kind = match &e.kind {
            ExprKind::Path { root, steps } => return self.path(*root, steps, e),
            ExprKind::Ordered(body) | ExprKind::Unordered(body) => {
                return self.optional(body.as_deref(), e.span);
            }
            ExprKind::Extension { pragmas, body } => {
                return self.extension(pragmas, body.as_deref(), e);
            }
            ExprKind::Literal(l) => literal(l, e).map(OpKind::Literal),
            ExprKind::ContextItem => Ok(OpKind::ContextItem),
            ExprKind::VarRef(n) => self.var_ref(n),
            ExprKind::StringConstructor(parts) => self.string_constructor(parts, e.span),
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs, e),
            ExprKind::Flwor { clauses, ret } => self.flwor(clauses, ret, e.span),
            ExprKind::Sequence(_)
            | ExprKind::Filter { .. }
            | ExprKind::Unary { .. }
            | ExprKind::If { .. } => self.expr_plain(e),
            ExprKind::FunctionCall { name, args } => self.function_call(name, None, args, e.span),
            ExprKind::Arrow {
                base,
                target: ast::ArrowTarget::Name(name),
                args,
            } => self.function_call(name, Some(base), args, e.span),
            ExprKind::DynamicCall { base, args } => self.dynamic_call(base, None, args),
            ExprKind::Arrow {
                base,
                target: ast::ArrowTarget::Expr(target),
                args,
            } => self.dynamic_call(target, Some(base), args),
            ExprKind::NamedFunctionRef { name, arity } => self.function_ref(name, arity, e.span),
            ExprKind::InlineFunction {
                annotations,
                params,
                ret,
                body,
            } => self.inline_function(
                is_updating(annotations),
                params,
                ret.as_deref(),
                body.as_deref(),
                e.span,
            ),
            ExprKind::FtContains { .. }
            | ExprKind::Map(_)
            | ExprKind::SquareArray(_)
            | ExprKind::CurlyArray(_)
            | ExprKind::UnaryLookup(_)
            | ExprKind::Lookup { .. } => self.expr_lookup(e),
            ExprKind::Quantified {
                every,
                bindings,
                satisfies,
            } => self.quantified(*every, bindings, satisfies, e.span),
            ExprKind::Switch {
                operand,
                cases,
                default,
            } => self.switch(operand, cases, default),
            ExprKind::Typeswitch {
                operand,
                cases,
                default_var,
                default,
            } => self.typeswitch(operand, cases, default_var.as_ref(), default, e.span),
            ExprKind::TryCatch { body, catches } => {
                self.try_catch(body.as_deref(), catches, e.span)
            }
            ExprKind::InstanceOf(..)
            | ExprKind::TreatAs(..)
            | ExprKind::CastAs(..)
            | ExprKind::CastableAs(..) => self.expr_type(e),
            ExprKind::DirElement {
                name,
                attributes,
                content,
            } => self.dir_element(name, attributes, content),
            ExprKind::CompElement(name, body) => self.comp_element(name, body.as_deref()),
            ExprKind::DirComment(_)
            | ExprKind::DirPi { .. }
            | ExprKind::CompDocument(_)
            | ExprKind::CompAttribute(..)
            | ExprKind::CompNamespace(..)
            | ExprKind::CompText(_)
            | ExprKind::CompComment(_)
            | ExprKind::CompPi(..) => self.expr_constructor(e),
            ExprKind::Validate { .. }
            | ExprKind::Insert { .. }
            | ExprKind::Delete { .. }
            | ExprKind::Replace { .. }
            | ExprKind::Rename { .. }
            | ExprKind::CopyModify { .. }
            | ExprKind::TransformWith { .. }
            | ExprKind::InvokeUpdating { .. } => self.expr_update(e),
        }?;
        Ok(Op::new(kind, e.span))
    }

    /// Sequences, filters, unary operators and conditionals.
    #[inline(never)]
    fn expr_plain(&mut self, e: &Expr) -> R<OpKind> {
        Ok(match &e.kind {
            ExprKind::Sequence(items) if items.is_empty() => OpKind::Empty,
            ExprKind::Sequence(items) => OpKind::Sequence(self.exprs(items)?),
            ExprKind::Filter { base, predicate } => OpKind::Filter {
                input: self.boxed(base)?,
                predicate: self.boxed(predicate)?,
            },
            ExprKind::Unary { negate, expr } => OpKind::Unary {
                negate: *negate,
                operand: self.boxed(expr)?,
            },
            ExprKind::If {
                cond,
                then,
                otherwise,
            } => OpKind::If {
                cond: self.boxed(cond)?,
                then: self.boxed(then)?,
                otherwise: self.boxed(otherwise)?,
            },
            _ => return Err(PlanError::not_implemented("this expression", e.span)),
        })
    }

    /// A call of a named function, `name(args)` or `first => name(args)`,
    /// or a partial application of it.
    #[inline(never)]
    fn function_call(
        &mut self,
        name: &ast::Name,
        first: Option<&Expr>,
        args: &[ast::Argument],
        span: Span,
    ) -> R<OpKind> {
        let args = self.all_arguments(first, args)?;
        self.call_or_partial(
            |l, arity| l.named_function(name, arity, span),
            |l, args| l.call(name, args, span),
            args,
        )
    }

    /// A call of a function item, `function(args)` or
    /// `first => function(args)`.
    #[inline(never)]
    fn dynamic_call(
        &mut self,
        function: &Expr,
        first: Option<&Expr>,
        args: &[ast::Argument],
    ) -> R<OpKind> {
        // The order shows in the plan, where variables and functions are
        // numbered as they are met: an arrow lowers its operand and
        // arguments before its function, a plain call its function first.
        if first.is_some() {
            let args = self.all_arguments(first, args)?;
            let function = self.expr(function)?;
            Ok(dynamic(function, args))
        } else {
            let function = self.expr(function)?;
            let args = self.arguments(args)?;
            Ok(dynamic(function, args))
        }
    }

    /// The arguments of a call, after the operand of an arrow expression
    /// where there is one.
    fn all_arguments(
        &mut self,
        first: Option<&Expr>,
        args: &[ast::Argument],
    ) -> R<Vec<Option<Op>>> {
        let Some(first) = first else {
            return self.arguments(args);
        };
        let mut all = vec![Some(self.expr(first)?)];
        all.extend(self.arguments(args)?);
        Ok(all)
    }

    /// Full-text `contains text`, maps, arrays and lookups.
    #[inline(never)]
    fn expr_lookup(&mut self, e: &Expr) -> R<OpKind> {
        Ok(match &e.kind {
            ExprKind::FtContains {
                expr,
                selection,
                ignore,
            } => {
                let expr = Box::new(self.expr(expr)?);
                let mut selection = selection.try_map_ref(&mut |x| self.expr(x))?;
                self.resolve_ft_uris(&mut selection);
                check_ft_languages(&mut selection, e.span)?;
                let ignore = ignore
                    .as_ref()
                    .map(|i| self.expr(i).map(Box::new))
                    .transpose()?;
                OpKind::FtContains {
                    expr,
                    selection: Box::new(selection),
                    ignore,
                }
            }
            ExprKind::Map(entries) => OpKind::MapConstructor(
                entries
                    .iter()
                    .map(|(k, v)| Ok((self.expr(k)?, self.expr(v)?)))
                    .collect::<R<Vec<_>>>()?,
            ),
            ExprKind::SquareArray(members) => OpKind::ArrayConstructor {
                members: self.exprs(members)?,
                curly: false,
            },
            ExprKind::CurlyArray(body) => OpKind::ArrayConstructor {
                members: body.iter().map(|b| self.expr(b)).collect::<R<Vec<_>>>()?,
                curly: true,
            },
            ExprKind::UnaryLookup(key) => OpKind::Lookup {
                base: None,
                key: self.lookup_key(key, e.span)?,
            },
            ExprKind::Lookup { base, key } => OpKind::Lookup {
                base: Some(self.boxed(base)?),
                key: self.lookup_key(key, e.span)?,
            },
            _ => return Err(PlanError::not_implemented("this expression", e.span)),
        })
    }

    /// `some` and `every`.
    #[inline(never)]
    fn quantified(
        &mut self,
        every: bool,
        bindings: &[(ast::Name, Option<ast::SequenceType>, Expr)],
        satisfies: &Expr,
        span: Span,
    ) -> R<OpKind> {
        let mark = self.scope.len();
        let mut out = Vec::new();
        for (name, ty, input) in bindings {
            let input = self.expr(input)?;
            let ty = ty
                .as_ref()
                .map(|t| seq_type(&self.schemas, t, span))
                .transpose()?;
            out.push((self.bind(name), ty, input));
        }
        let satisfies = self.boxed(satisfies)?;
        self.scope.truncate(mark);
        Ok(OpKind::Quantified {
            every,
            bindings: out,
            satisfies,
        })
    }

    /// `switch`.
    #[inline(never)]
    fn switch(&mut self, operand: &Expr, cases: &[ast::SwitchCase], default: &Expr) -> R<OpKind> {
        Ok(OpKind::Switch {
            operand: self.boxed(operand)?,
            cases: cases
                .iter()
                .map(|c| Ok((self.exprs(&c.operands)?, self.expr(&c.ret)?)))
                .collect::<R<Vec<_>>>()?,
            default: self.boxed(default)?,
        })
    }

    /// `typeswitch`.
    #[inline(never)]
    fn typeswitch(
        &mut self,
        operand: &Expr,
        cases: &[ast::TypeswitchCase],
        default_var: Option<&ast::Name>,
        default: &Expr,
        span: Span,
    ) -> R<OpKind> {
        let operand = self.boxed(operand)?;
        let mut out = Vec::new();
        for c in cases {
            let types = c
                .types
                .iter()
                .map(|t| seq_type(&self.schemas, t, span))
                .collect::<R<Vec<_>>>()?;
            let mark = self.scope.len();
            let var = c.var.as_ref().map(|v| self.bind(v));
            let ret = self.expr(&c.ret)?;
            self.scope.truncate(mark);
            out.push(TypeCase { var, types, ret });
        }
        let mark = self.scope.len();
        let default_var = default_var.map(|v| self.bind(v));
        let default = self.boxed(default)?;
        self.scope.truncate(mark);
        Ok(OpKind::Typeswitch {
            operand,
            named: crate::NamedCases::of(&out),
            cases: out,
            default_var,
            default,
        })
    }

    /// `try`/`catch`.
    #[inline(never)]
    fn try_catch(
        &mut self,
        body: Option<&Expr>,
        catches: &[ast::CatchClause],
        span: Span,
    ) -> R<OpKind> {
        let body = Box::new(self.optional(body, span)?);
        let mut out = Vec::new();
        for c in catches {
            let tests = c
                .tests
                .iter()
                .map(|t| catch_test(t, span))
                .collect::<R<Vec<_>>>()?;
            let mark = self.scope.len();
            let vars = CATCH_VARIABLES
                .iter()
                .map(|local| {
                    self.bind_name(VarName {
                        namespace: Arc::from(ERR),
                        local: Arc::from(*local),
                    })
                })
                .collect();
            let body = self.expr(&c.body)?;
            self.scope.truncate(mark);
            out.push(Catch { tests, vars, body });
        }
        Ok(OpKind::TryCatch { body, catches: out })
    }

    /// `instance of`, `treat as`, `cast as` and `castable as`.
    #[inline(never)]
    fn expr_type(&mut self, e: &Expr) -> R<OpKind> {
        Ok(match &e.kind {
            ExprKind::InstanceOf(input, ty) => OpKind::InstanceOf {
                input: self.boxed(input)?,
                ty: seq_type(&self.schemas, ty, e.span)?,
            },
            ExprKind::TreatAs(input, ty) => OpKind::TreatAs {
                input: self.boxed(input)?,
                ty: seq_type(&self.schemas, ty, e.span)?,
            },
            ExprKind::CastAs(input, ty) | ExprKind::CastableAs(input, ty)
                if ty.name.uri.as_deref() == Some(XS) && ty.name.local == "error" =>
            {
                OpKind::CastError {
                    input: self.boxed(input)?,
                    optional: ty.optional,
                    castable: matches!(e.kind, ExprKind::CastableAs(..)),
                }
            }
            ExprKind::CastAs(input, ty) | ExprKind::CastableAs(input, ty)
                if ty.name.uri.as_deref() == Some(XS) && ty.name.local == "numeric" =>
            {
                OpKind::CastNumeric {
                    input: self.boxed(input)?,
                    optional: ty.optional,
                    castable: matches!(e.kind, ExprKind::CastableAs(..)),
                }
            }
            ExprKind::CastAs(input, ty) | ExprKind::CastableAs(input, ty)
                if ty.name.uri.as_deref() != Some(XS) =>
            {
                let input = self.boxed(input)?;
                self.cast_schema(
                    input,
                    &ty.name,
                    ty.optional,
                    matches!(e.kind, ExprKind::CastableAs(..)),
                    e.span,
                )?
            }
            ExprKind::CastAs(input, ty) | ExprKind::CastableAs(input, ty) => {
                let input = self.boxed(input)?;
                let (target, list) = cast_target(&ty.name, e.span)?;
                self.qname_cast(OpKind::Cast {
                    input,
                    target,
                    optional: ty.optional,
                    castable: matches!(e.kind, ExprKind::CastableAs(..)),
                    list,
                    namespaces: None,
                })
            }
            _ => return Err(PlanError::not_implemented("this expression", e.span)),
        })
    }

    /// A computed element constructor.
    #[inline(never)]
    fn comp_element(&mut self, name: &ast::CompName, body: Option<&Expr>) -> R<OpKind> {
        let copy_base = self.copy_base.take();
        Ok(OpKind::ElementConstructor {
            name: self.node_name(name, true)?,
            namespaces: Vec::new(),
            inherited: self.direct_namespaces.clone().into(),
            content: body.into_iter().map(|b| self.expr(b)).collect::<R<_>>()?,
            copy: self.copy,
            copy_base,
        })
    }

    /// The node constructors other than those of elements.
    #[inline(never)]
    fn expr_constructor(&mut self, e: &Expr) -> R<OpKind> {
        Ok(match &e.kind {
            ExprKind::DirComment(text) => {
                OpKind::CommentConstructor(Box::new(string_literal(text, e.span)))
            }
            ExprKind::DirPi { target, content } => OpKind::PiConstructor {
                target: NodeName::Static(urdr_xdm::QName::local(target)),
                value: Box::new(string_literal(content, e.span)),
            },
            ExprKind::CompDocument(body) => {
                let copy_base = self.copy_base.take();
                OpKind::DocumentConstructor {
                    content: Box::new(self.optional(body.as_deref(), e.span)?),
                    copy: self.copy,
                    copy_base,
                }
            }
            ExprKind::CompAttribute(name, body) => OpKind::AttributeConstructor {
                name: self.node_name(name, false)?,
                value: body.iter().map(|b| self.expr(b)).collect::<R<_>>()?,
            },
            ExprKind::CompNamespace(name, body) => OpKind::NamespaceConstructor {
                prefix: self.node_name(name, false)?,
                uri: Box::new(self.optional(body.as_deref(), e.span)?),
            },
            ExprKind::CompText(body) => {
                OpKind::TextConstructor(Box::new(self.optional(body.as_deref(), e.span)?))
            }
            ExprKind::CompComment(body) => {
                OpKind::CommentConstructor(Box::new(self.optional(body.as_deref(), e.span)?))
            }
            ExprKind::CompPi(name, body) => OpKind::PiConstructor {
                target: self.node_name(name, false)?,
                value: Box::new(self.optional(body.as_deref(), e.span)?),
            },
            _ => return Err(PlanError::not_implemented("this expression", e.span)),
        })
    }

    /// `validate` and the updating expressions.
    #[inline(never)]
    fn expr_update(&mut self, e: &Expr) -> R<OpKind> {
        Ok(match &e.kind {
            ExprKind::Validate { mode, body } => OpKind::Validate {
                input: self.boxed(body)?,
                mode: match mode {
                    ast::ValidationMode::Default | ast::ValidationMode::Strict => {
                        crate::ValidateMode::Strict
                    }
                    ast::ValidationMode::Lax => crate::ValidateMode::Lax,
                    ast::ValidationMode::Type(n) => crate::ValidateMode::Type(
                        crate::type_named(&self.schemas, n.uri.as_deref().unwrap_or(""), &n.local)
                            .ok_or_else(|| {
                                PlanError::w3c(
                                    "XQST0104",
                                    format!("{} is not an in-scope type", n.local),
                                    e.span,
                                )
                            })?,
                    ),
                },
                schemas: crate::Schemas(Arc::clone(&self.schemas)),
            },
            ExprKind::Insert {
                source,
                position,
                target,
                ..
            } => OpKind::Insert {
                source: self.boxed(source)?,
                position: match position {
                    ast::InsertPosition::Into => InsertPosition::Into,
                    ast::InsertPosition::AsFirstInto => InsertPosition::AsFirstInto,
                    ast::InsertPosition::AsLastInto => InsertPosition::AsLastInto,
                    ast::InsertPosition::After => InsertPosition::After,
                    ast::InsertPosition::Before => InsertPosition::Before,
                },
                target: self.boxed(target)?,
                copy: self.copy,
            },
            ExprKind::Delete { target, .. } => OpKind::Delete(self.boxed(target)?),
            ExprKind::Replace {
                value_of: false,
                target,
                replacement,
            } => OpKind::ReplaceNode {
                target: self.boxed(target)?,
                replacement: self.boxed(replacement)?,
                copy: self.copy,
            },
            ExprKind::Replace {
                value_of: true,
                target,
                replacement,
            } => OpKind::ReplaceValue {
                target: self.boxed(target)?,
                value: self.boxed(replacement)?,
            },
            ExprKind::Rename { target, name } => {
                let NodeName::Computed { expr, namespaces } =
                    self.node_name(&ast::CompName::Expr(name.clone()), true)?
                else {
                    return Err(PlanError::not_implemented("this new name", e.span));
                };
                OpKind::Rename {
                    target: self.boxed(target)?,
                    name: expr,
                    namespaces,
                    copy: self.copy,
                }
            }
            ExprKind::CopyModify {
                bindings,
                modify,
                ret,
            } => {
                let mark = self.scope.len();
                let mut copies = Vec::new();
                for (name, input) in bindings {
                    let input = self.expr(input)?;
                    copies.push((self.bind(name), input));
                }
                let modify = self.boxed(modify);
                let ret = modify.and_then(|m| Ok((m, self.boxed(ret)?)));
                self.scope.truncate(mark);
                let (modify, ret) = ret?;
                OpKind::CopyModify {
                    copies,
                    modify,
                    ret,
                    copy: self.copy,
                }
            }
            ExprKind::TransformWith { base, modify } => OpKind::TransformWith {
                base: self.boxed(base)?,
                modify: Box::new(self.optional(modify.as_deref(), e.span)?),
                copy: self.copy,
            },
            ExprKind::InvokeUpdating { function, args } => OpKind::InvokeUpdating {
                function: self.boxed(function)?,
                args: self.exprs(args)?,
            },
            _ => return Err(PlanError::not_implemented("this expression", e.span)),
        })
    }

    /// A reference to a variable: a local one, or a global one, whose
    /// declaration is lowered on first use.
    #[inline(never)]
    fn var_ref(&mut self, n: &ast::Name) -> R<OpKind> {
        let name = var_name(n);
        if let Some(local) = self.scope.iter().rev().find(|v| v.name == name) {
            return Ok(OpKind::LocalVariable(local.clone()));
        }
        if !self.globals.contains_key(&name)
            && let Some((decl, m)) = self.declared.get(&name).copied()
        {
            self.in_module(m, |l| l.declaration(decl))?;
        }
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
        Ok(OpKind::Variable { name, source })
    }

    /// An extension expression `(# pragma #) { body }`: Urdr's own pragmas
    /// change how the body is lowered, others leave it as written.
    ///
    /// One pragma is applied at a time: its function lowers `inner`, the
    /// same expression without that pragma, which comes back here for the
    /// next one.
    #[inline(never)]
    fn extension(&mut self, pragmas: &[ast::Pragma], body: Option<&Expr>, e: &Expr) -> R {
        type Apply<'m> = fn(&mut Lower<'m>, &ast::Pragma, &Expr) -> R;
        let known: [(&str, Apply<'m>); 7] = [
            ("default-collation", Self::pragma_default_collation),
            ("copy-namespaces", Self::pragma_copy_namespaces),
            ("copy-base-uri", Self::pragma_copy_base_uri),
            ("static-base-uri", Self::pragma_static_base_uri),
            ("namespaces", Self::pragma_namespaces),
            ("construction", Self::pragma_construction),
            ("documents", Self::pragma_documents),
        ];
        for (name, apply) in known {
            if let Some(p) = urdr_pragma(pragmas, name) {
                let rest = pragmas
                    .iter()
                    .filter(|q| !std::ptr::eq(*q, p))
                    .cloned()
                    .collect();
                let inner = Expr::new(
                    ExprKind::Extension {
                        pragmas: rest,
                        body: body.cloned().map(Box::new),
                    },
                    e.span,
                );
                return apply(self, p, &inner);
            }
        }
        // `urdr:xpath1-compatibility` is the other pragma
        // recognized; others leave the body as written.
        let body = self.optional(body, e.span)?;
        Ok(match urdr_pragma(pragmas, "xpath1-compatibility") {
            Some(p) => Op::new(
                OpKind::Compat {
                    xpath1: p.contents.trim() != "no",
                    body: Box::new(body),
                },
                e.span,
            ),
            None => body,
        })
    }

    /// `urdr:default-collation URI` lowers its body with that default
    /// collation (XQST0038 for one Urdr does not know).
    #[inline(never)]
    fn pragma_default_collation(&mut self, p: &ast::Pragma, inner: &Expr) -> R {
        let uri = p.contents.trim();
        let uri: Option<Arc<str>> = match uri {
            CODEPOINT => None,
            u if self.knows_collation(u) => Some(Arc::from(u)),
            u => {
                return Err(PlanError::w3c(
                    "XQST0038",
                    format!("the default collation {u} is not a collation Urdr knows"),
                    inner.span,
                ));
            }
        };
        let outer = std::mem::replace(&mut self.default_collation, uri.clone());
        let body = self.expr(inner);
        self.default_collation = outer;
        Ok(Op::new(
            OpKind::Collation {
                uri,
                body: Box::new(body?),
            },
            inner.span,
        ))
    }

    /// `urdr:copy-namespaces preserve, no-inherit` lowers its body with
    /// that copy-namespaces mode, as the prolog declaration would
    /// (XQST0013 for contents that are not a mode).
    #[inline(never)]
    fn pragma_copy_namespaces(&mut self, p: &ast::Pragma, inner: &Expr) -> R {
        let mode: Vec<&str> = p.contents.split(',').map(str::trim).collect();
        let copy = match mode.as_slice() {
            [
                preserve @ ("preserve" | "no-preserve"),
                inherit @ ("inherit" | "no-inherit"),
            ] => CopyNamespaces {
                preserve: *preserve == "preserve",
                inherit: *inherit == "inherit",
            },
            _ => {
                return Err(PlanError::w3c(
                    "XQST0013",
                    format!(
                        "urdr:copy-namespaces takes a mode such as 'preserve, inherit', not '{}'",
                        p.contents.trim()
                    ),
                    inner.span,
                ));
            }
        };
        let outer = std::mem::replace(&mut self.copy, copy);
        let body = self.expr(inner);
        self.copy = outer;
        body
    }

    /// `urdr:copy-base-uri` is for a host such as XSLT that makes a
    /// shallow copy of a node. Its body is a sequence of two expressions:
    /// the node copied, and a computed element or document constructor.
    /// The value is what the constructor makes; made as the root of a new
    /// tree, it takes the base URI of the node copied rather than the
    /// static base URI (XSLT 3.0, section 11.9.1), unless it is an
    /// element given an `xml:base` attribute of its own. Any other body
    /// is XQST0013.
    #[inline(never)]
    fn pragma_copy_base_uri(&mut self, _: &ast::Pragma, inner: &Expr) -> R {
        if let ExprKind::Extension {
            pragmas,
            body: Some(body),
        } = &inner.kind
            && pragmas.is_empty()
            && let ExprKind::Sequence(items) = &body.kind
            && let [source, constructor] = items.as_slice()
            && matches!(
                constructor.kind,
                ExprKind::CompElement(..) | ExprKind::CompDocument(_)
            )
        {
            let source = self.expr(source)?;
            self.copy_base = Some(Box::new(source));
            let made = self.expr(constructor);
            self.copy_base = None;
            return made;
        }
        Err(PlanError::w3c(
            "XQST0013",
            "urdr:copy-base-uri takes the node copied and a computed element or document constructor",
            inner.span,
        ))
    }

    /// `urdr:static-base-uri URI` lowers and runs its body with that
    /// static base URI: `fn:static-base-uri`, one-argument
    /// `fn:resolve-uri`, relative URIs of `fn:doc` and the like, and the
    /// base URI of constructed nodes follow it.
    #[inline(never)]
    fn pragma_static_base_uri(&mut self, p: &ast::Pragma, inner: &Expr) -> R {
        let uri: Arc<str> = Arc::from(p.contents.trim());
        let outer = self.base_uri.replace(Arc::clone(&uri));
        let body = self.expr(inner);
        self.base_uri = outer;
        let mut scope = StaticScope {
            base_uri: Some(uri),
            ..self
                .scopes
                .get(self.module)
                .map_or_else(StaticScope::predeclared, |s| (**s).clone())
        };
        if let Some(strip) = self.construction {
            scope.construction_strip = strip;
        }
        if let Some(set) = self.documents {
            scope.documents = set;
        }
        Ok(Op::new(
            OpKind::Scope {
                scope: Arc::new(scope),
                body: Box::new(body?),
            },
            inner.span,
        ))
    }

    /// `urdr:namespaces p1=uri1 p2=uri2` adds namespace bindings to the
    /// statically known namespaces of its body, so that a host such as
    /// XSLT can give casts to QName and NOTATION types the namespaces of
    /// the place they are written. An empty prefix (`=uri`) binds the
    /// default.
    #[inline(never)]
    fn pragma_namespaces(&mut self, p: &ast::Pragma, inner: &Expr) -> R {
        let mut bindings = Vec::new();
        for b in p.contents.split_whitespace() {
            let Some((prefix, uri)) = b.split_once('=') else {
                return Err(PlanError::w3c(
                    "XQST0013",
                    format!("urdr:namespaces takes prefix=uri pairs, not '{b}'"),
                    inner.span,
                ));
            };
            bindings.push((Arc::from(prefix), Arc::from(uri)));
        }
        let mark = self.namespaces.len();
        self.namespaces.extend(bindings);
        let body = self.expr(inner);
        self.namespaces.truncate(mark);
        body
    }

    /// `urdr:construction strip` (or `preserve`) evaluates its body with
    /// that construction mode, as the prolog declaration would, so a host
    /// such as XSLT can choose the mode for each constructor.
    #[inline(never)]
    fn pragma_construction(&mut self, p: &ast::Pragma, inner: &Expr) -> R {
        let strip = match p.contents.trim() {
            "strip" => true,
            "preserve" => false,
            other => {
                return Err(PlanError::w3c(
                    "XQST0013",
                    format!("urdr:construction takes 'strip' or 'preserve', not '{other}'"),
                    inner.span,
                ));
            }
        };
        let outer = self.construction.replace(strip);
        let body = self.expr(inner);
        self.construction = outer;
        let mut scope = StaticScope {
            base_uri: self.base_uri.clone(),
            construction_strip: strip,
            ..self
                .scopes
                .get(self.module)
                .map_or_else(StaticScope::predeclared, |s| (**s).clone())
        };
        if let Some(set) = self.documents {
            scope.documents = set;
        }
        Ok(Op::new(
            OpKind::Scope {
                scope: Arc::new(scope),
                body: Box::new(body?),
            },
            inner.span,
        ))
    }

    /// `urdr:documents N` evaluates its body with the host's document
    /// set `N` in place of the available documents of the dynamic
    /// context ([`StaticScope::documents`]): `fn:doc`,
    /// `fn:doc-available` and `fn:collection` called in the body, and
    /// function items made there, read that set. `0` names the
    /// context's own documents again.
    #[inline(never)]
    fn pragma_documents(&mut self, p: &ast::Pragma, inner: &Expr) -> R {
        let Ok(set) = p.contents.trim().parse::<u32>() else {
            return Err(PlanError::w3c(
                "XQST0013",
                format!(
                    "urdr:documents takes the number of a document set, not '{}'",
                    p.contents.trim()
                ),
                inner.span,
            ));
        };
        let outer = self.documents.replace(set);
        let body = self.expr(inner);
        let scope = self.scope_here();
        self.documents = outer;
        Ok(Op::new(
            OpKind::Scope {
                scope: Arc::new(scope),
                body: Box::new(body?),
            },
            inner.span,
        ))
    }

    /// `input cast as T` for a simple type `T` of the in-scope schema
    /// definitions.
    fn cast_schema(
        &self,
        input: Box<Op>,
        name: &ast::Name,
        optional: bool,
        castable: bool,
        span: Span,
    ) -> R<OpKind> {
        let target = crate::type_named(
            &self.schemas,
            name.uri.as_deref().unwrap_or(""),
            &name.local,
        )
        .ok_or_else(|| PlanError::not_implemented(format!("casting to {}", name.local), span))?;
        Ok(OpKind::CastSchema {
            input,
            target,
            optional,
            castable,
            namespaces: Arc::from(self.namespaces.as_slice()),
        })
    }

    /// Casts a string literal to `xs:QName` or `xs:NOTATION` while
    /// lowering, with the statically known namespaces. Any other operand
    /// of such a cast gets the namespaces to resolve its prefix at run
    /// time. Other casts are left as they are.
    fn qname_cast(&self, kind: OpKind) -> OpKind {
        let OpKind::Cast {
            input,
            target,
            optional,
            castable,
            list,
            ..
        } = kind
        else {
            return kind;
        };
        if let OpKind::Literal(v) = &input.kind
            && matches!(target, AtomicType::QName | AtomicType::Notation)
            && v.type_annotation() == AtomicType::String
            && let Some(text) = v.as_str()
        {
            let parsed = urdr_xsd_types::parse(target, text, &StaticPrefixes(&self.namespaces));
            match (parsed, castable) {
                (Ok(q), false) => return OpKind::Literal(q),
                (r, true) => return OpKind::Literal(urdr_xdm::AtomicValue::boolean(r.is_ok())),
                // The cast fails at run time, with the run-time error.
                (Err(_), false) => {}
            }
        }
        let namespaces = matches!(target, AtomicType::QName | AtomicType::Notation)
            .then(|| Arc::from(self.namespaces.as_slice()));
        OpKind::Cast {
            input,
            target,
            optional,
            castable,
            list,
            namespaces,
        }
    }

    /// Resolves the prefix of a literal decimal-format name now, as
    /// `Q{uri}local`: the evaluator knows no prefixes.
    fn decimal_format_name(&self, name: &mut Op) {
        let OpKind::Literal(v) = &name.kind else {
            return;
        };
        let Some(text) = v.as_str() else {
            return;
        };
        let text = text.trim();
        if let Some((prefix, local)) = text.split_once(':')
            && !text.starts_with("Q{")
            && let Some(uri) = StaticPrefixes(&self.namespaces).resolve_prefix(prefix)
        {
            name.kind =
                OpKind::Literal(urdr_xdm::AtomicValue::string(format!("Q{{{uri}}}{local}")));
        }
    }

    /// The name of a computed constructor. A computed name keeps the
    /// statically known namespaces; for an element name, the default
    /// element namespace is the entry with the empty prefix.
    fn node_name(&mut self, name: &ast::CompName, element: bool) -> R<NodeName> {
        Ok(match name {
            ast::CompName::Name(n) => NodeName::Static(qname(n)),
            ast::CompName::Expr(e) => {
                let mut namespaces: Vec<(Arc<str>, Arc<str>)> = Vec::new();
                for (p, u) in self.namespaces.iter().rev() {
                    if (element || !p.is_empty()) && !namespaces.iter().any(|(q, _)| q == p) {
                        namespaces.push((Arc::clone(p), Arc::clone(u)));
                    }
                }
                NodeName::Computed {
                    expr: self.boxed(e)?,
                    namespaces: namespaces.into(),
                }
            }
        })
    }

    /// A direct element constructor. Its namespace declaration attributes
    /// are in scope for its name, attributes and content; whitespace-only
    /// literal text between tags and enclosed expressions is dropped
    /// unless `declare boundary-space preserve` is in effect.
    #[inline(never)]
    fn dir_element(
        &mut self,
        name: &ast::Name,
        attributes: &[ast::DirAttribute],
        content: &[ast::DirContent],
    ) -> R<OpKind> {
        let mark = self.namespaces.len();
        let direct_mark = self.direct_namespaces.len();
        let inherited: Arc<[Binding]> = self.direct_namespaces.clone().into();
        let mut namespaces = Vec::new();
        for a in attributes {
            let n = &a.name;
            let prefix = match n.prefix.as_deref() {
                Some("xmlns") => n.local.as_str(),
                None if n.local == "xmlns" => "",
                _ => continue,
            };
            let mut value = String::new();
            for p in &a.value {
                if let ast::DirAttrPart::Text(t) | ast::DirAttrPart::Ref(t) = p {
                    value.push_str(t);
                }
            }
            let uri = value.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            let binding = (Arc::from(prefix), Arc::from(uri.as_str()));
            namespaces.push(binding.clone());
            self.direct_namespaces.push(binding.clone());
            self.namespaces.push(binding);
        }
        let result = self.dir_element_inner(name, attributes, content, namespaces, inherited);
        self.namespaces.truncate(mark);
        self.direct_namespaces.truncate(direct_mark);
        result
    }

    fn dir_element_inner(
        &mut self,
        name: &ast::Name,
        attributes: &[ast::DirAttribute],
        content: &[ast::DirContent],
        namespaces: Vec<(Arc<str>, Arc<str>)>,
        inherited: Arc<[Binding]>,
    ) -> R<OpKind> {
        let mut ops = Vec::new();
        for a in attributes {
            let n = &a.name;
            if n.prefix.as_deref() == Some("xmlns") || (n.prefix.is_none() && n.local == "xmlns") {
                continue;
            }
            let mut value = Vec::new();
            let mut text = String::new();
            for p in &a.value {
                match p {
                    // Attribute value normalization: each literal
                    // whitespace character becomes a space.
                    ast::DirAttrPart::Text(t) => text.extend(t.chars().map(|c| {
                        if matches!(c, '\t' | '\n' | '\r') {
                            ' '
                        } else {
                            c
                        }
                    })),
                    ast::DirAttrPart::Ref(t) => text.push_str(t),
                    ast::DirAttrPart::Enclosed(e) => {
                        if !text.is_empty() {
                            value.push(string_literal(&std::mem::take(&mut text), n.span));
                        }
                        if let Some(e) = e {
                            value.push(self.expr(e)?);
                        }
                    }
                }
            }
            if !text.is_empty() {
                value.push(string_literal(&text, n.span));
            }
            ops.push(Op::new(
                OpKind::AttributeConstructor {
                    name: NodeName::Static(qname(n)),
                    value,
                },
                n.span,
            ));
        }
        // A run of literal text, and whether it is only literal whitespace.
        let mut run = String::new();
        let mut boundary = true;
        let flush = |run: &mut String, boundary: &mut bool, ops: &mut Vec<Op>, keep: bool| {
            if !run.is_empty() && (keep || !*boundary) {
                ops.push(string_literal(run, name.span));
            }
            run.clear();
            *boundary = true;
        };
        for c in content {
            match c {
                ast::DirContent::Text(t) => {
                    boundary &= t.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
                    run.push_str(t);
                }
                ast::DirContent::Ref(t) | ast::DirContent::CData(t) => {
                    boundary = false;
                    run.push_str(t);
                }
                ast::DirContent::Enclosed(e) => {
                    flush(&mut run, &mut boundary, &mut ops, self.boundary_preserve);
                    if let Some(e) = e {
                        ops.push(self.expr(e)?);
                    }
                }
                ast::DirContent::Constructor(e) => {
                    flush(&mut run, &mut boundary, &mut ops, self.boundary_preserve);
                    ops.push(self.expr(e)?);
                }
            }
        }
        flush(&mut run, &mut boundary, &mut ops, self.boundary_preserve);
        Ok(OpKind::ElementConstructor {
            name: NodeName::Static(qname(name)),
            namespaces,
            inherited,
            content: ops,
            copy: self.copy,
            copy_base: None,
        })
    }

    /// Lowers a FLWOR expression.
    ///
    /// Like [`Lower::expr`], this recurses for every nested FLWOR
    /// expression, so each kind of clause is lowered by a function of its
    /// own that is never inlined here.
    #[inline(never)]
    fn flwor(&mut self, clauses: &[ast::Clause], ret: &Expr, span: Span) -> R<OpKind> {
        let mark = self.scope.len();
        let mut out = Vec::new();
        // Variables bound by this FLWOR so far, for `group by`.
        let mut bound: Vec<LocalVar> = Vec::new();
        for c in clauses {
            match c {
                ast::Clause::ForScore { binding, score } => {
                    self.for_clause(binding, Some(score), span, &mut out, &mut bound)
                }
                ast::Clause::For(bindings) => bindings
                    .iter()
                    .try_for_each(|b| self.for_clause(b, None, span, &mut out, &mut bound)),
                ast::Clause::LetScore { score, expr } => {
                    self.let_score(score, expr, &mut out, &mut bound)
                }
                ast::Clause::Let(bindings) => bindings
                    .iter()
                    .try_for_each(|b| self.let_clause(b, span, &mut out, &mut bound)),
                ast::Clause::Where(cond) => self.where_clause(cond, &mut out),
                ast::Clause::Count(name) => {
                    let var = self.bind(name);
                    bound.push(var.clone());
                    out.push(Clause::Count(var));
                    Ok(())
                }
                ast::Clause::OrderBy { stable, specs } => {
                    self.order_by(*stable, specs, span, &mut out)
                }
                ast::Clause::GroupBy(specs) => self.group_by(specs, span, &mut out, &mut bound),
                ast::Clause::Window(w) => self.window(w, span, &mut out, &mut bound),
            }?;
        }
        let ret = self.boxed(ret)?;
        self.scope.truncate(mark);
        Ok(OpKind::Flwor { clauses: out, ret })
    }

    /// One binding of a `for` clause, with its score variable if it has
    /// one (XQuery Full Text).
    #[inline(never)]
    fn for_clause(
        &mut self,
        b: &ast::ForBinding,
        score: Option<&ast::Name>,
        span: Span,
        out: &mut Vec<Clause>,
        bound: &mut Vec<LocalVar>,
    ) -> R<()> {
        let input = self.expr(&b.expr)?;
        let ty =
            b.ty.as_ref()
                .map(|t| seq_type(&self.schemas, t, span))
                .transpose()?;
        let var = self.bind(&b.var);
        let position = b.position.as_ref().map(|p| self.bind(p));
        let score = score.map(|s| self.bind(s));
        bound.push(var.clone());
        bound.extend(position.clone());
        bound.extend(score.clone());
        out.push(Clause::For {
            var,
            position,
            score,
            allowing_empty: b.allowing_empty,
            ty,
            input,
        });
        Ok(())
    }

    /// One binding of a `let` clause.
    #[inline(never)]
    fn let_clause(
        &mut self,
        b: &ast::LetBinding,
        span: Span,
        out: &mut Vec<Clause>,
        bound: &mut Vec<LocalVar>,
    ) -> R<()> {
        let value = self.expr(&b.expr)?;
        let ty =
            b.ty.as_ref()
                .map(|t| seq_type(&self.schemas, t, span))
                .transpose()?;
        let var = self.bind(&b.var);
        bound.push(var.clone());
        out.push(Clause::Let { var, ty, value });
        Ok(())
    }

    /// `let score $s := e` (XQuery Full Text).
    #[inline(never)]
    fn let_score(
        &mut self,
        score: &ast::Name,
        expr: &Expr,
        out: &mut Vec<Clause>,
        bound: &mut Vec<LocalVar>,
    ) -> R<()> {
        let scored = self.expr(expr)?;
        let value = Op::new(OpKind::FtScore(Box::new(scored)), expr.span);
        let var = self.bind(score);
        bound.push(var.clone());
        out.push(Clause::Let {
            var,
            ty: None,
            value,
        });
        Ok(())
    }

    /// Lowers a `where` clause onto `out`, as a predicate of the `for`
    /// it tests where that is the same ([`crate::keyed::push_where`]).
    #[inline(never)]
    fn where_clause(&mut self, cond: &Expr, out: &mut Vec<Clause>) -> R<()> {
        let cond = self.expr(cond)?;
        crate::keyed::push_where(out, cond);
        Ok(())
    }

    /// An `order by` clause.
    #[inline(never)]
    fn order_by(
        &mut self,
        stable: bool,
        specs: &[ast::OrderSpec],
        span: Span,
        out: &mut Vec<Clause>,
    ) -> R<()> {
        let specs = specs
            .iter()
            .map(|s| {
                Ok(OrderSpec {
                    key: self.expr(&s.expr)?,
                    descending: s.descending.unwrap_or(false),
                    empty_greatest: s.empty_greatest.unwrap_or(self.empty_greatest),
                    collation: self.collation(s.collation.as_deref(), span)?,
                })
            })
            .collect::<R<Vec<_>>>()?;
        out.push(Clause::OrderBy { stable, specs });
        Ok(())
    }

    /// A `group by` clause.
    #[inline(never)]
    fn group_by(
        &mut self,
        specs: &[ast::GroupingSpec],
        span: Span,
        out: &mut Vec<Clause>,
        bound: &mut Vec<LocalVar>,
    ) -> R<()> {
        // `group by $k := e` is `let $k := e` followed by
        // `group by $k`; all the lets come first, so a key
        // names the last binding of its variable (`group by
        // $y := $y, $y := $y mod 2` groups twice on the second).
        let mut specs_named = Vec::with_capacity(specs.len());
        for g in specs {
            if let Some(value) = &g.expr {
                let mut value = self.expr(value)?;
                let ty =
                    g.ty.as_ref()
                        .map(|t| seq_type(&self.schemas, t, span))
                        .transpose()?;
                if ty.is_some() {
                    // The declared type is that of the atomized key.
                    let data = urdr_xq_functions::lookup(FN, "data", Version::V3_1)
                        .ok_or_else(|| PlanError::not_implemented("fn:data", span))?;
                    let s = value.span;
                    value = Op::new(
                        OpKind::Call {
                            function: data,
                            args: vec![value],
                        },
                        s,
                    );
                }
                let var = self.bind(&g.var);
                out.push(Clause::Let { var, ty, value });
            }
            specs_named.push((var_name(&g.var), g));
        }
        let mut keys = Vec::new();
        for (name, g) in specs_named {
            let var = self
                .scope
                .iter()
                .rev()
                .find(|v| v.name == name)
                .cloned()
                .ok_or_else(|| {
                    PlanError::w3c(
                        "XQST0094",
                        format!("the grouping variable {name} is not bound by this FLWOR"),
                        span,
                    )
                })?;
            let c = self.collation(g.collation.as_deref(), span)?;
            keys.push((var, c));
        }
        let others = bound
            .iter()
            .filter(|v| !keys.iter().any(|(k, _)| k.id == v.id))
            .cloned()
            .collect();
        for (k, _) in &keys {
            if !bound.iter().any(|v| v.id == k.id) {
                bound.push(k.clone());
            }
        }
        out.push(Clause::GroupBy { keys, others });
        Ok(())
    }

    /// A window clause.
    #[inline(never)]
    fn window(
        &mut self,
        w: &ast::WindowClause,
        span: Span,
        out: &mut Vec<Clause>,
        bound: &mut Vec<LocalVar>,
    ) -> R<()> {
        let input = self.expr(&w.expr)?;
        let ty =
            w.ty.as_ref()
                .map(|t| seq_type(&self.schemas, t, span))
                .transpose()?;
        let start = self.window_condition(&w.start, bound)?;
        let end = match &w.end {
            Some((only, c)) => Some((*only, self.window_condition(c, bound)?)),
            None => None,
        };
        let var = self.bind(&w.var);
        bound.push(var.clone());
        out.push(Clause::Window(Box::new(Window {
            tumbling: w.tumbling,
            var,
            ty,
            input,
            start,
            end,
        })));
        Ok(())
    }

    /// Binds a window condition's variables, then lowers its `when`
    /// expression, which sees them.
    fn window_condition(
        &mut self,
        c: &ast::WindowCondition,
        bound: &mut Vec<LocalVar>,
    ) -> R<WindowCondition> {
        let mut var = |n: &Option<ast::Name>, l: &mut Self| {
            n.as_ref().map(|n| {
                let v = l.bind(n);
                bound.push(v.clone());
                v
            })
        };
        let current = var(&c.current, self);
        let position = var(&c.position, self);
        let previous = var(&c.previous, self);
        let next = var(&c.next, self);
        Ok(WindowCondition {
            current,
            position,
            previous,
            next,
            when: self.expr(&c.when)?,
        })
    }

    #[inline(never)]
    fn binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr, e: &Expr) -> R<OpKind> {
        if op == BinaryOp::Concat {
            let mut parts = Vec::new();
            self.concat_parts(lhs, &mut parts)?;
            self.concat_parts(rhs, &mut parts)?;
            return Ok(OpKind::Concat(parts));
        }
        binary(op, self.boxed(lhs)?, self.boxed(rhs)?, e)
    }

    /// Flattens `a || b || c` into one list of operands.
    fn concat_parts(&mut self, e: &Expr, out: &mut Vec<Op>) -> R<()> {
        if let ExprKind::Binary {
            op: BinaryOp::Concat,
            lhs,
            rhs,
        } = &e.kind
        {
            self.concat_parts(lhs, out)?;
            return self.concat_parts(rhs, out);
        }
        out.push(self.expr(e)?);
        Ok(())
    }

    #[inline(never)]
    fn path(&mut self, root: PathRoot, steps: &[ast::Step], e: &Expr) -> R {
        let schemas = Arc::clone(&self.schemas);
        path(&schemas, root, steps, e, &mut |x| self.expr(x))
    }
}

/// The last pragma of an extension expression that is Urdr's `urdr:local`.
fn urdr_pragma<'a>(pragmas: &'a [ast::Pragma], local: &str) -> Option<&'a ast::Pragma> {
    pragmas.iter().rev().find(|p| {
        p.name.uri.as_deref() == Some(urdr_xq_functions::URDR_NAMESPACE) && p.name.local == local
    })
}

fn catch_test(t: &ast::NameTest, span: Span) -> R<ErrorTest> {
    Ok(match t {
        ast::NameTest::Name(n) => (
            Some(Arc::from(n.uri.as_deref().unwrap_or(""))),
            Some(Arc::from(n.local.as_str())),
        ),
        ast::NameTest::Any => (None, None),
        ast::NameTest::Local(l) => (None, Some(Arc::from(l.as_str()))),
        ast::NameTest::Uri(u) => (Some(Arc::from(u.as_str())), None),
        ast::NameTest::Prefix(_) => {
            return Err(PlanError::not_implemented("an unresolved prefix", span));
        }
    })
}

/// The atomic type of `cast as` and `castable as`, and whether it is the
/// item type of a built-in list type instead.
fn cast_target(name: &ast::Name, span: Span) -> R<(AtomicType, bool)> {
    if name.uri.as_deref() == Some(XS) {
        if let Some(t) = AtomicType::from_local_name(&name.local) {
            return Ok((t, false));
        }
        if let Some(t) = crate::list_item_type(&name.local) {
            return Ok((t, true));
        }
    }
    Err(PlanError::not_implemented(
        format!("casting to {}", name.local),
        span,
    ))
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

fn arith(op: ArithOp, lhs: Box<Op>, rhs: Box<Op>) -> OpKind {
    OpKind::Arithmetic { op, lhs, rhs }
}

fn set(op: SetOp, lhs: Box<Op>, rhs: Box<Op>) -> OpKind {
    OpKind::SetOperation { op, lhs, rhs }
}

fn node_cmp(op: NodeOrder, lhs: Box<Op>, rhs: Box<Op>) -> OpKind {
    OpKind::NodeComparison { op, lhs, rhs }
}

fn binary(op: BinaryOp, lhs: Box<Op>, rhs: Box<Op>, _e: &Expr) -> R<OpKind> {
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
        BinaryOp::Add => return Ok(arith(ArithOp::Add, lhs, rhs)),
        BinaryOp::Sub => return Ok(arith(ArithOp::Sub, lhs, rhs)),
        BinaryOp::Mul => return Ok(arith(ArithOp::Mul, lhs, rhs)),
        BinaryOp::Div => return Ok(arith(ArithOp::Div, lhs, rhs)),
        BinaryOp::IDiv => return Ok(arith(ArithOp::IDiv, lhs, rhs)),
        BinaryOp::Mod => return Ok(arith(ArithOp::Mod, lhs, rhs)),
        BinaryOp::Range => return Ok(OpKind::Range(lhs, rhs)),
        BinaryOp::Union => return Ok(set(SetOp::Union, lhs, rhs)),
        BinaryOp::Intersect => return Ok(set(SetOp::Intersect, lhs, rhs)),
        BinaryOp::Except => return Ok(set(SetOp::Except, lhs, rhs)),
        BinaryOp::Is => return Ok(node_cmp(NodeOrder::Is, lhs, rhs)),
        BinaryOp::Precedes => return Ok(node_cmp(NodeOrder::Precedes, lhs, rhs)),
        BinaryOp::Follows => return Ok(node_cmp(NodeOrder::Follows, lhs, rhs)),
        BinaryOp::SimpleMap => {
            return Ok(OpKind::SimpleMap {
                input: lhs,
                mapping: rhs,
            });
        }
        BinaryOp::Concat => return Ok(OpKind::Concat(vec![*lhs, *rhs])),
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
        && predicates.iter().all(|p| {
            // A predicate that gives a boolean, or only nodes (`[@id]`),
            // and does not ask for its position or the size.
            (p.kind.is_boolean() && !mentions_focus_position(p)) || crate::keyed::position_free(p)
        })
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

/// Whether `op` calls `fn:position` or `fn:last` anywhere. A predicate
/// that does depends on which children its step selected, so
/// `//T[last() = 1]` cannot become `descendant::T[last() = 1]`, nor a
/// filter over an index scan of every `T`
/// ([`use_path_index`](crate::use_path_index)).
pub(crate) fn mentions_focus_position(op: &Op) -> bool {
    matches!(op.kind, OpKind::Position | OpKind::Last)
        || crate::visit::children(op)
            .into_iter()
            .any(mentions_focus_position)
}

fn path(
    sch: &[Arc<xsd::Schema>],
    root: PathRoot,
    steps: &[ast::Step],
    e: &Expr,
    expr: &mut dyn FnMut(&Expr) -> R,
) -> R {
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
                let axis = lower_axis(*axis);
                Op::new(
                    OpKind::AxisStep {
                        axis,
                        test: node_test(sch, test, axis, s.span)?,
                        predicates: predicates.iter().map(&mut *expr).collect::<R<Vec<_>>>()?,
                    },
                    s.span,
                )
            }
        };
        acc = Some(join(acc, op));
    }
    acc.ok_or_else(|| PlanError::not_implemented("an empty path", e.span))
}

fn lower_axis(axis: ast::Axis) -> Axis {
    match axis {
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
        ast::Axis::Namespace => Axis::Namespace,
    }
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

fn node_test(
    sch: &[Arc<xsd::Schema>],
    test: &ast::NodeTest,
    axis: Axis,
    span: Span,
) -> R<NodeTest> {
    match test {
        ast::NodeTest::Name(n) => name_test(n, axis.principal_kind(), span),
        ast::NodeTest::Kind(k) => kind_test(sch, k, span),
    }
}

/// The built-in types a kind test may name besides the atomic types:
/// the list types have no `AtomicType` variant.
const BUILTIN_NON_ATOMIC: [&str; 7] = [
    "numeric",
    "anyType",
    "untyped",
    "anySimpleType",
    "NMTOKENS",
    "IDREFS",
    "ENTITIES",
];

/// `test` restricted to nodes of the type `ty`. Only built-in types can
/// be named, or types of the in-scope schema definitions.
fn typed(
    sch: &[Arc<xsd::Schema>],
    test: NodeTest,
    ty: &ast::Name,
    nillable: bool,
    span: Span,
) -> R<NodeTest> {
    let namespace = ty.uri.as_deref().unwrap_or("");
    let definition = crate::type_named(sch, namespace, &ty.local);
    let known = (namespace == XS
        && (AtomicType::from_local_name(&ty.local).is_some()
            || BUILTIN_NON_ATOMIC.contains(&ty.local.as_str())))
        || definition.is_some();
    if !known {
        return Err(PlanError::not_implemented(
            "a kind test with a schema-defined type",
            span,
        ));
    }
    Ok(NodeTest::Typed {
        test: Box::new(test),
        namespace: Arc::from(namespace),
        local: Arc::from(ty.local.as_str()),
        nillable,
        ty: definition,
    })
}

fn kind_test(sch: &[Arc<xsd::Schema>], test: &KindTest, span: Span) -> R<NodeTest> {
    Ok(match test {
        KindTest::AnyKind => NodeTest::AnyKind,
        KindTest::Document(None) => NodeTest::Kind(NodeKind::Document),
        KindTest::Document(Some(inner)) => match &**inner {
            KindTest::Element { .. } | KindTest::SchemaElement(_) => {
                NodeTest::Document(Box::new(kind_test(sch, inner, span)?))
            }
            _ => {
                return Err(PlanError::not_implemented(
                    "document-node(schema-element(...))",
                    span,
                ));
            }
        },
        KindTest::Element {
            name,
            ty: Some((ty, nillable)),
        } => {
            let base = kind_test(
                sch,
                &KindTest::Element {
                    name: name.clone(),
                    ty: None,
                },
                span,
            )?;
            typed(sch, base, ty, *nillable, span)?
        }
        KindTest::Attribute { name, ty: Some(ty) } => {
            let base = kind_test(
                sch,
                &KindTest::Attribute {
                    name: name.clone(),
                    ty: None,
                },
                span,
            )?;
            typed(sch, base, ty, true, span)?
        }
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
        KindTest::SchemaElement(n) => NodeTest::Schema {
            kind: NodeKind::Element,
            decls: crate::element_decls(sch, n.uri.as_deref().unwrap_or(""), &n.local)
                .ok_or_else(|| undeclared(n, "element", span))?,
        },
        KindTest::SchemaAttribute(n) => NodeTest::Schema {
            kind: NodeKind::Attribute,
            decls: vec![
                crate::attribute_decl(sch, n.uri.as_deref().unwrap_or(""), &n.local)
                    .ok_or_else(|| undeclared(n, "attribute", span))?,
            ],
        },
    })
}

/// `XPST0008` for a `schema-element` or `schema-attribute` test naming
/// an undeclared element or attribute (the analyzer finds these first).
fn undeclared(n: &ast::Name, what: &str, span: Span) -> PlanError {
    PlanError::w3c(
        "XPST0008",
        format!("no {what} declaration named {} is in scope", n.local),
        span,
    )
}

fn seq_type(sch: &[Arc<xsd::Schema>], t: &ast::SequenceType, span: Span) -> R<SeqType> {
    Ok(match t {
        ast::SequenceType::Empty => SeqType {
            item: None,
            occurrence: Occurrence::Optional,
        },
        ast::SequenceType::Item(item, occ) => SeqType {
            item: Some(item_test(sch, item, span)?),
            occurrence: match occ {
                ast::Occurrence::One => Occurrence::One,
                ast::Occurrence::Optional => Occurrence::Optional,
                ast::Occurrence::ZeroOrMore => Occurrence::ZeroOrMore,
                ast::Occurrence::OneOrMore => Occurrence::OneOrMore,
            },
        },
    })
}

fn item_test(sch: &[Arc<xsd::Schema>], t: &ast::ItemType, span: Span) -> R<ItemTest> {
    Ok(match t {
        ast::ItemType::AnyItem => ItemTest::Any,
        ast::ItemType::Kind(k) => ItemTest::Node(kind_test(sch, k, span)?),
        ast::ItemType::Atomic(n) if n.uri.as_deref() == Some(XS) && n.local == "numeric" => {
            ItemTest::Numeric
        }
        ast::ItemType::Atomic(n) if n.uri.as_deref() == Some(XS) && n.local == "error" => {
            ItemTest::Error
        }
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
        ast::ItemType::Atomic(n) => {
            match crate::type_named(sch, n.uri.as_deref().unwrap_or(""), &n.local) {
                Some(t) => ItemTest::Schema(t),
                None => {
                    return Err(PlanError::not_implemented(
                        format!("the type {}", n.local),
                        span,
                    ));
                }
            }
        }
        ast::ItemType::AnyMap => ItemTest::AnyMap,
        ast::ItemType::Map(key, value) => {
            let key = match item_test(sch, &ast::ItemType::Atomic(key.clone()), span)? {
                ItemTest::Atomic(t) => t,
                _ => return Err(PlanError::not_implemented("this map key type", span)),
            };
            ItemTest::Map(key, Box::new(seq_type(sch, value, span)?))
        }
        ast::ItemType::Array(member) => ItemTest::Array(Box::new(seq_type(sch, member, span)?)),
        ast::ItemType::AnyArray => ItemTest::AnyArray,
        ast::ItemType::AnyFunction(_) => ItemTest::AnyFunction,
        ast::ItemType::Function { params, ret, .. } => ItemTest::Function {
            params: params
                .iter()
                .map(|p| seq_type(sch, p, span))
                .collect::<R<Vec<_>>>()?,
            ret: Box::new(seq_type(sch, ret, span)?),
        },
    })
}

/// The XML Schema namespace.
const XS: &str = "http://www.w3.org/2001/XMLSchema";

/// The namespace of the built-in functions.
const FN: &str = "http://www.w3.org/2005/xpath-functions";

/// Whether `annotations` include `%updating` (XQuery Update).
fn is_updating(annotations: &[ast::Annotation]) -> bool {
    annotations.iter().any(|a| {
        a.name.local == "updating" && a.name.uri.as_deref() == Some("http://www.w3.org/2012/xquery")
    })
}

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
        | PrologDecl::Revalidation { span, .. }
        | PrologDecl::FtOption { span, .. }
        | PrologDecl::Option { span, .. } => *span,
    }
}

/// Checks the `language` options of a full-text selection: each must be
/// an `xs:language` (`XPTY0004`) whose primary subtag is a two- or
/// three-letter ISO 639 code (`FTST0009` otherwise, as for `x`). Words
/// are cut the same way in every language; the language picks the
/// stemmer.
fn check_ft_languages(selection: &mut ast::FtSelection<Op>, span: Span) -> Result<(), PlanError> {
    let mut error = None;
    selection.for_each_option_mut(&mut |o| {
        if let ast::FtMatchOption::Language(lang) = o {
            if error.is_some() {
                return;
            }
            let mut parts = lang.split('-');
            let primary = parts.next().unwrap_or("");
            let lexical = (1..=8).contains(&primary.len())
                && primary.chars().all(|c| c.is_ascii_alphabetic())
                && parts.all(|p| {
                    (1..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric())
                });
            if !lexical {
                error = Some(PlanError::w3c(
                    "XPTY0004",
                    format!("'{lang}' is not a valid language for a full-text 'language' option"),
                    span,
                ));
            } else if !(2..=3).contains(&primary.len()) {
                error = Some(PlanError::w3c(
                    "FTST0009",
                    format!("the full-text language '{lang}' is not supported"),
                    span,
                ));
            }
        }
    });
    error.map_or(Ok(()), Err)
}
