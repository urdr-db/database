//! The analysis walk: builds the static context from the prolog and imports,
//! resolves names in place and raises static errors.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xml_validate::xsd;

use urdr_xq_syntax::ast::*;
use urdr_xq_syntax::{Language, ParseOptions, Span, Version, parse, suggest};

use crate::context::{
    BUILTIN_COLLATIONS, LibrarySource, ModuleResolver, SchemaImportError, StaticContext,
    UCA_COLLATION,
};
use crate::error::StaticError;
use crate::names::{ExpandedName, collapse, ns, well_known_namespace};
use crate::types::{TypeKind, ZERO_DIGITS, xs_type};

type R<T = ()> = Result<T, StaticError>;

fn err<T>(code: &'static str, span: Span, message: impl Into<String>) -> R<T> {
    Err(StaticError::new(code, message, span))
}

/// A name as the query writes it, for a message: with its prefix, or as
/// a URI-qualified name.
fn written(n: &Name) -> String {
    match (&n.prefix, &n.uri) {
        (Some(p), _) => format!("{p}:{}", n.local),
        (None, Some(u)) if !u.is_empty() => format!("Q{{{u}}}{}", n.local),
        _ => n.local.clone(),
    }
}

/// Parses and analyzes a query.
///
/// # Errors
/// The first syntax or static error found.
pub fn analyze_query(
    src: &str,
    ctx: &StaticContext,
    resolver: &dyn ModuleResolver,
) -> Result<Module, StaticError> {
    analyze_program(src, ctx, resolver).map(|p| p.main)
}

/// A main module with the library modules it imports, directly or through
/// other libraries, all analyzed.
#[derive(Debug, Clone)]
pub struct Program {
    /// The main module.
    pub main: Module,
    /// Each library module file once, in the order they were loaded.
    pub libraries: Vec<Module>,
    /// The text and place of each of [`Program::libraries`], in the same
    /// order, as the resolver gave them.
    pub sources: Vec<LibrarySource>,
    /// The in-scope schema definitions (SA-05): the host's, then each
    /// schema a module imports, once each.
    pub schemas: Vec<Arc<xsd::Schema>>,
}

/// Parses and analyzes a query and keeps the library modules it imports,
/// which the planner needs to lower their functions and variables.
///
/// # Errors
/// The first syntax or static error found.
pub fn analyze_program(
    src: &str,
    ctx: &StaticContext,
    resolver: &dyn ModuleResolver,
) -> Result<Program, StaticError> {
    let mut main = parse(
        src,
        ParseOptions {
            language: ctx.language,
            version: ctx.version,
            xml11: ctx.xml11,
            update: ctx.update,
        },
    )?;
    let (libraries, sources, schemas) = analyze_all(&mut main, ctx, resolver)?;
    Ok(Program {
        main,
        libraries,
        sources,
        schemas,
    })
}

/// Analyzes a parsed main module in `ctx`, resolving names in place.
///
/// After success every [`Name`] in the tree has its `uri` set (the empty
/// string for no namespace). Library modules named by `import module` are
/// loaded through `resolver` and analyzed as well.
///
/// # Errors
/// The first static error found. Errors in an imported module carry that
/// module's namespace ([`StaticError::module`]).
pub fn analyze(
    module: &mut Module,
    ctx: &StaticContext,
    resolver: &dyn ModuleResolver,
) -> Result<(), StaticError> {
    analyze_with_libraries(module, ctx, resolver).map(drop)
}

/// Analyzes a parsed main module as [`analyze`] does and returns the
/// library modules it imports, analyzed.
///
/// # Errors
/// As [`analyze`].
pub fn analyze_with_libraries(
    module: &mut Module,
    ctx: &StaticContext,
    resolver: &dyn ModuleResolver,
) -> Result<Vec<Module>, StaticError> {
    analyze_all(module, ctx, resolver).map(|(libraries, _, _)| libraries)
}

/// What [`analyze_all`] gives: the libraries, their sources and the
/// in-scope schemas.
type Analyzed = (Vec<Module>, Vec<LibrarySource>, Vec<Arc<xsd::Schema>>);

/// [`analyze_with_libraries`], also giving the libraries' sources and the
/// in-scope schemas.
fn analyze_all(
    module: &mut Module,
    ctx: &StaticContext,
    resolver: &dyn ModuleResolver,
) -> Result<Analyzed, StaticError> {
    let mut global = Global {
        ctx,
        resolver,
        modules: HashMap::new(),
        files: 0,
        libraries: Vec::new(),
        sources: Vec::new(),
        declarations: Vec::new(),
        schemas: ctx.schema.iter().cloned().collect(),
    };
    ModuleAnalyzer::new(&mut global, None, 0).run(module)?;
    if ctx.language == Language::XQuery && ctx.version < Version::V3_0 {
        circular_declarations(&global.declarations)?;
        circular_modules(&global.declarations)?;
    }
    if ctx.update && ctx.language == Language::XQuery {
        let updating = crate::update::updating_functions(global.libraries.iter().chain([&*module]));
        for (lib, source) in global.libraries.iter().zip(&global.sources) {
            crate::update::check_module(lib, &updating).map_err(|e| match &lib.module_decl {
                Some(d) => e.in_source(&d.uri, source),
                None => e,
            })?;
        }
        crate::update::check_module(module, &updating)?;
    }
    Ok((global.libraries, global.sources, global.schemas))
}

/// What a library module makes visible to modules that import it.
#[derive(Debug, Clone, Default)]
struct Exports {
    /// Name, arity, declaration span and the file it is declared in.
    functions: Vec<(ExpandedName, usize, Span, usize)>,
    /// Name, declaration span and file.
    variables: Vec<(ExpandedName, Span, usize)>,
    /// The schema types, and the element and attribute declarations of
    /// `schema-element()` and `schema-attribute()`, that its public
    /// function and variable declarations name, which an importing module
    /// must have in scope (`XQST0036`).
    types: Vec<SchemaName>,
}

/// A schema component that a sequence type names.
#[derive(Debug, Clone)]
enum SchemaName {
    Type(ExpandedName),
    Element(ExpandedName),
    Attribute(ExpandedName),
}

impl std::fmt::Display for SchemaName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SchemaName::Type(n) => write!(f, "the type {n}"),
            SchemaName::Element(n) => write!(f, "the element declaration {n}"),
            SchemaName::Attribute(n) => write!(f, "the attribute declaration {n}"),
        }
    }
}

/// State shared by all modules of one query.
struct Global<'c> {
    ctx: &'c StaticContext,
    resolver: &'c dyn ModuleResolver,
    /// Library modules by target namespace. A module is entered here as soon
    /// as its declarations are known, before its imports are followed, so
    /// that modules may import each other.
    modules: HashMap<String, Exports>,
    /// Number of library module files loaded so far, to tell them apart.
    files: usize,
    /// The library modules analyzed so far.
    libraries: Vec<Module>,
    /// Their texts and places, in the same order.
    sources: Vec<LibrarySource>,
    /// XQuery 1.0 only: each variable and function declaration with the
    /// file it is in, what it refers to and where it is.
    declarations: Vec<DeclRefs>,
    /// The in-scope schema definitions of all modules together.
    schemas: Vec<Arc<xsd::Schema>>,
}

/// A declaration, the file it is in, the declarations it refers to and its
/// span.
type DeclRefs = (Decl, usize, Vec<Decl>, Span);

/// The namespace prefixes no declaration may bind.
fn reserved_prefix(prefix: &str) -> bool {
    prefix == "xml" || prefix == "xmlns"
}

/// Namespaces in which a query may not declare functions (`XQST0045`).
const RESERVED_NAMESPACES: &[&str] = &[
    ns::XML,
    ns::XS,
    ns::XSI,
    ns::FN,
    ns::MATH,
    ns::MAP,
    ns::ARRAY,
    ns::URDR,
];

/// Valid serialization parameter names for `declare option output:*`.
const OUTPUT_PARAMETERS: &[&str] = &[
    "allow-duplicate-names",
    "byte-order-mark",
    "cdata-section-elements",
    "doctype-public",
    "doctype-system",
    "encoding",
    "escape-uri-attributes",
    "html-version",
    "include-content-type",
    "indent",
    "item-separator",
    "json-node-output-method",
    "media-type",
    "method",
    "normalization-form",
    "omit-xml-declaration",
    "standalone",
    "suppress-indentation",
    "undeclare-prefixes",
    "version",
    "parameter-document",
];

/// Whether `uri` is a valid `xs:anyURI` literal for a namespace or module
/// URI: percent signs must start an escape (`XQST0046`).
fn valid_uri(uri: &str) -> bool {
    let b = uri.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let ok = b.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit);
            if !ok {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

struct ModuleAnalyzer<'g, 'c> {
    g: &'g mut Global<'c>,
    xquery: bool,
    /// Target namespace when analyzing a library module.
    library: Option<String>,
    /// Statically known namespaces, innermost frame last.
    ns_frames: Vec<Vec<(String, String)>>,
    /// Default element namespace, innermost last.
    default_element: Vec<String>,
    default_function: String,
    base_uri: Option<String>,
    /// Declared and imported functions: name to accepted arities.
    functions: HashMap<ExpandedName, Vec<usize>>,
    /// Prolog, imported and host variables.
    globals: HashSet<ExpandedName>,
    /// Local variables in scope, innermost last.
    locals: Vec<ExpandedName>,
    /// Variables bound by the clauses of the enclosing FLWOR expressions.
    flwor_vars: Vec<Vec<ExpandedName>>,
    /// Variable being initialized, which is not in scope in its own initializer.
    initializing: Option<ExpandedName>,
    /// XQuery 1.0 only: this module's prolog variables not declared yet,
    /// which are not in scope (XQuery 3.0 put every prolog variable in
    /// scope everywhere).
    undeclared: HashSet<ExpandedName>,
    /// XQuery 1.0 only: the global variables and functions referred to by
    /// the declaration being analyzed, for finding circular declarations
    /// statically.
    refs: RefCell<Vec<Decl>>,
    /// The module is XQuery 1.0.
    xquery10: bool,
    decimal_formats: HashSet<Option<ExpandedName>>,
    /// Which module file this is (see [`Global::files`]).
    file: usize,
    /// In-scope schema definitions: the host's, then those the module
    /// imports (SA-05).
    schemas: Vec<Arc<xsd::Schema>>,
    /// The module's default full-text match options (`declare
    /// ft-option`), one per option group.
    ft_options: Vec<FtMatchOption>,
}

/// How the name of a computed constructor is resolved.
#[derive(Clone, Copy)]
enum Computed {
    /// As an element name, with the default element namespace.
    Element,
    /// As an attribute name, with no default namespace.
    Attribute,
    /// An NCName (a namespace prefix or a processing instruction target).
    NcName,
}

impl<'g, 'c> ModuleAnalyzer<'g, 'c> {
    fn new(g: &'g mut Global<'c>, library: Option<String>, file: usize) -> Self {
        let ctx = g.ctx;
        let mut globals: HashSet<ExpandedName> = HashSet::new();
        if library.is_none() {
            globals.extend(ctx.variables.iter().cloned());
        }
        let mut decimal_formats = HashSet::new();
        decimal_formats.extend(ctx.decimal_formats.iter().cloned().map(Some));
        Self {
            g,
            xquery: ctx.language == Language::XQuery,
            library,
            ns_frames: vec![ctx.namespaces.clone()],
            default_element: vec![ctx.default_element_namespace.clone()],
            default_function: ctx.default_function_namespace.clone(),
            base_uri: ctx.base_uri.clone(),
            functions: HashMap::new(),
            globals,
            locals: Vec::new(),
            flwor_vars: Vec::new(),
            initializing: None,
            undeclared: HashSet::new(),
            refs: RefCell::new(Vec::new()),
            xquery10: ctx.language == Language::XQuery && ctx.version < Version::V3_0,
            decimal_formats,
            file,
            schemas: ctx.schema.iter().cloned().collect(),
            ft_options: Vec::new(),
        }
    }

    fn ctx(&self) -> &'c StaticContext {
        self.g.ctx
    }

    // ---- namespaces and names ----

    fn lookup_prefix(&self, prefix: &str) -> Option<&str> {
        self.ns_frames
            .iter()
            .rev()
            .flat_map(|f| f.iter().rev())
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.as_str())
    }

    /// Resolves `name` in place. `default` is the namespace of an unprefixed
    /// lexical QName.
    fn resolve(&self, name: &mut Name, default: &str) -> R<ExpandedName> {
        let uri = if let Some(uri) = &name.uri {
            if name.prefix.is_none() {
                let uri = collapse(uri);
                if uri == ns::XMLNS {
                    return err(
                        "XQST0070",
                        name.span,
                        "no name can be in the namespace reserved for namespace declarations",
                    );
                }
                uri
            } else {
                uri.clone()
            }
        } else if let Some(prefix) = &name.prefix {
            match self.lookup_prefix(prefix) {
                Some(u) if !u.is_empty() => u.to_owned(),
                _ => return Err(self.undeclared_prefix(prefix, name.span)),
            }
        } else {
            default.to_owned()
        };
        name.uri = Some(uri.clone());
        Ok(ExpandedName::new(uri, name.local.clone()))
    }

    /// `XPST0081` for `prefix`, with where and how to declare it, and the
    /// declared prefix it is likely a slip for.
    fn undeclared_prefix(&self, prefix: &str, span: Span) -> StaticError {
        let mut message = format!("namespace prefix '{prefix}' is not declared");
        let declared: Vec<&str> = self
            .ns_frames
            .iter()
            .flatten()
            .filter(|(p, u)| !p.is_empty() && !u.is_empty())
            .map(|(p, _)| p.as_str())
            .collect();
        if let Some(p) = suggest::closest(prefix, declared) {
            message.push_str(&format!(". Did you mean '{p}'?"));
        } else {
            // A usual URI is given whole; for another prefix the person
            // fills in their own.
            let uri = well_known_namespace(prefix).unwrap_or("…its namespace URI…");
            let uri = format!("\"{uri}\"");
            if self.ctx().stylesheet {
                message.push_str(&format!(
                    ". Declare it on xsl:stylesheet, or on an element around this one: \
                     xmlns:{prefix}={uri}"
                ));
            } else if self.xquery {
                message.push_str(&format!(
                    ". Declare it at the top of the query: declare namespace {prefix} = {uri};"
                ));
            } else {
                message.push_str(&format!(
                    ". Declare it where the expression is used, such as \
                     xmlns:{prefix}={uri} on the stylesheet's root element"
                ));
            }
        }
        StaticError::new("XPST0081", message, span)
    }

    fn element_name(&self, name: &mut Name) -> R<ExpandedName> {
        let d = self.default_element.last().cloned().unwrap_or_default();
        self.resolve(name, &d)
    }

    fn plain_name(&self, name: &mut Name) -> R<ExpandedName> {
        self.resolve(name, "")
    }

    fn function_name(&self, name: &mut Name) -> R<ExpandedName> {
        let d = self.default_function.clone();
        self.resolve(name, &d)
    }

    // ---- modules ----

    fn run(mut self, module: &mut Module) -> R {
        self.declare(module)?;
        self.finish(module)
    }

    /// The analyzer of a library module found at `source`'s place, which
    /// becomes its static base URI.
    fn placed(mut self, source: &LibrarySource) -> Self {
        if let Some(place) = &source.location {
            self.base_uri = Some(place.clone());
        }
        self
    }

    /// Builds the module's own static context and collects its declarations.
    fn declare(&mut self, module: &mut Module) -> R<Exports> {
        if let Some(decl) = &mut module.module_decl {
            decl.uri = collapse(&decl.uri);
            if decl.uri.is_empty() {
                return err(
                    "XQST0088",
                    decl.span,
                    "a module namespace must not be empty",
                );
            }
            self.check_binding(&decl.prefix, &decl.uri, decl.span)?;
            self.ns_frames
                .push(vec![(decl.prefix.clone(), decl.uri.clone())]);
        } else {
            self.ns_frames.push(Vec::new());
        }
        self.namespace_declarations(module)?;
        self.settings(module)?;
        self.declarations(module)
    }

    /// Follows the imports and analyzes every expression.
    fn finish(mut self, module: &mut Module) -> R {
        self.imports(module)?;
        self.bodies(module)
    }

    fn check_binding(&self, prefix: &str, uri: &str, span: Span) -> R {
        if reserved_prefix(prefix) {
            return err(
                "XQST0070",
                span,
                format!("the prefix '{prefix}' cannot be declared"),
            );
        }
        if uri == ns::XML || uri == ns::XMLNS {
            return err(
                "XQST0070",
                span,
                format!("the namespace '{uri}' cannot be bound to a prefix"),
            );
        }
        Ok(())
    }

    /// Namespace declarations, default namespaces and the prefixes of
    /// imports, which are in scope for the whole module.
    fn namespace_declarations(&mut self, module: &Module) -> R {
        let mut declared: HashSet<String> = HashSet::new();
        if let Some(decl) = &module.module_decl {
            declared.insert(decl.prefix.clone());
        }
        let mut default_element = false;
        let mut default_function = false;
        for d in &module.prolog {
            let (prefix, uri, span) = match d {
                PrologDecl::Namespace { prefix, uri, span } => (Some(prefix), uri, *span),
                PrologDecl::ModuleImport {
                    prefix, uri, span, ..
                } => (prefix.as_ref(), uri, *span),
                PrologDecl::SchemaImport {
                    default_element: true,
                    uri,
                    span,
                    ..
                } => {
                    // `import schema default element namespace "uri"`.
                    if std::mem::replace(&mut default_element, true) {
                        return err(
                            "XQST0066",
                            *span,
                            "the default element namespace is declared more than once",
                        );
                    }
                    if let Some(last) = self.default_element.last_mut() {
                        last.clone_from(&collapse(uri));
                    }
                    continue;
                }
                PrologDecl::SchemaImport {
                    prefix, uri, span, ..
                } => (prefix.as_ref(), uri, *span),
                PrologDecl::DefaultNamespace { element, uri, span } => {
                    let uri = &collapse(uri);
                    let seen = if *element {
                        &mut default_element
                    } else {
                        &mut default_function
                    };
                    if std::mem::replace(seen, true) {
                        return err(
                            "XQST0066",
                            *span,
                            "the default namespace is declared more than once",
                        );
                    }
                    if uri == ns::XML || uri == ns::XMLNS {
                        return err(
                            "XQST0070",
                            *span,
                            format!("'{uri}' cannot be a default namespace"),
                        );
                    }
                    if *element {
                        if let Some(last) = self.default_element.last_mut() {
                            last.clone_from(uri);
                        }
                    } else {
                        self.default_function.clone_from(uri);
                    }
                    continue;
                }
                _ => continue,
            };
            let uri = &collapse(uri);
            if !valid_uri(uri) {
                return err("XQST0046", span, format!("'{uri}' is not a valid URI"));
            }
            if let PrologDecl::ModuleImport { locations, .. }
            | PrologDecl::SchemaImport { locations, .. } = d
            {
                if let Some(bad) = locations.iter().find(|l| !valid_uri(l)) {
                    return err("XQST0046", span, format!("'{bad}' is not a valid URI"));
                }
            }
            if matches!(
                d,
                PrologDecl::SchemaImport {
                    prefix: Some(_),
                    ..
                }
            ) && uri.is_empty()
            {
                return err(
                    "XQST0057",
                    span,
                    "a schema import with a prefix needs a target namespace",
                );
            }
            let Some(prefix) = prefix else { continue };
            if matches!(d, PrologDecl::Namespace { .. }) || !uri.is_empty() {
                self.check_binding(prefix, uri, span)?;
            }
            // A module may import its own namespace under its own prefix.
            let own = module
                .module_decl
                .as_ref()
                .is_some_and(|m| &m.prefix == prefix && &collapse(&m.uri) == uri);
            if !declared.insert(prefix.clone()) && !own {
                return err(
                    "XQST0033",
                    span,
                    format!("the prefix '{prefix}' is declared more than once"),
                );
            }
            if let Some(frame) = self.ns_frames.last_mut() {
                frame.push((prefix.clone(), uri.clone()));
            }
        }
        Ok(())
    }

    /// The collation `uri` names, as an absolute URI: `uri` itself, or
    /// `uri` resolved against the static base URI. `None` if neither is a
    /// collation the processor knows.
    fn known_collation(&self, uri: &str) -> Option<String> {
        let check = |u: &str| {
            BUILTIN_COLLATIONS.contains(&u)
                || u == UCA_COLLATION
                || u.strip_prefix(UCA_COLLATION)
                    .is_some_and(|rest| rest.starts_with('?'))
                || self.ctx().collations.iter().any(|c| c == u)
        };
        if check(uri) {
            return Some(uri.to_owned());
        }
        let resolved = self.resolve_uri(uri);
        check(&resolved).then_some(resolved)
    }

    /// Resolves a relative URI against the static base URI.
    fn resolve_uri(&self, uri: &str) -> String {
        let has_scheme = uri
            .split_once(':')
            .is_some_and(|(s, _)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()));
        match &self.base_uri {
            Some(base) if !has_scheme => match base.rfind('/') {
                Some(i) => format!("{}{}", &base[..=i], uri),
                None => uri.to_owned(),
            },
            _ => uri.to_owned(),
        }
    }

    /// Prolog setters, decimal formats, options, schema imports and the
    /// context item declaration.
    fn settings(&mut self, module: &mut Module) -> R {
        let mut seen: HashSet<&'static str> = HashSet::new();
        let mut once = |key: &'static str, code: &'static str, span: Span| -> R {
            if seen.insert(key) {
                Ok(())
            } else {
                err(code, span, format!("{key} is declared more than once"))
            }
        };
        let mut outputs: HashSet<String> = HashSet::new();
        let mut schema_imports: HashSet<String> = HashSet::new();
        // A namespace imported twice is an error before either import is
        // looked for.
        let mut seen = HashSet::new();
        for d in &module.prolog {
            if let PrologDecl::SchemaImport { uri, span, .. } = d
                && !seen.insert(collapse(uri))
            {
                return err(
                    "XQST0058",
                    *span,
                    format!("the schema for '{}' is imported twice", collapse(uri)),
                );
            }
        }
        let library = self.library.is_some();
        // The base URI first: collations are resolved against it.
        for d in &module.prolog {
            if let PrologDecl::BaseUri { uri, span } = d {
                once("base-uri", "XQST0032", *span)?;
                self.base_uri = Some(match &self.base_uri {
                    Some(_) => self.resolve_uri(uri),
                    None => uri.clone(),
                });
            }
        }
        for d in &mut module.prolog {
            match d {
                PrologDecl::BoundarySpace { span, .. } => {
                    once("boundary-space", "XQST0068", *span)?;
                }
                PrologDecl::DefaultCollation { uri, span } => {
                    once("default collation", "XQST0038", *span)?;
                    match self.known_collation(uri) {
                        Some(absolute) => *uri = absolute,
                        None => {
                            return err("XQST0038", *span, format!("unknown collation '{uri}'"));
                        }
                    }
                }
                PrologDecl::Construction { span, .. } => {
                    once("construction", "XQST0067", *span)?;
                }
                PrologDecl::OrderingMode { span, .. } => {
                    once("ordering", "XQST0065", *span)?;
                }
                PrologDecl::EmptyOrder { span, .. } => {
                    once("default order empty", "XQST0069", *span)?;
                }
                PrologDecl::CopyNamespaces { span, .. } => {
                    once("copy-namespaces", "XQST0055", *span)?;
                }
                PrologDecl::ContextItem {
                    ty, value, span, ..
                } => {
                    once("context item", "XQST0099", *span)?;
                    if library && value.is_some() {
                        return err(
                            "XQST0113",
                            *span,
                            "a library module cannot give the context item a value",
                        );
                    }
                    if let Some(t) = ty {
                        self.item_type(t)?;
                    }
                }
                PrologDecl::DecimalFormat {
                    name,
                    properties,
                    span,
                } => {
                    let key = match name {
                        Some(n) => Some(self.element_name_for_format(n)?),
                        None => None,
                    };
                    if !self.decimal_formats.insert(key) {
                        return err(
                            "XQST0111",
                            *span,
                            "the decimal format is declared more than once",
                        );
                    }
                    check_decimal_format(properties, *span)?;
                }
                PrologDecl::Option { name, span, .. } => {
                    // XQuery 1.0 has no default namespace for option names:
                    // the name must have a prefix.
                    if self.xquery10 && name.prefix.is_none() && name.uri.is_none() {
                        return err(
                            "XPST0081",
                            name.span,
                            format!("the option name '{}' needs a prefix", name.local),
                        );
                    }
                    let n = self.resolve(name, ns::XQUERY)?;
                    if n.ns == ns::OUTPUT {
                        if library {
                            return err(
                                "XQST0108",
                                *span,
                                "a library module cannot declare output options",
                            );
                        }
                        if !OUTPUT_PARAMETERS.contains(&n.local.as_str()) {
                            return err(
                                "XQST0109",
                                *span,
                                format!("'{}' is not a serialization parameter", n.local),
                            );
                        }
                        if !outputs.insert(n.local.clone()) {
                            return err(
                                "XQST0110",
                                *span,
                                format!("the output option '{}' is declared twice", n.local),
                            );
                        }
                    }
                }
                PrologDecl::SchemaImport {
                    uri,
                    locations,
                    span,
                    ..
                } => {
                    let uri = collapse(uri);
                    if !schema_imports.insert(uri.clone()) {
                        return err(
                            "XQST0058",
                            *span,
                            format!("the schema for '{uri}' is imported twice"),
                        );
                    }
                    match self.g.resolver.schema(&uri, locations) {
                        Ok(Some(schema)) => {
                            if !self.g.schemas.iter().any(|s| Arc::ptr_eq(s, &schema)) {
                                self.g.schemas.push(Arc::clone(&schema));
                            }
                            self.schemas.push(schema);
                        }
                        Ok(None) => {
                            return err(
                                "XQST0059",
                                *span,
                                format!("no schema for '{uri}' was found"),
                            );
                        }
                        Err(SchemaImportError::NotSupported) => {
                            return err("XQST0009", *span, "schema import is not supported");
                        }
                        Err(SchemaImportError::NotFound(why)) => {
                            return err(
                                "XQST0059",
                                *span,
                                format!("no schema for '{uri}' was found: {why}"),
                            );
                        }
                        Err(SchemaImportError::Invalid(e)) => {
                            return err(
                                "XQST0012",
                                *span,
                                format!("the schema for '{uri}' is not valid: {e}"),
                            );
                        }
                    }
                }
                PrologDecl::FtOption { options, .. } => {
                    self.ft_match_options(options)?;
                    // A later declaration overrides an earlier one, group
                    // by group.
                    for o in options.iter() {
                        let group = o.group();
                        if group.is_some() {
                            self.ft_options.retain(|x| x.group() != group);
                        }
                        self.ft_options.push(o.clone());
                    }
                }
                PrologDecl::Revalidation { span, .. } => {
                    once("revalidation", "XUST0003", *span)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn element_name_for_format(&self, name: &mut Name) -> R<ExpandedName> {
        self.plain_name(name)
    }

    fn annotations(&self, annotations: &mut [Annotation], on: Annotated) -> R {
        let mut visibility = 0;
        let mut updating = 0;
        let update = self.ctx().update;
        for a in annotations {
            let n = self.resolve(&mut a.name, ns::XQUERY)?;
            if RESERVED_NAMESPACES.contains(&n.ns.as_str()) {
                return err(
                    "XQST0045",
                    a.name.span,
                    format!("the annotation {n} is in a reserved namespace"),
                );
            }
            if n.ns == ns::XQUERY {
                match n.local.as_str() {
                    // Annotation assertions in function tests may mix them.
                    "public" | "private" if on == Annotated::FunctionTest => {}
                    "public" | "private" => {
                        if on == Annotated::InlineFunction {
                            return err(
                                "XQST0125",
                                a.name.span,
                                "an inline function cannot be %public or %private",
                            );
                        }
                        visibility += 1;
                    }
                    "updating" | "simple" if update => {
                        if on == Annotated::Variable {
                            return err(
                                "XUST0032",
                                a.name.span,
                                format!("a variable cannot be %{}", n.local),
                            );
                        }
                        updating += 1;
                        if updating > 1 {
                            return err(
                                "XUST0033",
                                a.name.span,
                                "more than one %updating or %simple annotation",
                            );
                        }
                    }
                    _ => {
                        return err(
                            "XQST0045",
                            a.name.span,
                            format!("unknown annotation %{}", n.local),
                        );
                    }
                }
            }
        }
        if visibility > 1 {
            let code = match on {
                Annotated::Variable => "XQST0116",
                _ => "XQST0106",
            };
            return err(
                code,
                Span::default(),
                "more than one %public or %private annotation",
            );
        }
        Ok(())
    }

    /// Collects the function and variable declarations of the module.
    fn declarations(&mut self, module: &mut Module) -> R<Exports> {
        let mut exports = Exports::default();
        for d in &mut module.prolog {
            match d {
                PrologDecl::Function {
                    annotations,
                    name,
                    params,
                    span,
                    ..
                } => {
                    self.annotations(annotations, Annotated::Function)?;
                    let n = self.function_name(name)?;
                    if n.ns.is_empty() {
                        return err(
                            "XQST0060",
                            name.span,
                            format!("the function {} has no namespace", n.local),
                        );
                    }
                    if RESERVED_NAMESPACES.contains(&n.ns.as_str()) {
                        let message = if name.prefix.is_none() && n.ns == ns::FN {
                            format!(
                                "the function {} has no prefix, so it is in the namespace \
                                 reserved for built-in functions. A function you declare needs \
                                 a prefix: name it local:{} or give it your own namespace",
                                n.local, n.local
                            )
                        } else {
                            format!(
                                "the function {} is in a namespace reserved for built-in \
                                 functions: name it local:{} or give it your own namespace",
                                readable_function(&n, &written(name)),
                                n.local
                            )
                        };
                        return err("XQST0045", name.span, message);
                    }
                    if self.library.as_ref().is_some_and(|lib| &n.ns != lib) {
                        return err(
                            "XQST0048",
                            name.span,
                            format!("the function {n} is not in the module namespace"),
                        );
                    }
                    let mut seen = HashSet::new();
                    for p in params.iter_mut() {
                        let pn = self.plain_name(&mut p.name)?;
                        if !seen.insert(pn.clone()) {
                            return err(
                                "XQST0039",
                                p.name.span,
                                format!("the parameter ${} is declared twice", pn.local),
                            );
                        }
                        if let Some(t) = &mut p.ty {
                            self.sequence_type(t)?;
                        }
                    }
                    // A simple type of the in-scope schemas has a
                    // constructor function of the same name.
                    if params.len() == 1
                        && matches!(self.type_kind(&n), Some(TypeKind::Atomic | TypeKind::List))
                    {
                        return err(
                            "XQST0034",
                            name.span,
                            format!(
                                "the function {n}#1 has the name of the constructor function of a schema type"
                            ),
                        );
                    }
                    let arities = self.functions.entry(n.clone()).or_default();
                    if arities.contains(&params.len()) {
                        return err(
                            "XQST0034",
                            name.span,
                            format!("the function {n}#{} is declared twice", params.len()),
                        );
                    }
                    arities.push(params.len());
                    if !is_private(annotations) {
                        exports.functions.push((n, params.len(), *span, self.file));
                    }
                }
                PrologDecl::Variable {
                    annotations,
                    name,
                    span,
                    ..
                } => {
                    self.annotations(annotations, Annotated::Variable)?;
                    let n = self.plain_name(name)?;
                    if self.library.as_ref().is_some_and(|lib| &n.ns != lib) {
                        return err(
                            "XQST0048",
                            name.span,
                            format!("the variable ${} is not in the module namespace", n.local),
                        );
                    }
                    if !self.globals.insert(n.clone()) {
                        return err(
                            "XQST0049",
                            name.span,
                            format!("the variable ${} is declared twice", n.local),
                        );
                    }
                    if !is_private(annotations) {
                        exports.variables.push((n, *span, self.file));
                    }
                }
                _ => {}
            }
        }
        Ok(exports)
    }

    fn imports(&mut self, module: &mut Module) -> R {
        let mut imported: HashSet<String> = HashSet::new();
        for d in &module.prolog {
            let PrologDecl::ModuleImport {
                uri,
                locations,
                span,
                ..
            } = d
            else {
                continue;
            };
            let uri = &collapse(uri);
            if uri.is_empty() {
                return err("XQST0088", *span, "a module namespace must not be empty");
            }
            if !imported.insert(uri.clone()) {
                return err(
                    "XQST0047",
                    *span,
                    format!("the module '{uri}' is imported twice"),
                );
            }
            let base = self.base_uri.clone();
            let main = self.library.is_none();
            let exports = load_library(self.g, uri, locations, base.as_deref(), *span)
                .map_err(|e| if main { e.via_import(*span) } else { e })?;
            // In XQuery 1.0, the types and declarations its interface names
            // must be in this module's in-scope schema definitions (dropped
            // in 3.0).
            if self.xquery10
                && let Some(t) = exports.types.iter().find(|t| match t {
                    SchemaName::Type(n) => self.type_kind(n).is_none(),
                    SchemaName::Element(n) => !self.declared(n, true),
                    SchemaName::Attribute(n) => !self.declared(n, false),
                })
            {
                return err(
                    "XQST0036",
                    *span,
                    format!("the module '{uri}' uses {t}, which is not imported here"),
                );
            }
            // A module may import its own namespace; its own declarations
            // are already known.
            for (n, arity, s, _) in exports.functions.into_iter().filter(|f| f.3 != self.file) {
                let arities = self.functions.entry(n.clone()).or_default();
                if arities.contains(&arity) {
                    return err(
                        "XQST0034",
                        s,
                        format!("the function {n}#{arity} is declared twice"),
                    );
                }
                arities.push(arity);
            }
            for (n, s, _) in exports.variables.into_iter().filter(|v| v.2 != self.file) {
                if !self.globals.insert(n.clone()) {
                    return err(
                        "XQST0049",
                        s,
                        format!("the variable ${} is declared twice", n.local),
                    );
                }
            }
        }
        Ok(())
    }

    fn bodies(&mut self, module: &mut Module) -> R {
        let xquery10 = self.xquery10;
        if xquery10 {
            self.undeclared = module
                .prolog
                .iter()
                .filter_map(|d| match d {
                    PrologDecl::Variable { name, .. } => Some(name_of(name)),
                    _ => None,
                })
                .collect();
        }
        for d in &mut module.prolog {
            self.refs.take();
            match d {
                PrologDecl::Variable {
                    name,
                    ty,
                    value,
                    span,
                    ..
                } => {
                    if let Some(t) = ty {
                        self.sequence_type(t)?;
                    }
                    let n = name_of(name);
                    if let Some(v) = value {
                        self.initializing = Some(n.clone());
                        let r = self.expr(v);
                        self.initializing = None;
                        r?;
                    }
                    self.undeclared.remove(&n);
                    if xquery10 {
                        let refs = self.refs.take();
                        self.g
                            .declarations
                            .push((Decl::Variable(n), self.file, refs, *span));
                    }
                }
                PrologDecl::ContextItem { value: Some(v), .. } => self.expr(v)?,
                PrologDecl::Function {
                    name,
                    params,
                    ret,
                    body,
                    span,
                    ..
                } => {
                    if let Some(t) = ret {
                        self.sequence_type(t)?;
                    }
                    if let Some(b) = body {
                        let mark = self.locals.len();
                        for p in params.iter() {
                            self.locals.push(name_of(&p.name));
                        }
                        let r = self.expr(b);
                        self.locals.truncate(mark);
                        r?;
                    }
                    if xquery10 {
                        let decl = Decl::Function(name_of(name), params.len());
                        let refs = self.refs.take();
                        self.g.declarations.push((decl, self.file, refs, *span));
                    }
                }
                _ => {}
            }
        }
        if let Some(body) = &mut module.body {
            self.expr(body)?;
        }
        Ok(())
    }

    // ---- types ----

    fn sequence_type(&mut self, t: &mut SequenceType) -> R {
        match t {
            SequenceType::Empty => Ok(()),
            SequenceType::Item(it, _) => self.item_type(it),
        }
    }

    /// What kind of type `n` names: a built-in type, or a type of the
    /// in-scope schema definitions.
    fn type_kind(&self, n: &ExpandedName) -> Option<TypeKind> {
        if n.ns == ns::XS {
            return xs_type(&n.local);
        }
        let v10 = self.ctx().version < Version::V3_0;
        self.schemas.iter().find_map(|s| {
            let t = s.type_named(&n.ns, &n.local)?;
            Some(match simple_variety(s, t) {
                None => TypeKind::Complex,
                Some(Variety::Atomic) => TypeKind::Atomic,
                // A union of atomic types is a generalized atomic type
                // from version 3.0; version 1.0 had none.
                Some(Variety::AtomicUnion) if !v10 => TypeKind::Atomic,
                Some(_) => TypeKind::List,
            })
        })
    }

    /// Whether a declaration of element `n` (`element`) or attribute `n`
    /// is in the in-scope schema definitions.
    fn declared(&self, n: &ExpandedName, element: bool) -> bool {
        self.schemas.iter().any(|s| {
            if element {
                s.element(&n.ns, &n.local).is_some()
            } else {
                s.attribute(&n.ns, &n.local).is_some()
            }
        })
    }

    fn atomic_type(&self, name: &mut Name) -> R {
        let n = self.element_name(name)?;
        let ok = matches!(
            self.type_kind(&n),
            Some(TypeKind::Atomic | TypeKind::AbstractAtomic)
        );
        if ok {
            Ok(())
        } else {
            err(
                "XPST0051",
                name.span,
                format!(
                    "{} is not a known atomic type{}",
                    written(name),
                    type_suggestion(&n)
                ),
            )
        }
    }

    fn item_type(&mut self, t: &mut ItemType) -> R {
        match t {
            ItemType::Kind(k) => self.kind_test(k),
            ItemType::AnyItem | ItemType::AnyMap | ItemType::AnyArray => Ok(()),
            ItemType::Atomic(n) => self.atomic_type(n),
            ItemType::AnyFunction(annotations) => {
                self.annotations(annotations, Annotated::FunctionTest)
            }
            ItemType::Function {
                annotations,
                params,
                ret,
            } => {
                self.annotations(annotations, Annotated::FunctionTest)?;
                for p in params {
                    self.sequence_type(p)?;
                }
                self.sequence_type(ret)
            }
            ItemType::Map(k, v) => {
                self.atomic_type(k)?;
                self.sequence_type(v)
            }
            ItemType::Array(m) => self.sequence_type(m),
        }
    }

    fn type_name(&self, name: &mut Name) -> R {
        let n = self.element_name(name)?;
        if self.type_kind(&n).is_some() {
            Ok(())
        } else {
            err(
                "XPST0008",
                name.span,
                format!(
                    "{} is not a known type{}",
                    written(name),
                    type_suggestion(&n)
                ),
            )
        }
    }

    fn name_test(&self, test: &mut NameTest, element: bool) -> R {
        match test {
            NameTest::Name(n) => {
                if element {
                    self.element_name(n)?;
                } else {
                    self.plain_name(n)?;
                }
            }
            NameTest::Prefix(p) => {
                let Some(uri) = self.lookup_prefix(p).filter(|u| !u.is_empty()) else {
                    return Err(self.undeclared_prefix(p, Span::default()));
                };
                // Resolved like every other name: `p:*` becomes `Q{uri}*`.
                *test = NameTest::Uri(uri.to_owned());
            }
            NameTest::Any | NameTest::Local(_) | NameTest::Uri(_) => {}
        }
        Ok(())
    }

    fn kind_test(&mut self, k: &mut KindTest) -> R {
        match k {
            KindTest::Document(Some(inner)) => self.kind_test(inner),
            KindTest::Element { name, ty } => {
                if let Some(n) = name {
                    self.name_test(n, true)?;
                }
                if let Some((t, _)) = ty {
                    self.type_name(t)?;
                }
                Ok(())
            }
            KindTest::Attribute { name, ty } => {
                if let Some(n) = name {
                    self.name_test(n, false)?;
                }
                if let Some(t) = ty {
                    self.type_name(t)?;
                }
                Ok(())
            }
            KindTest::SchemaElement(n) => {
                let e = self.element_name(n)?;
                if self.declared(&e, true) {
                    return Ok(());
                }
                err(
                    "XPST0008",
                    n.span,
                    format!("no element declaration for {e} is in scope"),
                )
            }
            KindTest::SchemaAttribute(n) => {
                let e = self.plain_name(n)?;
                if self.declared(&e, false) {
                    return Ok(());
                }
                err(
                    "XPST0008",
                    n.span,
                    format!("no attribute declaration for {e} is in scope"),
                )
            }
            _ => Ok(()),
        }
    }

    fn cast_target(&self, t: &mut SingleType) -> R {
        let n = self.element_name(&mut t.name)?;
        let kind = self.type_kind(&n);
        // Version 1.0 cast only to atomic types, and reported every other
        // simple type as unknown.
        let v10 = self.ctx().version < Version::V3_0;
        match kind {
            Some(TypeKind::Atomic) => Ok(()),
            Some(TypeKind::List) if !v10 => Ok(()),
            Some(TypeKind::List | TypeKind::AnySimple) if v10 => err(
                "XPST0051",
                t.name.span,
                format!("{n} is not an atomic type"),
            ),
            Some(TypeKind::AbstractAtomic | TypeKind::AnySimple) => err(
                "XPST0080",
                t.name.span,
                format!("cannot cast to the abstract type {n}"),
            ),
            Some(TypeKind::Complex | TypeKind::List) | None => err(
                if self.xquery && !v10 {
                    "XQST0052"
                } else {
                    "XPST0051"
                },
                t.name.span,
                format!(
                    "{} is not a known simple type{}",
                    written(&t.name),
                    type_suggestion(&n)
                ),
            ),
        }
    }

    // ---- functions and variables ----

    fn check_function(&self, n: &ExpandedName, shown: &str, arity: usize, span: Span) -> R {
        // The constructor function of a simple type of the in-scope schema
        // definitions.
        if n.ns != ns::XS
            && arity == 1
            && matches!(self.type_kind(n), Some(TypeKind::Atomic | TypeKind::List))
        {
            return Ok(());
        }
        if n.ns == ns::XS {
            let constructor = matches!(xs_type(&n.local), Some(TypeKind::Atomic | TypeKind::List));
            if constructor && arity == 1 {
                return Ok(());
            }
        } else if let Some(arities) = self.functions.get(n) {
            if arities.contains(&arity) {
                if self.xquery10 {
                    self.refs
                        .borrow_mut()
                        .push(Decl::Function(n.clone(), arity));
                }
                return Ok(());
            }
        } else if urdr_xq_functions::lookup(&n.ns, &n.local, self.ctx().version)
            .is_some_and(|f| f.accepts_in(arity, self.ctx().version))
        {
            return Ok(());
        } else if self.ctx().update && crate::update::updating_builtin(n, arity) {
            // `fn:put` (XQuery Update) and Urdr's document functions exist
            // only with the feature.
            return Ok(());
        }
        let mut message = self.no_function(n, shown, arity);
        if n.ns == ns::FT {
            message.push_str(&fulltext_hint(&n.local));
        }
        err("XPST0017", span, message)
    }

    fn check_variable(&self, name: &mut Name) -> R {
        let n = self.plain_name(name)?;
        let local = self.locals.iter().rev().any(|v| *v == n);
        let ok = local
            || (self.globals.contains(&n)
                && self.initializing.as_ref() != Some(&n)
                && !self.undeclared.contains(&n));
        if ok {
            if !local && self.xquery10 {
                self.refs.borrow_mut().push(Decl::Variable(n));
            }
            Ok(())
        } else {
            let mut message = format!("the variable ${} is not declared", written(name));
            let known = self
                .locals
                .iter()
                .chain(self.globals.iter())
                .filter(|v| v.ns == n.ns && n.ns.is_empty())
                .map(|v| v.local.as_str());
            if let Some(v) = suggest::closest(&n.local, known) {
                message.push_str(&format!(". Did you mean ${v}?"));
            } else if self.ctx().stylesheet {
                message.push_str(
                    ". Declare it with xsl:variable or xsl:param before it is used, \
                     or bind it with let or for in the expression",
                );
            } else if self.xquery {
                message.push_str(
                    ". Bind it with let or for, or declare it with declare variable, \
                     before it is used",
                );
            } else {
                message.push_str(
                    ". Bind it with let or for before it is used, or declare it outside \
                     the expression (in XSLT, with xsl:variable or xsl:param)",
                );
            }
            err("XPST0008", name.span, message)
        }
    }

    /// The message of `XPST0017` for a call of `n`, written `shown`, with
    /// `arity` arguments: how many it does take, or that it does not
    /// exist and what was likely meant.
    fn no_function(&self, n: &ExpandedName, shown: &str, arity: usize) -> String {
        let shown = readable_function(n, shown);
        let version = self.ctx().version;
        let builtin = urdr_xq_functions::lookup(&n.ns, &n.local, version);
        let takes = if let Some(f) = builtin {
            Some(arity_phrase(&f.arities_in(version), f.variadic_from()))
        } else {
            self.functions.get(n).map(|a| arity_phrase(a, None))
        };
        if let Some(takes) = takes {
            return format!("{shown}() takes {takes}, not {arity}");
        }
        // Not a function at all: the closest name in its namespace.
        let mut names: Vec<String> = urdr_xq_functions::signatures::FUNCTIONS
            .iter()
            .filter(|f| f.namespace.uri() == n.ns && f.available_in(version))
            .map(|f| f.local.to_owned())
            .collect();
        names.extend(
            self.functions
                .keys()
                .filter(|f| f.ns == n.ns)
                .map(|f| f.local.clone()),
        );
        let prefix = shown.strip_suffix(n.local.as_str()).unwrap_or_default();
        if n.ns == ns::XS {
            let types = crate::types::xs_type_names();
            let guess = suggest::closest(&n.local, types)
                .map(|t| format!(". Did you mean {prefix}{t}?"))
                .unwrap_or_default();
            return format!("there is no type {shown}, so no function {shown}() either{guess}");
        }
        let guess = suggest::closest(&n.local, names.iter().map(String::as_str))
            .map(|f| format!(". Did you mean {prefix}{f}()?"));
        // A function of the query called without its prefix.
        let local = ExpandedName::new(ns::LOCAL, n.local.clone());
        let guess = guess.or_else(|| {
            (n.ns == ns::FN && self.functions.contains_key(&local))
                .then(|| format!(". Did you mean local:{}()?", n.local))
        });
        format!(
            "there is no function {shown}(){}",
            guess.unwrap_or_default()
        )
    }

    fn bind(&mut self, name: &mut Name) -> R<ExpandedName> {
        let n = self.plain_name(name)?;
        self.locals.push(n.clone());
        if let Some(f) = self.flwor_vars.last_mut() {
            f.push(n.clone());
        }
        Ok(n)
    }

    /// Checks the collation of an `order by` or `group by` spec, and
    /// makes a relative URI absolute.
    fn collation(&self, uri: &mut String, span: Span) -> R {
        match self.known_collation(uri) {
            Some(absolute) => {
                *uri = absolute;
                Ok(())
            }
            None => err("XQST0076", span, format!("unknown collation '{uri}'")),
        }
    }

    // ---- expressions ----

    fn exprs(&mut self, es: &mut [Expr]) -> R {
        for e in es {
            self.expr(e)?;
        }
        Ok(())
    }

    fn opt(&mut self, e: &mut Option<Box<Expr>>) -> R {
        match e {
            Some(e) => self.expr(e),
            None => Ok(()),
        }
    }

    fn args(&mut self, args: &mut [Argument]) -> R {
        for a in args {
            if let Argument::Expr(e) = a {
                self.expr(e)?;
            }
        }
        Ok(())
    }

    fn scoped<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let mark = self.locals.len();
        let r = f(self);
        self.locals.truncate(mark);
        r
    }

    /// Analyzes one expression.
    ///
    /// The walk recurses once per nesting level of the query, so this
    /// function only chooses: each kind of expression that does more than
    /// pass the walk on is analyzed by a function of its own, which is
    /// never inlined here. A level then holds on the stack what its own
    /// kind needs and not room for every kind (see
    /// `tests/nesting_stack.rs`).
    fn expr(&mut self, e: &mut Expr) -> R {
        let span = e.span;
        match &mut e.kind {
            ExprKind::Sequence(items) | ExprKind::SquareArray(items) => self.exprs(items),
            ExprKind::Literal(_)
            | ExprKind::ContextItem
            | ExprKind::DirComment(_)
            | ExprKind::DirPi { .. } => Ok(()),
            ExprKind::VarRef(name) => self.check_variable(name),
            ExprKind::FunctionCall { name, args } => self.function_call(name, args),
            ExprKind::NamedFunctionRef { name, arity } => self.named_function_ref(name, arity),
            ExprKind::InlineFunction {
                annotations,
                params,
                ret,
                body,
            } => self.inline_function(annotations, params, ret, body),
            ExprKind::Map(entries) => self.map_entries(entries),
            ExprKind::CurlyArray(body)
            | ExprKind::Ordered(body)
            | ExprKind::Unordered(body)
            | ExprKind::CompDocument(body)
            | ExprKind::CompText(body)
            | ExprKind::CompComment(body) => self.opt(body),
            ExprKind::UnaryLookup(k) => self.key(k),
            ExprKind::Lookup { base, key } => self.lookup(base, key),
            ExprKind::Filter {
                base: first,
                predicate: second,
            }
            | ExprKind::Binary {
                lhs: first,
                rhs: second,
                ..
            }
            | ExprKind::Insert {
                source: first,
                target: second,
                ..
            }
            | ExprKind::Replace {
                target: first,
                replacement: second,
                ..
            }
            | ExprKind::Rename {
                target: first,
                name: second,
            } => self.both(first, second),
            ExprKind::DynamicCall { base, args } => self.dynamic_call(base, args),
            ExprKind::Path { steps, .. } => self.path(steps),
            ExprKind::Unary { expr, .. } | ExprKind::Delete { target: expr, .. } => self.expr(expr),
            ExprKind::Arrow { base, target, args } => self.arrow(base, target, args),
            ExprKind::InstanceOf(x, t) | ExprKind::TreatAs(x, t) => self.typed(x, t),
            ExprKind::CastableAs(x, t) | ExprKind::CastAs(x, t) => self.cast(x, t),
            ExprKind::If {
                cond,
                then,
                otherwise,
            } => self.conditional(cond, then, otherwise),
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
            } => self.typeswitch(operand, cases, default_var, default),
            ExprKind::Quantified {
                bindings,
                satisfies,
                ..
            } => self.quantified(bindings, satisfies),
            ExprKind::Flwor { clauses, ret } => self.flwor_expr(clauses, ret),
            ExprKind::TryCatch { body, catches } => self.try_catch(body, catches),
            ExprKind::FtContains {
                expr,
                selection,
                ignore,
            } => self.ft_contains(expr, selection, ignore),
            ExprKind::Extension { pragmas, body } => self.extension(pragmas, body, span),
            ExprKind::Validate { mode, body } => self.validate(mode, body),
            ExprKind::StringConstructor(parts) => self.string_constructor(parts),
            ExprKind::DirElement {
                name,
                attributes,
                content,
            } => self.dir_element(name, attributes, content),
            ExprKind::CompElement(name, body) => self.computed(name, body, Computed::Element),
            ExprKind::CompAttribute(name, body) => self.computed(name, body, Computed::Attribute),
            ExprKind::CompNamespace(name, body) | ExprKind::CompPi(name, body) => {
                self.computed(name, body, Computed::NcName)
            }
            ExprKind::CopyModify {
                bindings,
                modify,
                ret,
            } => self.copy_modify(bindings, modify, ret),
            ExprKind::TransformWith { base, modify } => self.transform_with(base, modify),
            ExprKind::InvokeUpdating { function, args } => self.invoke_updating(function, args),
        }
    }

    /// Two operands, analyzed in order.
    #[inline(never)]
    fn both(&mut self, first: &mut Expr, second: &mut Expr) -> R {
        self.expr(first)?;
        self.expr(second)
    }

    #[inline(never)]
    fn function_call(&mut self, name: &mut Name, args: &mut [Argument]) -> R {
        let n = self.function_name(name)?;
        self.check_function(&n, &written(name), args.len(), name.span)?;
        self.args(args)
    }

    #[inline(never)]
    fn named_function_ref(&mut self, name: &mut Name, arity: &str) -> R {
        let n = self.function_name(name)?;
        let arity = arity.parse::<usize>().unwrap_or(usize::MAX);
        self.check_function(&n, &written(name), arity, name.span)
    }

    #[inline(never)]
    fn inline_function(
        &mut self,
        annotations: &mut [Annotation],
        params: &mut [Param],
        ret: &mut Option<Box<SequenceType>>,
        body: &mut Option<Box<Expr>>,
    ) -> R {
        self.annotations(annotations, Annotated::InlineFunction)?;
        let mut seen = HashSet::new();
        for p in params.iter_mut() {
            let pn = self.plain_name(&mut p.name)?;
            if !seen.insert(pn.clone()) {
                return err(
                    "XQST0039",
                    p.name.span,
                    format!("the parameter ${} is declared twice", pn.local),
                );
            }
            if let Some(t) = &mut p.ty {
                self.sequence_type(t)?;
            }
        }
        if let Some(t) = ret {
            self.sequence_type(t)?;
        }
        let names: Vec<ExpandedName> = params.iter().map(|p| name_of(&p.name)).collect();
        self.scoped(|a| {
            a.locals.extend(names);
            let saved = std::mem::take(&mut a.flwor_vars);
            let r = a.opt(body);
            a.flwor_vars = saved;
            r
        })
    }

    #[inline(never)]
    fn map_entries(&mut self, entries: &mut [(Expr, Expr)]) -> R {
        for (k, v) in entries {
            self.expr(k)?;
            self.expr(v)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn lookup(&mut self, base: &mut Expr, key: &mut KeySpecifier) -> R {
        self.expr(base)?;
        self.key(key)
    }

    #[inline(never)]
    fn dynamic_call(&mut self, base: &mut Expr, args: &mut [Argument]) -> R {
        self.expr(base)?;
        self.args(args)
    }

    #[inline(never)]
    fn path(&mut self, steps: &mut [Step]) -> R {
        for s in steps {
            match &mut s.kind {
                StepKind::Axis {
                    axis,
                    test,
                    predicates,
                } => {
                    match test {
                        NodeTest::Name(t) => {
                            self.name_test(t, !matches!(axis, Axis::Attribute | Axis::Namespace))?;
                        }
                        NodeTest::Kind(k) => self.kind_test(k)?,
                    }
                    self.exprs(predicates)?;
                }
                StepKind::Expr(e) => self.expr(e)?,
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn arrow(&mut self, base: &mut Expr, target: &mut ArrowTarget, args: &mut [Argument]) -> R {
        self.expr(base)?;
        match target {
            ArrowTarget::Name(name) => {
                let n = self.function_name(name)?;
                self.check_function(&n, &written(name), args.len() + 1, name.span)?;
            }
            ArrowTarget::Expr(e) => self.expr(e)?,
        }
        self.args(args)
    }

    /// `instance of` and `treat as`.
    ///
    /// The type is checked before the operand: when both are in error, the
    /// error of the type names the expression's own problem (which error
    /// is reported is up to the processor).
    #[inline(never)]
    fn typed(&mut self, x: &mut Expr, t: &mut SequenceType) -> R {
        self.sequence_type(t)?;
        self.expr(x)
    }

    /// `cast as` and `castable as`, the type first as in [`Self::typed`].
    #[inline(never)]
    fn cast(&mut self, x: &mut Expr, t: &mut SingleType) -> R {
        self.cast_target(t)?;
        self.expr(x)
    }

    #[inline(never)]
    fn conditional(&mut self, cond: &mut Expr, then: &mut Expr, otherwise: &mut Expr) -> R {
        self.expr(cond)?;
        self.expr(then)?;
        self.expr(otherwise)
    }

    #[inline(never)]
    fn switch(&mut self, operand: &mut Expr, cases: &mut [SwitchCase], default: &mut Expr) -> R {
        self.expr(operand)?;
        for c in cases {
            self.exprs(&mut c.operands)?;
            self.expr(&mut c.ret)?;
        }
        self.expr(default)
    }

    #[inline(never)]
    fn typeswitch(
        &mut self,
        operand: &mut Expr,
        cases: &mut [TypeswitchCase],
        default_var: &mut Option<Name>,
        default: &mut Expr,
    ) -> R {
        self.expr(operand)?;
        for c in cases {
            for t in &mut c.types {
                self.sequence_type(t)?;
            }
            let var = &mut c.var;
            let ret = &mut c.ret;
            self.scoped(|a| {
                if let Some(v) = var {
                    let n = a.plain_name(v)?;
                    a.locals.push(n);
                }
                a.expr(ret)
            })?;
        }
        self.scoped(|a| {
            if let Some(v) = default_var {
                let n = a.plain_name(v)?;
                a.locals.push(n);
            }
            a.expr(default)
        })
    }

    #[inline(never)]
    fn quantified(
        &mut self,
        bindings: &mut [(Name, Option<SequenceType>, Expr)],
        satisfies: &mut Expr,
    ) -> R {
        self.scoped(|a| {
            for (v, t, x) in bindings.iter_mut() {
                if let Some(t) = t {
                    a.sequence_type(t)?;
                }
                a.expr(x)?;
                let n = a.plain_name(v)?;
                a.locals.push(n);
            }
            a.expr(satisfies)
        })
    }

    #[inline(never)]
    fn flwor_expr(&mut self, clauses: &mut [Clause], ret: &mut Expr) -> R {
        self.scoped(|a| {
            a.flwor_vars.push(Vec::new());
            let r = a.flwor(clauses, ret);
            a.flwor_vars.pop();
            r
        })
    }

    #[inline(never)]
    fn try_catch(&mut self, body: &mut Option<Box<Expr>>, catches: &mut [CatchClause]) -> R {
        self.opt(body)?;
        for c in catches {
            for t in &mut c.tests {
                self.name_test(t, false)?;
            }
            let b = &mut c.body;
            self.scoped(|a| {
                for local in [
                    "code",
                    "description",
                    "value",
                    "module",
                    "line-number",
                    "column-number",
                    "additional",
                ] {
                    a.locals.push(ExpandedName::new(ns::ERR, local));
                }
                a.expr(b)
            })?;
        }
        Ok(())
    }

    #[inline(never)]
    fn ft_contains(
        &mut self,
        expr: &mut Expr,
        selection: &mut FtSelection,
        ignore: &mut Option<Box<Expr>>,
    ) -> R {
        self.expr(expr)?;
        self.ft_selection(selection)?;
        self.opt(ignore)?;
        // The module's default match options apply around the
        // whole selection; options written in it override them.
        if !self.ft_options.is_empty() {
            let span = selection.span;
            let inner = std::mem::replace(
                selection,
                FtSelection::new(FtSelectionKind::Or(Vec::new()), span),
            );
            *selection = FtSelection::new(
                FtSelectionKind::WithOptions {
                    selection: Box::new(inner),
                    options: self.ft_options.clone(),
                    weight: None,
                },
                span,
            );
        }
        Ok(())
    }

    #[inline(never)]
    fn extension(&mut self, pragmas: &mut [Pragma], body: &mut Option<Box<Expr>>, span: Span) -> R {
        for p in pragmas.iter_mut() {
            self.plain_name(&mut p.name)?;
        }
        match body {
            Some(b) => self.expr(b),
            None => err(
                "XQST0079",
                span,
                "no pragma is recognized and the extension expression has no body",
            ),
        }
    }

    #[inline(never)]
    fn validate(&mut self, mode: &mut ValidationMode, body: &mut Expr) -> R {
        if let ValidationMode::Type(n) = mode {
            let span = n.span;
            let t = self.element_name(n)?;
            if self.type_kind(&t).is_none() {
                return err(
                    "XQST0104",
                    span,
                    format!("{t} is not a type of the in-scope schema definitions"),
                );
            }
        }
        self.expr(body)
    }

    #[inline(never)]
    fn string_constructor(&mut self, parts: &mut [StringPart]) -> R {
        for p in parts {
            if let StringPart::Interpolation(e) = p {
                self.opt(e)?;
            }
        }
        Ok(())
    }

    /// A computed constructor with a name: the name, then the content.
    #[inline(never)]
    fn computed(&mut self, name: &mut CompName, body: &mut Option<Box<Expr>>, kind: Computed) -> R {
        match name {
            CompName::Name(n) => match kind {
                Computed::Element => {
                    self.element_name(n)?;
                }
                Computed::Attribute => {
                    self.plain_name(n)?;
                }
                // An NCName: there is nothing to resolve.
                Computed::NcName => {
                    n.uri.get_or_insert_with(String::new);
                }
            },
            CompName::Expr(e) => self.expr(e)?,
        }
        self.opt(body)
    }

    #[inline(never)]
    fn copy_modify(
        &mut self,
        bindings: &mut [(Name, Expr)],
        modify: &mut Expr,
        ret: &mut Expr,
    ) -> R {
        self.scoped(|a| {
            // Each copy is in scope in the copies after it, in `modify`
            // and in `return`.
            for (v, x) in bindings.iter_mut() {
                a.expr(x)?;
                let n = a.plain_name(v)?;
                a.locals.push(n);
            }
            a.expr(modify)?;
            a.expr(ret)
        })
    }

    #[inline(never)]
    fn transform_with(&mut self, base: &mut Expr, modify: &mut Option<Box<Expr>>) -> R {
        self.expr(base)?;
        self.opt(modify)
    }

    #[inline(never)]
    fn invoke_updating(&mut self, function: &mut Expr, args: &mut [Expr]) -> R {
        self.expr(function)?;
        self.exprs(args)
    }

    fn key(&mut self, k: &mut KeySpecifier) -> R {
        match k {
            KeySpecifier::Expr(e) => self.expr(e),
            _ => Ok(()),
        }
    }

    /// The clauses of a FLWOR expression, then its `return`. Like
    /// [`Self::expr`] it only chooses, since it recurses for every nested
    /// FLWOR expression.
    fn flwor(&mut self, clauses: &mut [Clause], ret: &mut Expr) -> R {
        for c in clauses {
            match c {
                Clause::For(bindings) => bindings.iter_mut().try_for_each(|b| self.for_binding(b)),
                Clause::Let(bindings) => bindings.iter_mut().try_for_each(|b| self.let_binding(b)),
                Clause::Window(w) => self.window(w),
                Clause::Where(e) => self.expr(e),
                Clause::GroupBy(specs) => specs.iter_mut().try_for_each(|s| self.grouping_spec(s)),
                Clause::OrderBy { specs, .. } => {
                    specs.iter_mut().try_for_each(|s| self.order_spec(s))
                }
                Clause::Count(v) => self.bind(v).map(drop),
                Clause::ForScore { binding, score } => self.for_score(binding, score),
                Clause::LetScore { score, expr } => self.let_score(score, expr),
            }?;
        }
        self.expr(ret)
    }

    #[inline(never)]
    fn for_binding(&mut self, b: &mut ForBinding) -> R {
        if let Some(t) = &mut b.ty {
            self.sequence_type(t)?;
        }
        self.expr(&mut b.expr)?;
        let v = self.bind(&mut b.var)?;
        if let Some(p) = &mut b.position {
            let pn = self.bind(p)?;
            if pn == v {
                return err(
                    "XQST0089",
                    p.span,
                    format!("the positional variable has the same name as ${}", v.local),
                );
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn let_binding(&mut self, b: &mut LetBinding) -> R {
        if let Some(t) = &mut b.ty {
            self.sequence_type(t)?;
        }
        self.expr(&mut b.expr)?;
        self.bind(&mut b.var)?;
        Ok(())
    }

    #[inline(never)]
    fn grouping_spec(&mut self, s: &mut GroupingSpec) -> R {
        if let Some(t) = &mut s.ty {
            self.sequence_type(t)?;
        }
        if let Some(c) = &mut s.collation {
            self.collation(c, s.var.span)?;
        }
        match &mut s.expr {
            Some(e) => {
                self.expr(e)?;
                self.bind(&mut s.var)?;
            }
            None => {
                let n = self.plain_name(&mut s.var)?;
                let bound = self.flwor_vars.last().is_some_and(|f| f.contains(&n));
                if !bound {
                    return err(
                        "XQST0094",
                        s.var.span,
                        format!("${} is not bound by this FLWOR expression", n.local),
                    );
                }
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn order_spec(&mut self, s: &mut OrderSpec) -> R {
        self.expr(&mut s.expr)?;
        if let Some(c) = &mut s.collation {
            self.collation(c, s.expr.span)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn for_score(&mut self, b: &mut ForBinding, score: &mut Name) -> R {
        if let Some(t) = &mut b.ty {
            self.sequence_type(t)?;
        }
        self.expr(&mut b.expr)?;
        let v = self.bind(&mut b.var)?;
        let mut names = vec![v];
        for extra in b.position.iter_mut().chain(std::iter::once(score)) {
            let n = self.bind(extra)?;
            if names.contains(&n) {
                return err(
                    "XQST0089",
                    extra.span,
                    format!("${} is bound twice by one for binding", n.local),
                );
            }
            names.push(n);
        }
        Ok(())
    }

    #[inline(never)]
    fn let_score(&mut self, score: &mut Name, expr: &mut Expr) -> R {
        self.expr(expr)?;
        self.bind(score)?;
        Ok(())
    }

    /// Full-text selections (FT-06): resolves the names in pragmas and
    /// extension options, analyzes the expressions inside and checks
    /// that each set of match options names each option group once
    /// (`FTST0019`).
    fn ft_selection(&mut self, s: &mut FtSelection) -> R {
        let span = s.span;
        match &mut s.kind {
            FtSelectionKind::WithOptions {
                selection, options, ..
            } => {
                self.ft_match_options(options)?;
                self.ft_selection(selection)?;
            }
            FtSelectionKind::Or(ops) | FtSelectionKind::And(ops) => {
                for o in ops {
                    self.ft_selection(o)?;
                }
            }
            FtSelectionKind::MildNot(a, b) => {
                self.ft_selection(a)?;
                self.ft_selection(b)?;
            }
            FtSelectionKind::Not(a) => self.ft_selection(a)?,
            FtSelectionKind::Filtered { selection, .. } => self.ft_selection(selection)?,
            FtSelectionKind::Extension { pragmas, selection } => {
                for p in pragmas.iter_mut() {
                    self.plain_name(&mut p.name)?;
                }
                match selection {
                    Some(sel) => self.ft_selection(sel)?,
                    None => {
                        return err(
                            "XQST0079",
                            span,
                            "no pragma is recognized and the extension selection is empty",
                        );
                    }
                }
            }
            FtSelectionKind::Words { .. } => {}
        }
        // The expressions directly in this node (words, counts, weight,
        // window sizes); nested selections did their own.
        let own: Vec<&mut Expr> = match &mut s.kind {
            FtSelectionKind::Words { value, times, .. } => {
                let mut v: Vec<&mut Expr> = Vec::new();
                if let FtWordsValue::Expr(e) = value {
                    v.push(e);
                }
                if let Some(r) = times {
                    v.extend(range_exprs(r));
                }
                v
            }
            FtSelectionKind::WithOptions { weight, .. } => {
                weight.iter_mut().map(|w| &mut **w).collect()
            }
            FtSelectionKind::Filtered { filters, .. } => {
                let mut v: Vec<&mut Expr> = Vec::new();
                for f in filters {
                    match f {
                        FtPosFilter::Window(e, _) => v.push(e),
                        FtPosFilter::Distance(r, _) => v.extend(range_exprs(r)),
                        _ => {}
                    }
                }
                v
            }
            _ => Vec::new(),
        };
        for e in own {
            self.expr(e)?;
        }
        Ok(())
    }

    /// Checks one set of match options: each group once (`FTST0019`),
    /// and extension option names resolved.
    fn ft_match_options(&mut self, options: &mut [FtMatchOption]) -> R {
        let mut seen: Vec<&'static str> = Vec::new();
        for o in options.iter_mut() {
            if let Some(g) = o.group() {
                if seen.contains(&g) {
                    return err(
                        "FTST0019",
                        Span::default(),
                        format!("the {g} option is given twice in one set of match options"),
                    );
                }
                seen.push(g);
            }
            if let FtMatchOption::Extension { name, .. } = o {
                if name.prefix.is_none() && name.uri.is_none() {
                    return err(
                        "XPST0081",
                        name.span,
                        format!("the option name '{}' needs a prefix", name.local),
                    );
                }
                self.plain_name(name)?;
            }
        }
        Ok(())
    }

    fn window(&mut self, w: &mut WindowClause) -> R {
        if let Some(t) = &mut w.ty {
            self.sequence_type(t)?;
        }
        self.expr(&mut w.expr)?;
        let mut names: Vec<(ExpandedName, Span)> = Vec::new();
        let mut cond_names = |a: &Self, c: &mut WindowCondition| -> R<Vec<ExpandedName>> {
            let mut out = Vec::new();
            for v in [
                &mut c.current,
                &mut c.position,
                &mut c.previous,
                &mut c.next,
            ]
            .into_iter()
            .flatten()
            {
                let n = a.plain_name(v)?;
                if names.iter().any(|(m, _)| *m == n) {
                    return err(
                        "XQST0103",
                        v.span,
                        format!("the window variable ${} is bound twice", n.local),
                    );
                }
                names.push((n.clone(), v.span));
                out.push(n);
            }
            Ok(out)
        };
        let window_var = self.plain_name(&mut w.var)?;
        let start_vars = cond_names(self, &mut w.start)?;
        let end_vars = match &mut w.end {
            Some((_, c)) => cond_names(self, c)?,
            None => Vec::new(),
        };
        if names.iter().any(|(n, _)| *n == window_var) {
            return err(
                "XQST0103",
                w.var.span,
                format!("the window variable ${} is bound twice", window_var.local),
            );
        }
        let mark = self.locals.len();
        self.locals.extend(start_vars.iter().cloned());
        let r = self.expr(&mut w.start.when);
        if r.is_ok() {
            if let Some((_, c)) = &mut w.end {
                self.locals.extend(end_vars.iter().cloned());
                let r2 = self.expr(&mut c.when);
                self.locals.truncate(mark);
                r2?;
            }
        }
        self.locals.truncate(mark);
        r?;
        for n in start_vars.into_iter().chain(end_vars) {
            self.locals.push(n.clone());
            if let Some(f) = self.flwor_vars.last_mut() {
                f.push(n);
            }
        }
        self.bind(&mut w.var)?;
        Ok(())
    }

    fn dir_element(
        &mut self,
        name: &mut Name,
        attributes: &mut [DirAttribute],
        content: &mut [DirContent],
    ) -> R {
        let mut frame: Vec<(String, String)> = Vec::new();
        let mut default: Option<String> = None;
        let mut declared_prefixes: HashSet<String> = HashSet::new();
        let mut default_declared = false;
        for a in attributes.iter() {
            let n = &a.name;
            let is_default = n.prefix.is_none() && n.uri.is_none() && n.local == "xmlns";
            let is_prefixed = n.prefix.as_deref() == Some("xmlns");
            if !is_default && !is_prefixed {
                continue;
            }
            let mut value = String::new();
            for p in &a.value {
                match p {
                    DirAttrPart::Text(t) | DirAttrPart::Ref(t) => value.push_str(t),
                    DirAttrPart::Enclosed(_) => {
                        return err(
                            "XQST0022",
                            n.span,
                            "a namespace declaration attribute must be a literal",
                        );
                    }
                }
            }
            let uri = collapse(&value);
            if is_default {
                if std::mem::replace(&mut default_declared, true) {
                    return err(
                        "XQST0071",
                        n.span,
                        "the default namespace is declared twice",
                    );
                }
                if uri == ns::XML || uri == ns::XMLNS {
                    return err(
                        "XQST0070",
                        n.span,
                        format!("'{uri}' cannot be a default namespace"),
                    );
                }
                default = Some(uri);
            } else {
                let prefix = n.local.clone();
                if !declared_prefixes.insert(prefix.clone()) {
                    return err(
                        "XQST0071",
                        n.span,
                        format!("the prefix '{prefix}' is declared twice"),
                    );
                }
                if prefix == "xmlns" || (prefix == "xml") != (uri == ns::XML) || uri == ns::XMLNS {
                    return err(
                        "XQST0070",
                        n.span,
                        format!("the prefix '{prefix}' cannot be bound to '{uri}'"),
                    );
                }
                if uri.is_empty() && !self.ctx().xml11 {
                    return err(
                        "XQST0085",
                        n.span,
                        format!("the prefix '{prefix}' cannot be undeclared"),
                    );
                }
                frame.push((prefix, uri));
            }
        }
        self.ns_frames.push(frame);
        if let Some(d) = &default {
            self.default_element.push(d.clone());
        }
        let r = self.dir_element_inner(name, attributes, content);
        if default.is_some() {
            self.default_element.pop();
        }
        self.ns_frames.pop();
        r
    }

    fn dir_element_inner(
        &mut self,
        name: &mut Name,
        attributes: &mut [DirAttribute],
        content: &mut [DirContent],
    ) -> R {
        self.element_name(name)?;
        let mut seen: HashSet<ExpandedName> = HashSet::new();
        for a in attributes.iter_mut() {
            let n = &mut a.name;
            if (n.prefix.is_none() && n.uri.is_none() && n.local == "xmlns")
                || n.prefix.as_deref() == Some("xmlns")
            {
                n.uri = Some(ns::XMLNS.into());
                continue;
            }
            let en = self.plain_name(n)?;
            if !seen.insert(en.clone()) {
                return err(
                    "XQST0040",
                    a.name.span,
                    format!("the attribute {en} appears twice"),
                );
            }
            for p in &mut a.value {
                if let DirAttrPart::Enclosed(e) = p {
                    self.opt(e)?;
                }
            }
        }
        for c in content {
            match c {
                DirContent::Enclosed(e) => self.opt(e)?,
                DirContent::Constructor(e) => self.expr(e)?,
                DirContent::Text(_) | DirContent::Ref(_) | DirContent::CData(_) => {}
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Annotated {
    Function,
    Variable,
    InlineFunction,
    FunctionTest,
}

fn is_private(annotations: &[Annotation]) -> bool {
    annotations
        .iter()
        .any(|a| a.name.uri.as_deref() == Some(ns::XQUERY) && a.name.local == "private")
}

/// The expanded name of an already resolved name.
/// A prolog variable or function, for finding circular declarations.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Decl {
    Variable(ExpandedName),
    Function(ExpandedName, usize),
}

/// XQuery 1.0: a variable whose initializer depends on the variable itself,
/// through functions or other variables, is a static error (`XQST0054`).
/// Later versions report the cycle only if the variable is evaluated
/// (`XQDY0054`).
fn circular_declarations(graph: &[DeclRefs]) -> R {
    let edges: HashMap<&Decl, &Vec<Decl>> = graph.iter().map(|(d, _, r, _)| (d, r)).collect();
    for (decl, _, _, span) in graph {
        let Decl::Variable(n) = decl else { continue };
        let mut seen: HashSet<&Decl> = HashSet::new();
        let mut stack: Vec<&Decl> = edges
            .get(decl)
            .map(|r| r.iter().collect())
            .unwrap_or_default();
        while let Some(d) = stack.pop() {
            if d == decl {
                return err(
                    "XQST0054",
                    *span,
                    format!("the variable ${} depends on itself", n.local),
                );
            }
            if seen.insert(d) {
                stack.extend(edges.get(d).into_iter().flat_map(|r| r.iter()));
            }
        }
    }
    Ok(())
}

/// XQuery 1.0: a module that depends on itself through other modules is a
/// static error (`XQST0093`). A module file depends on another when one of
/// its declarations refers to a declaration in the other.
fn circular_modules(graph: &[DeclRefs]) -> R {
    let file_of: HashMap<&Decl, usize> = graph.iter().map(|(d, f, _, _)| (d, *f)).collect();
    let mut edges: HashMap<usize, HashSet<usize>> = HashMap::new();
    for (_, from, refs, _) in graph {
        for to in refs.iter().filter_map(|r| file_of.get(r)) {
            if to != from {
                edges.entry(*from).or_default().insert(*to);
            }
        }
    }
    for (_, file, _, span) in graph {
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack: Vec<usize> = edges.get(file).into_iter().flatten().copied().collect();
        while let Some(f) = stack.pop() {
            if f == *file {
                return err(
                    "XQST0093",
                    *span,
                    "the module depends on itself through the modules it imports",
                );
            }
            if seen.insert(f) {
                stack.extend(edges.get(&f).into_iter().flatten().copied());
            }
        }
    }
    Ok(())
}

fn name_of(name: &Name) -> ExpandedName {
    ExpandedName::new(name.uri.clone().unwrap_or_default(), name.local.clone())
}

/// The variety of a simple type of a schema, as static analysis sees it.
enum Variety {
    Atomic,
    /// A union whose members are all atomic or such unions.
    AtomicUnion,
    /// A list type, or a union with a list member.
    Other,
}

/// The variety of `t` in `schema`, `None` for a complex type.
fn simple_variety(schema: &xsd::Schema, t: xsd::TypeRef) -> Option<Variety> {
    match t {
        xsd::TypeRef::AnyType => None,
        xsd::TypeRef::AnySimpleType => Some(Variety::Other),
        xsd::TypeRef::Builtin(_) => Some(Variety::Atomic),
        xsd::TypeRef::Defined(id) => match &schema.type_def(id).kind {
            xsd::TypeKind::Complex(_) => None,
            xsd::TypeKind::Simple(st) => Some(match &st.variety {
                xsd::Variety::Atomic(_) => Variety::Atomic,
                xsd::Variety::List(_) => Variety::Other,
                xsd::Variety::Union(members) => {
                    // A pure union: no facets, and only atomic members or
                    // pure unions.
                    if !st.has_facets()
                        && members.iter().all(|m| {
                            matches!(
                                simple_variety(schema, *m),
                                Some(Variety::Atomic | Variety::AtomicUnion)
                            )
                        })
                    {
                        Variety::AtomicUnion
                    } else {
                        Variety::Other
                    }
                }
            }),
        },
    }
}

/// Loads, parses and analyzes the library modules for `namespace`.
fn load_library(
    g: &mut Global<'_>,
    namespace: &str,
    locations: &[String],
    base: Option<&str>,
    span: Span,
) -> R<Exports> {
    if let Some(e) = g.modules.get(namespace) {
        return Ok(e.clone());
    }
    let sources = match g.resolver.library(namespace, locations, base) {
        Ok(sources) => sources,
        Err(why) => {
            return err(
                "XQST0059",
                span,
                format!("no module with namespace '{namespace}' was found: {why}"),
            );
        }
    };
    if sources.is_empty() {
        let advice = if locations.is_empty() {
            ". Add at and the module's file to the import, such as at \"file.xqm\""
        } else {
            ". Check that the file named after at exists and declares this module namespace"
        };
        return err(
            "XQST0059",
            span,
            format!("no module with namespace '{namespace}' was found{advice}"),
        );
    }
    g.modules.insert(namespace.to_owned(), Exports::default());
    // All files for the namespace are declared before any is analyzed
    // further, since they may refer to each other.
    let mut modules = Vec::new();
    for src in sources {
        let options = ParseOptions {
            language: Language::XQuery,
            version: g.ctx.version,
            xml11: g.ctx.xml11,
            update: g.ctx.update,
        };
        let module = parse(&src.text, options)
            .map_err(|e| StaticError::from(e).in_source(namespace, &src))?;
        let Some(decl) = &module.module_decl else {
            return err(
                "XQST0059",
                span,
                format!("the module found for '{namespace}' is not a library module"),
            );
        };
        let declared = collapse(&decl.uri);
        if declared.is_empty() {
            return Err(StaticError::new(
                "XQST0088",
                "a module namespace must not be empty",
                decl.span,
            )
            .in_source(namespace, &src));
        }
        if !valid_uri(&declared) {
            return err("XQST0046", span, format!("'{declared}' is not a valid URI"));
        }
        g.files += 1;
        modules.push((module, declared, g.files, src));
    }
    for (module, declared, file, src) in &mut modules {
        let exports = ModuleAnalyzer::new(g, Some(declared.clone()), *file)
            .placed(src)
            .declare(module)
            .map_err(|e| e.in_source(declared, src))?;
        let entry = g.modules.entry(declared.clone()).or_default();
        entry.functions.extend(exports.functions);
        entry.variables.extend(exports.variables);
    }
    for (module, declared, file, src) in &mut modules {
        let mut a = ModuleAnalyzer::new(g, Some(declared.clone()), *file).placed(src);
        a.declare(module).map_err(|e| e.in_source(declared, src))?;
        a.finish(module).map_err(|e| e.in_source(declared, src))?;
    }
    for (module, declared, _, _) in &modules {
        let mut types = Vec::new();
        for d in &module.prolog {
            match d {
                PrologDecl::Function {
                    annotations,
                    params,
                    ret,
                    ..
                } if !is_private(annotations) => {
                    for t in params.iter().filter_map(|p| p.ty.as_ref()).chain(ret) {
                        schema_type_names(t, &mut types);
                    }
                }
                PrologDecl::Variable {
                    annotations,
                    ty: Some(t),
                    ..
                } if !is_private(annotations) => schema_type_names(t, &mut types),
                _ => {}
            }
        }
        g.modules
            .entry(declared.clone())
            .or_default()
            .types
            .extend(types);
    }
    // Errors inside a module are reported before a namespace mismatch.
    if let Some((_, declared, _, _)) = modules.iter().find(|(_, d, _, _)| d != namespace) {
        return err(
            "XQST0059",
            span,
            format!("the module found for '{namespace}' has namespace '{declared}'"),
        );
    }
    for (module, _, _, source) in modules {
        g.libraries.push(module);
        g.sources.push(source);
    }
    Ok(g.modules.get(namespace).cloned().unwrap_or_default())
}

/// The names of schema-defined types (outside the XML Schema namespace)
/// and of the element and attribute declarations that the sequence type
/// `t` uses.
fn schema_type_names(t: &SequenceType, out: &mut Vec<SchemaName>) {
    let SequenceType::Item(item, _) = t else {
        return;
    };
    let mut push = |n: SchemaName| {
        if !matches!(&n, SchemaName::Type(t) if t.ns == ns::XS) {
            out.push(n);
        }
    };
    match item {
        ItemType::Atomic(n) => push(SchemaName::Type(ExpandedName::new(
            n.uri.as_deref().unwrap_or(""),
            &n.local,
        ))),
        ItemType::Kind(k) => kind_type_names(k, &mut push),
        ItemType::Map(_, v) | ItemType::Array(v) => schema_type_names(v, out),
        ItemType::Function { params, ret, .. } => {
            for p in params.iter().chain([&**ret]) {
                schema_type_names(p, out);
            }
        }
        ItemType::AnyItem | ItemType::AnyFunction(_) | ItemType::AnyMap | ItemType::AnyArray => {}
    }
}

fn kind_type_names(k: &KindTest, push: &mut dyn FnMut(SchemaName)) {
    let expanded = |n: &Name| ExpandedName::new(n.uri.as_deref().unwrap_or(""), &n.local);
    match k {
        KindTest::Element {
            ty: Some((n, _)), ..
        }
        | KindTest::Attribute { ty: Some(n), .. } => push(SchemaName::Type(expanded(n))),
        KindTest::SchemaElement(n) => push(SchemaName::Element(expanded(n))),
        KindTest::SchemaAttribute(n) => push(SchemaName::Attribute(expanded(n))),
        KindTest::Document(Some(inner)) => kind_type_names(inner, push),
        _ => {}
    }
}

/// Checks the properties of one decimal-format declaration.
fn check_decimal_format(properties: &[(String, String)], span: Span) -> R {
    let mut seen = HashSet::new();
    let mut values: HashMap<&str, &str> = HashMap::new();
    for (k, v) in properties {
        if !seen.insert(k.as_str()) {
            return err("XQST0114", span, format!("the property {k} is given twice"));
        }
        values.insert(k.as_str(), v.as_str());
    }
    let single = |key: &str, default: char| -> R<char> {
        match values.get(key) {
            None => Ok(default),
            Some(v) => {
                let mut cs = v.chars();
                match (cs.next(), cs.next()) {
                    (Some(c), None) => Ok(c),
                    _ => err(
                        "XQST0097",
                        span,
                        format!("{key} must be a single character, not '{v}'"),
                    ),
                }
            }
        }
    };
    let zero = single("zero-digit", '0')?;
    if !ZERO_DIGITS.contains(&u32::from(zero)) {
        return err(
            "XQST0097",
            span,
            format!("'{zero}' is not a digit with value zero"),
        );
    }
    single("minus-sign", '-')?;
    let mut picture = vec![
        single("decimal-separator", '.')?,
        single("grouping-separator", ',')?,
        single("percent", '%')?,
        single("per-mille", '\u{2030}')?,
        single("digit", '#')?,
        single("pattern-separator", ';')?,
        single("exponent-separator", 'e')?,
    ];
    picture.extend((0..10).filter_map(|i| char::from_u32(u32::from(zero) + i)));
    let mut distinct = HashSet::new();
    for c in picture {
        if !distinct.insert(c) {
            return err(
                "XQST0098",
                span,
                format!("'{c}' is used for more than one decimal-format property"),
            );
        }
    }
    Ok(())
}

/// What to write instead of an unknown full-text function: Urdr's own
/// are `ft:search`, `ft:score`, `ft:snippet` and `ft:locate`. eXist-db's `ft:query`
/// filters one node at a time; `ft:search` takes all the nodes at once.
/// A function's name for a message: as written, but a URI-qualified
/// name of a built-in function with its usual prefix, and a function in
/// the default namespace without one (`concat`, `map:get`).
fn readable_function(n: &ExpandedName, shown: &str) -> String {
    if !shown.starts_with("Q{") {
        return shown.to_owned();
    }
    match urdr_xq_functions::Namespace::from_uri(&n.ns) {
        Some(urdr_xq_functions::Namespace::Fn) => n.local.clone(),
        Some(space) => format!("{}:{}", space.prefix(), n.local),
        None => shown.to_owned(),
    }
}

/// How many arguments a function takes, in words: "1 argument", "1 or 2
/// arguments", "0, 1 or 2 arguments", "at least 2 arguments".
fn arity_phrase(fixed: &[usize], variadic_from: Option<usize>) -> String {
    let mut fixed: Vec<usize> = fixed
        .iter()
        .copied()
        .filter(|&a| variadic_from.is_none_or(|v| a < v))
        .collect();
    fixed.sort_unstable();
    fixed.dedup();
    let list = match fixed.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!(
            "{} or {last}",
            rest.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    match (list.is_empty(), variadic_from) {
        (true, Some(v)) => format!("at least {v} argument{}", plural(v)),
        (false, Some(v)) => format!("{list} or at least {v} arguments"),
        (_, None) if fixed == [1] => "1 argument".to_owned(),
        (_, None) => format!("{list} arguments"),
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// What a misspelt or unprefixed type name likely meant: `integer` is
/// `xs:integer`, `xs:intger` is `xs:integer`. Empty when nothing is close.
fn type_suggestion(n: &ExpandedName) -> String {
    if n.ns != ns::XS && xs_type(&n.local).is_some() {
        return format!(". Did you mean xs:{}?", n.local);
    }
    if n.ns == ns::XS {
        if let Some(t) = suggest::closest(&n.local, crate::types::xs_type_names()) {
            return format!(". Did you mean xs:{t}?");
        }
    }
    String::new()
}

fn fulltext_hint(local: &str) -> String {
    let functions = "Urdr's full-text functions are ft:search($nodes, $query), \
                     ft:score($node), ft:snippet($node, $query) and ft:locate($node, $query)";
    if local == "query" {
        format!(
            ". Urdr has no ft:query: search all the nodes in one call, so instead of \
             //lemma[ft:query(., $q)] write ft:search(//lemma, $q), which returns the \
             matching nodes best first. {functions}"
        )
    } else {
        format!(". {functions}")
    }
}

/// The count expressions of a full-text range.
fn range_exprs(r: &mut FtRange) -> Vec<&mut Expr> {
    match r {
        FtRange::Exactly(e) | FtRange::AtLeast(e) | FtRange::AtMost(e) => vec![&mut **e],
        FtRange::FromTo(a, b) => vec![&mut **a, &mut **b],
    }
}
