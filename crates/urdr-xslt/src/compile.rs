//! Reading a stylesheet: modules, static processing, syntax checks and
//! parsing of every expression (work package X-01).
//!
//! The steps follow the specification:
//!
//! 1. Each module is read into a tree ([`crate::tree`]).
//! 2. Static processing, in document order (section 3.13): shadow
//!    attributes are evaluated, elements whose `use-when` is false are
//!    dropped, static parameters and variables are evaluated, and
//!    `xsl:include` and `xsl:import` bring in their modules, the latter
//!    with lower import precedence.
//! 3. Every XSLT element is checked against the element syntax: where it
//!    may appear, its attributes, their values and its content.
//! 4. Every expression, pattern, sequence type and attribute value
//!    template is parsed and its names resolved.
//!
//! The result, [`Stylesheet`], is the input of the template compiler.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::Sequence;
use urdr_xq_syntax::Span;
use urdr_xq_syntax::ast::{Expr, SequenceType};

use crate::error::{Location, Result, XsltError};
use crate::names::{self, ElementSyntax, Role, STANDARD_ATTRIBUTES, XSLT_NS};
use crate::package::{Component, ComponentKind, PackageLoader, Visibility};
use crate::static_eval::{self, KeptStatics, StaticScope};
use crate::tree::{self, Element, Node, Pos, SourceMap, XName};
use crate::xpath::{
    AvtPart, NameContext, XPathText, parse_avt, resolve_names, resolve_qname, resolve_type_names,
};

/// Reads stylesheet modules by absolute URI.
pub trait ModuleLoader {
    /// The bytes of the module at `uri`.
    ///
    /// # Errors
    /// Why it cannot be read.
    fn load(&self, uri: &str) -> std::result::Result<Vec<u8>, String>;

    /// The schema documents the host knows for the target namespace
    /// `namespace` (empty for no namespace), each with its URI. When
    /// there are any, an `xsl:import-schema` for the namespace imports
    /// them and its `schema-location`, which is a hint, is not read
    /// (XSLT 3.0, section 3.15). None by default.
    fn schema_documents(&self, namespace: &str) -> Vec<(String, Vec<u8>)> {
        let _ = namespace;
        Vec::new()
    }
}

/// Loads `file:` URIs from the local file system.
#[derive(Debug, Clone, Copy, Default)]
pub struct FileLoader;

impl ModuleLoader for FileLoader {
    fn load(&self, uri: &str) -> std::result::Result<Vec<u8>, String> {
        let path = uri
            .strip_prefix("file://")
            .ok_or_else(|| format!("only file: URIs can be read, not {uri}"))?;
        let path = percent_decode(path);
        std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads the external entities and DTD of a stylesheet module through
/// the module loader, so they come from where its modules come from.
struct EntityLoader<'a> {
    loader: &'a dyn ModuleLoader,
}

impl urdr_xml_parse::EntityResolver for EntityLoader<'_> {
    fn resolve(
        &self,
        _public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> std::io::Result<(Box<dyn std::io::Read>, String)> {
        let uri = base
            .and_then(|b| urdr_xml_parse::uri::resolve_reference(system_id, b))
            .unwrap_or_else(|| system_id.to_owned());
        let bytes = self.loader.load(&uri).map_err(std::io::Error::other)?;
        Ok((Box::new(std::io::Cursor::new(bytes)), uri))
    }
}

/// Settings for compiling a stylesheet.
#[derive(Default)]
pub struct CompileOptions<'a> {
    /// Values of static parameters supplied from outside, by
    /// `(namespace, local name)`.
    pub static_params: HashMap<(String, String), Sequence>,
    /// Reads included and imported modules; `None` refuses them.
    pub loader: Option<&'a dyn ModuleLoader>,
    /// Finds the packages `xsl:use-package` names; `None` finds none.
    pub packages: Option<&'a dyn PackageLoader>,
    /// Check that the constructs declared streamable are guaranteed
    /// streamable (section 19.10), as a processor offering the streaming
    /// feature must: `XTSE3430` otherwise. Off, they simply run without
    /// streaming.
    pub streamability: bool,
    /// Read stylesheet modules that declare `version="1.1"` by the XML 1.1
    /// rules (`urdr_xml_parse::ParseOptions::xml11`). Off, every module is
    /// read as XML 1.0.
    pub xml11: bool,
    /// Ignore `disable-output-escaping`, as a processor without the
    /// optional feature does. Off, `xsl:text` and `xsl:value-of` with
    /// `disable-output-escaping="yes"` make text nodes the serializer
    /// writes without escaping (decision `disable-output-escaping`).
    pub ignore_disable_output_escaping: bool,
    /// What static expressions (`use-when`, static variables and
    /// parameters, shadow attributes) get from the host: the processor
    /// that runs `fn:transform` in them, and what stops them.
    pub static_host: crate::static_eval::StaticHost,
}

impl std::fmt::Debug for CompileOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompileOptions")
            .field(
                "static_params",
                &self.static_params.keys().collect::<Vec<_>>(),
            )
            .field("loader", &self.loader.is_some())
            .field("packages", &self.packages.is_some())
            .field("streamability", &self.streamability)
            .field("xml11", &self.xml11)
            .field(
                "ignore_disable_output_escaping",
                &self.ignore_disable_output_escaping,
            )
            .field("static_host", &self.static_host)
            .finish()
    }
}

/// Settings in force for an element: its namespaces and the standard
/// attributes of it and its ancestors (section 3.5).
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// Namespaces and `xpath-default-namespace`, for names in expressions.
    pub names: NameContext,
    /// The effective version, in tenths (`30` for 3.0).
    pub version: u32,
    /// `expand-text`: text nodes are text value templates.
    pub expand_text: bool,
    /// `default-collation`, if set.
    pub default_collation: Option<String>,
    /// `default-mode`; `None` is the unnamed mode.
    pub default_mode: Option<XName>,
    /// `default-validation`.
    pub default_validation: Option<String>,
    /// Namespace URIs excluded from literal result elements.
    pub excluded_namespaces: Vec<String>,
    /// Namespace URIs of extension instructions.
    pub extension_namespaces: Vec<String>,
    /// Base URI of the element.
    pub base_uri: String,
    /// 0 for an element of the stylesheet's own; otherwise the use of a
    /// package the element comes from, as [`Declaration::package`]. What
    /// is local to a package, such as its namespace aliases, goes by it.
    pub package: u32,
}

impl Settings {
    /// Backwards-compatible processing (version below 2.0).
    #[must_use]
    pub fn backwards_compatible(&self) -> bool {
        self.version < 20
    }

    /// Forwards-compatible processing (version above 3.0).
    #[must_use]
    pub fn forwards_compatible(&self) -> bool {
        self.version > 30
    }
}

/// A parsed attribute value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// An XPath expression.
    Expr(Expr),
    /// A pattern, parsed as an expression and checked against the pattern
    /// grammar.
    Pattern(Expr),
    /// An attribute value template.
    Avt(Vec<AvtPart>),
    /// A sequence type.
    Type(SequenceType),
    /// Any other value, as written (whitespace trimmed).
    Text(String),
    /// An expression with a static error in a forwards-compatible region:
    /// the error is raised only if the expression is evaluated (section
    /// 3.10).
    Deferred(XsltError),
}

/// One attribute of an XSLT element.
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    /// Local name.
    pub name: &'static str,
    /// The value.
    pub value: Value,
    /// Where the value is written.
    pub pos: Pos,
}

/// A node of a compiled stylesheet module.
#[derive(Debug, Clone)]
pub enum Instr {
    /// An XSLT element.
    Xsl(XslElement),
    /// A literal result element.
    Literal(LiteralElement),
    /// An element in an extension namespace, or an XSLT element unknown to
    /// a forwards-compatible stylesheet: only its `xsl:fallback` children
    /// run (section 3.8, 3.10).
    Unknown(UnknownElement),
    /// Literal text.
    Text(String, Pos),
    /// A text value template (`expand-text="yes"`).
    TextTemplate(Vec<AvtPart>, Pos),
}

/// An XSLT element.
#[derive(Debug, Clone)]
pub struct XslElement {
    /// Local name, such as `template`.
    pub name: &'static str,
    /// Attributes in no namespace, parsed.
    pub attrs: Vec<Attribute>,
    /// Content.
    pub children: Vec<Instr>,
    /// Where the start tag is.
    pub pos: Pos,
    /// Settings in force.
    pub settings: Arc<Settings>,
}

impl XslElement {
    /// An attribute by local name.
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&Attribute> {
        self.attrs.iter().find(|a| a.name == name)
    }

    /// The text of an attribute that is kept as written.
    #[must_use]
    pub fn text(&self, name: &str) -> Option<&str> {
        match self.attr(name).map(|a| &a.value) {
            Some(Value::Text(t)) => Some(t),
            _ => None,
        }
    }
}

/// A literal result element.
#[derive(Debug, Clone)]
pub struct LiteralElement {
    /// Its name.
    pub name: XName,
    /// Attributes other than those in the XSLT namespace, as attribute
    /// value templates.
    pub attrs: Vec<(XName, Vec<AvtPart>, Pos)>,
    /// `xsl:use-attribute-sets`, `xsl:type`, `xsl:validation`,
    /// `xsl:inherit-namespaces` and the other `xsl:` attributes, as
    /// written.
    pub xsl_attrs: Vec<(String, String)>,
    /// Content.
    pub children: Vec<Instr>,
    /// Where the start tag is.
    pub pos: Pos,
    /// Settings in force.
    pub settings: Arc<Settings>,
}

/// An element that is not run, except for its fallbacks.
#[derive(Debug, Clone)]
pub struct UnknownElement {
    /// Its name.
    pub name: XName,
    /// Its `xsl:fallback` children, compiled.
    pub fallbacks: Vec<Instr>,
    /// Where the start tag is.
    pub pos: Pos,
}

/// A top-level declaration with its import precedence: higher wins.
#[derive(Debug, Clone)]
pub struct Declaration {
    /// The declaration element.
    pub element: XslElement,
    /// Import precedence: modules imported earlier have lower precedence
    /// (section 3.11.3).
    pub precedence: u32,
    /// The lowest import precedence among the modules imported, directly
    /// or through other modules, into this declaration's stylesheet
    /// level; `precedence` itself when the level imports nothing. Those
    /// modules have every precedence from here up to `precedence`, and
    /// `xsl:apply-imports` looks at their template rules only (section
    /// 6.8).
    pub imports_from: u32,
    /// 0 for the stylesheet's own declarations; otherwise the use of a
    /// package (`xsl:use-package`) it comes from, counted from 1.
    pub package: u32,
}

/// A stylesheet read and checked, ready for the template compiler.
#[derive(Debug, Clone, Default)]
pub struct Stylesheet {
    /// The text of every module, for error positions.
    pub sources: SourceMap,
    /// The text of every expression ([`XPathText`]).
    pub xpath: XPathText,
    /// Top-level declarations in import precedence order, lowest first,
    /// and in document order within a precedence.
    pub declarations: Vec<Declaration>,
    /// Values of the static parameters and variables, in the form that
    /// crosses threads: a compiled stylesheet is kept for other requests
    /// ([`crate::StylesheetCache`]), and each run reads them as values of
    /// its own thread.
    pub statics: KeptStatics,
    /// Settings of the principal module's root element.
    pub settings: Arc<Settings>,
    /// Whether the principal module is a package (`xsl:package`).
    pub is_package: bool,
    /// Whether modes must be declared with `xsl:mode` (`declared-modes`
    /// of a package, `yes` by default).
    pub declared_modes: bool,
    /// Where the principal module's root element is.
    pub root_pos: Pos,
    /// The `name` of the principal package (`xsl:package`).
    pub name: Option<String>,
    /// The components of the principal package with their visibility
    /// (section 3.5.3), hidden ones left out.
    pub components: Vec<Component>,
    /// The serialization parameter documents `xsl:output` declarations
    /// name, by absolute URI.
    pub parameter_documents: Vec<(String, Arc<[u8]>)>,
    /// The schema components `xsl:import-schema` declarations import, if
    /// any (section 3.15).
    pub schema: Option<Arc<urdr_xml_validate::xsd::Schema>>,
    /// Whether a module has `input-type-annotations="strip"`: the source
    /// documents lose their type annotations (section 4.4.1).
    pub strip_input_types: bool,
    /// `disable-output-escaping` is ignored
    /// ([`CompileOptions::ignore_disable_output_escaping`]).
    pub ignore_disable_output_escaping: bool,
    /// The `xsl:import-schema` declarations of the packages this one
    /// uses: their schema components join this stylesheet's.
    pub(crate) schema_imports: Vec<crate::schema::SchemaImport>,
    /// Pairs of type names an overriding component and the component it
    /// overrides declare, to be checked once the schema is built
    /// ([`crate::package::SameTypes`]).
    pub(crate) same_types: Vec<crate::package::SameTypes>,
    /// The runs behind the static variables of the principal package
    /// whose values hold function items, so that the stylesheet can call
    /// those functions when it runs (`urdr_xq_exec::KeptRun`, decision
    /// `static-expressions-transform`). They live as long as the compiled
    /// stylesheet and its copies. A used package's static variables are
    /// evaluated again when the stylesheet runs, so its runs end with its
    /// compilation.
    ///
    /// A call into such a run reads with the access of whoever compiled
    /// the stylesheet, and stops by that compilation's stop signal and
    /// limits. That is safe because a stylesheet whose static expressions
    /// ran a transformation is never kept for another request
    /// ([`crate::cache`]): it is compiled again for every run. A cache
    /// that kept one would let a second caller read with the first one's
    /// access.
    pub(crate) kept: Vec<Arc<urdr_xq_exec::KeptRun>>,
}

impl Stylesheet {
    /// The visibility of a component of the principal package, if it has
    /// one by that name.
    #[must_use]
    pub fn visibility(
        &self,
        kind: ComponentKind,
        name: &(String, String),
        arity: usize,
    ) -> Option<Visibility> {
        self.components
            .iter()
            .find(|c| c.id.kind == kind && c.id.name == *name && c.id.arity == arity)
            .map(|c| c.visibility)
    }

    /// The place in the stylesheet a span of an expression comes from.
    #[must_use]
    pub fn location(&self, span: Span) -> Option<Location> {
        self.xpath.pos(span).map(|p| self.sources.location(p))
    }
}

/// Compiles the stylesheet module at `uri`, whose text is `text`. A
/// fragment identifier in `uri` (`doc.xml#style1`) names a stylesheet
/// embedded in the document by its `id` or `xml:id`.
///
/// # Errors
/// The first static error, with its place in the stylesheet; `XTSE0165`
/// when the document has no embedded stylesheet with the fragment's id.
pub fn read_stylesheet(text: &[u8], uri: &str, options: &CompileOptions<'_>) -> Result<Stylesheet> {
    let mut c = Compiler::new(options, Vec::new(), 0);
    c.principal(text, uri)?;
    c.link()?;
    c.schema_imports = crate::schema::highest(std::mem::take(&mut c.schema_imports));
    crate::schema::join(
        &mut c.schema_imports,
        std::mem::take(&mut c.out.schema_imports),
    );
    c.out.schema = crate::schema::build(&c.schema_imports, options.loader)?;
    crate::package::check_same_types(&c.out)?;
    c.out.strip_input_types = c.input_type_annotations.as_deref() == Some("strip");
    // A stylesheet must not keep abstract components (section 3.5.3.3).
    if let Some(a) = c
        .out
        .components
        .iter()
        .find(|c| c.visibility == Visibility::Abstract)
    {
        return Err(err(
            "XTSE3080",
            format!(
                "{} is abstract, so the package cannot run as a stylesheet",
                a.id.name.1
            ),
        )
        .at(Some(c.out.sources.location(c.out.root_pos))));
    }
    crate::analyze::check(&c.out)?;
    if options.streamability {
        crate::streamability::check(&c.out)?;
    }
    c.out.kept.extend(c.kept.drain(..).map(Arc::new));
    c.out.statics = c.statics.kept();
    Ok(c.out)
}

/// Compiles the package that `u` (`xsl:use-package`) names, sharing the
/// source map and expression texts of `out`, the using package.
fn used_package(
    options: &CompileOptions<'_>,
    stack: &[String],
    out: &mut Stylesheet,
    u: &XslElement,
    uses: &mut u32,
) -> Result<Stylesheet> {
    let loc = Some(out.sources.location(u.pos));
    let fail = |code: &str, m: String| err(code, m).at(loc.clone());
    let name = u.text("name").unwrap_or_default().trim().to_owned();
    let range = u.text("package-version").unwrap_or("*").trim().to_owned();
    if !crate::package::valid_range(&range) {
        return Err(fail(
            "XTSE0020",
            format!("'{range}' is not a valid package version range"),
        ));
    }
    if stack.contains(&name) {
        return Err(fail(
            "XTSE3005",
            format!("package {name} depends on itself"),
        ));
    }
    let Some(loader) = options.packages else {
        return Err(fail(
            "XTSE3000",
            format!("packages cannot be found here, so {name} cannot be used"),
        ));
    };
    let Some(version) = crate::package::choose(loader, &name, &range) else {
        return Err(fail(
            "XTSE3000",
            format!("there is no package {name} with a version in '{range}'"),
        ));
    };
    let (uri, text) = loader
        .load(&name, &version)
        .map_err(|m| fail("XTSE3000", m))?;
    let mut inner = stack.to_vec();
    inner.push(name.clone());
    let mut c = Compiler::new(options, inner, *uses);
    c.out.sources = std::mem::take(&mut out.sources);
    c.out.xpath = std::mem::take(&mut out.xpath);
    let r = c.principal(&text, &uri).and_then(|()| {
        if !c.out.is_package {
            return Err(fail("XTSE3000", format!("{uri} is not an xsl:package")));
        }
        c.link()?;
        crate::analyze::check(&c.out)?;
        if options.streamability {
            crate::streamability::check(&c.out)?;
        }
        Ok(())
    });
    out.sources = std::mem::take(&mut c.out.sources);
    out.xpath = std::mem::take(&mut c.out.xpath);
    *uses = c.uses;
    r?;
    // Its own schema imports, then those of the packages it uses.
    let mut imports = crate::schema::highest(std::mem::take(&mut c.schema_imports));
    crate::schema::join(&mut imports, std::mem::take(&mut c.out.schema_imports));
    c.out.schema_imports = imports;
    c.out.statics = c.statics.kept();
    Ok(c.out)
}

/// Whether two values of static variables are the same: atomic values of
/// the same type and lexical form, or the same nodes.
/// Whether the sequence type `as` matches the empty sequence.
fn allows_empty(as_: &str) -> bool {
    let t = as_.trim();
    t.ends_with('?') || t.ends_with('*') || t.starts_with("empty-sequence")
}

fn same_static_value(a: &Sequence, b: &Sequence) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| match (x, y) {
            (urdr_xdm::Item::Atomic(x), urdr_xdm::Item::Atomic(y)) => {
                x.type_annotation() == y.type_annotation()
                    && urdr_xsd_types::to_string(x) == urdr_xsd_types::to_string(y)
            }
            (urdr_xdm::Item::Node(x), urdr_xdm::Item::Node(y)) => x == y,
            _ => false,
        })
}

struct Compiler<'a, 'o> {
    out: Stylesheet,
    options: &'a CompileOptions<'o>,
    /// URIs of the modules being read, to detect cycles.
    loading: Vec<String>,
    /// The next import precedence.
    precedence: u32,
    /// Declarations of the module being read, with its precedence given
    /// when the module is finished (after its imports).
    pending: Vec<XslElement>,
    /// How many imports deep the module being read is.
    imported: u32,
    /// How many imports deep each static variable or parameter in scope
    /// was declared: a module's declaration is not replaced by one in a
    /// module it imports, which has lower import precedence.
    static_depth: HashMap<(String, String), (u32, bool)>,
    /// The `input-type-annotations` a module set to `strip` or
    /// `preserve`; another module setting the other value is XTSE0265.
    input_type_annotations: Option<String>,
    /// The `xsl:import-schema` declarations of the modules finished so
    /// far, each with its module's import precedence.
    schema_imports: Vec<crate::schema::SchemaImport>,
    /// The `xsl:import-schema` declarations of the module being read,
    /// which get its precedence when it is finished, as `pending` does.
    pending_imports: Vec<crate::schema::SchemaImport>,
    /// Names of the packages being compiled, outermost first, to detect
    /// cycles.
    packages: Vec<String>,
    /// Uses of packages so far.
    uses: u32,
    /// The runs behind the static variables whose values hold function
    /// items, which later static expressions call. The compiled
    /// stylesheet takes them over ([`Stylesheet::kept`]).
    kept: Vec<urdr_xq_exec::KeptRun>,
    /// The static variables and parameters declared so far, with the
    /// modules read so far. The compiled stylesheet keeps the values
    /// ([`Stylesheet::statics`]).
    statics: StaticScope,
}

fn err(code: &str, message: impl Into<String>) -> XsltError {
    XsltError::new(code, message)
}

/// `yes`, `no` and their 3.0 synonyms.
fn parse_yes_no(v: &str) -> Option<bool> {
    match v.trim() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// A version attribute in tenths: `2.0` is 20, `3` is 30, `1.1` is 11.
fn parse_version(v: &str) -> Option<u32> {
    let v = v.trim();
    // An xs:decimal: a sign is allowed; a negative version is below 2.0.
    if let Some(rest) = v.strip_prefix('-') {
        return parse_version(rest).map(|_| 0);
    }
    let v = v.strip_prefix('+').unwrap_or(v);
    let (int, frac) = v.split_once('.').unwrap_or((v, ""));
    if int.is_empty() && frac.is_empty() {
        return None;
    }
    if !int.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let i: u32 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let tenth = frac
        .chars()
        .next()
        .map_or(0, |c| c.to_digit(10).unwrap_or(0));
    i.checked_mul(10)?.checked_add(tenth)
}

/// How an attribute's value is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Expr,
    Pattern,
    Avt,
    Type,
    Text,
}

fn attribute_kind(element: &str, attr: &str) -> Kind {
    match (element, attr) {
        (
            _,
            "select" | "test" | "group-by" | "group-adjacent" | "initial-value" | "with-params"
            | "context-item" | "namespace-context" | "for-each-item" | "for-each-source" | "xpath",
        ) => Kind::Expr,
        ("number", "value") | ("map-entry", "key") | ("key", "use") => Kind::Expr,
        (_, "match" | "count" | "from" | "group-starting-with" | "group-ending-with") => {
            Kind::Pattern
        }
        (_, "as") => Kind::Type,
        ("element" | "attribute", "name" | "namespace")
        | ("processing-instruction" | "namespace", "name")
        | (
            "number",
            "format" | "lang" | "letter-value" | "ordinal" | "start-at" | "grouping-separator"
            | "grouping-size",
        )
        | (
            "sort" | "merge-key",
            "lang" | "order" | "collation" | "stable" | "case-order" | "data-type",
        )
        | ("value-of" | "attribute", "separator")
        | ("analyze-string", "regex" | "flags")
        | ("for-each-group", "collation")
        | ("message" | "assert", "terminate" | "error-code")
        | ("source-document", "href")
        | ("evaluate", "base-uri" | "schema-aware") => Kind::Avt,
        // `validation` and `type` are the only attributes of
        // `xsl:result-document` that are not value templates.
        ("result-document", "validation" | "type") => Kind::Text,
        ("result-document", _) => Kind::Avt,
        _ => Kind::Text,
    }
}

/// The lexical form of an attribute read as plain text.
#[derive(Clone, Copy)]
enum TextSyntax {
    Any,
    /// An EQName.
    Name,
    /// A whitespace-separated list of EQNames.
    Names,
    /// A mode name or `#default`, `#unnamed` (and `#current`), or with
    /// `list`, a list of them or `#all` (template rules).
    Mode {
        list: bool,
    },
    /// A single character.
    Char,
    /// Names and wildcards of `xsl:expose` and `xsl:accept`.
    Tokens,
    /// Element name tests of `xsl:strip-space` and `xsl:preserve-space`:
    /// `*`, `prefix:*`, `Q{uri}*`, `*:local` or an EQName.
    NameTests,
}

fn text_syntax(element: &str, attr: &str) -> TextSyntax {
    match (element, attr) {
        (
            "template" | "function" | "variable" | "param" | "with-param" | "key" | "attribute-set"
            | "decimal-format" | "mode" | "accumulator" | "character-map" | "output"
            | "call-template",
            "name",
        ) => TextSyntax::Name,
        (_, "use-attribute-sets" | "use-character-maps") => TextSyntax::Names,
        ("template", "mode") => TextSyntax::Mode { list: true },
        ("apply-templates", "mode") => TextSyntax::Mode { list: false },
        ("expose" | "accept", "names") => TextSyntax::Tokens,
        ("strip-space" | "preserve-space", "elements") => TextSyntax::NameTests,
        (
            "decimal-format",
            "decimal-separator" | "grouping-separator" | "percent" | "per-mille" | "zero-digit"
            | "digit" | "pattern-separator" | "exponent-separator",
        ) => TextSyntax::Char,
        _ => TextSyntax::Any,
    }
}

/// What is wrong with the value of an attribute that is fixed, either as
/// plain text or as an attribute value template without expressions, for
/// the attributes not covered by [`is_boolean`] and [`enumeration`].
fn fixed_value_problem(element: &str, attr: &str, v: &str) -> Option<String> {
    let ok = match (element, attr) {
        ("message" | "assert", "terminate")
        | ("sort" | "merge-key", "stable")
        | (
            "result-document",
            "allow-duplicate-names"
            | "byte-order-mark"
            | "escape-uri-attributes"
            | "include-content-type"
            | "indent"
            | "omit-xml-declaration"
            | "undeclare-prefixes",
        ) => parse_yes_no(v).is_some(),
        ("sort" | "merge-key", "order") => matches!(v, "ascending" | "descending"),
        ("sort" | "merge-key", "case-order") => matches!(v, "upper-first" | "lower-first"),
        // A language tag (`xs:language`), or none.
        ("sort" | "merge-key", "lang") => {
            v.is_empty()
                || v.split('-').enumerate().all(|(i, part)| {
                    (1..=8).contains(&part.len())
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
                })
        }
        ("number", "start-at") => {
            !v.is_empty()
                && v.split_whitespace().all(|n| {
                    let n = n.strip_prefix('-').unwrap_or(n);
                    !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                })
        }
        ("output" | "result-document", "html-version") => {
            let d = v.strip_prefix(['+', '-']).unwrap_or(v);
            !d.is_empty() && d.parse::<f64>().is_ok() && !d.contains(['e', 'E', '+', '-'])
        }
        ("merge-source", "name") => crate::xpath::is_ncname(v),
        _ => true,
    };
    (!ok).then(|| format!("{attr} cannot be '{v}'"))
}

/// Attributes whose value must be `yes` or `no` (or a synonym).
fn is_boolean(element: &str, attr: &str) -> bool {
    matches!(
        attr,
        "copy-namespaces"
            | "inherit-namespaces"
            | "tunnel"
            | "required"
            | "static"
            | "disable-output-escaping"
            | "composite"
            | "streamable"
            | "override"
            | "sort-before-merge"
            | "cache"
            | "warning-on-no-match"
            | "warning-on-multiple-match"
            | "rollback-output"
            | "override-extension-function"
            | "copy-accumulators"
    ) || (element == "output"
        && matches!(
            attr,
            "allow-duplicate-names"
                | "build-tree"
                | "byte-order-mark"
                | "escape-uri-attributes"
                | "include-content-type"
                | "indent"
                | "omit-xml-declaration"
                | "undeclare-prefixes"
        ))
}

/// Allowed values of enumerated attributes.
fn enumeration(element: &str, attr: &str) -> Option<&'static [&'static str]> {
    Some(match (element, attr) {
        ("number", "level") => &["single", "multiple", "any"],
        (_, "validation") => &["strict", "lax", "preserve", "strip"],
        (_, "default-validation") => &["preserve", "strip"],
        (_, "input-type-annotations") => &["preserve", "strip", "unspecified"],
        ("mode", "on-no-match") => &[
            "deep-copy",
            "shallow-copy",
            "deep-skip",
            "shallow-skip",
            "text-only-copy",
            "fail",
        ],
        ("mode", "on-multiple-match") => &["use-last", "fail"],
        ("mode", "typed") => &[
            "yes",
            "no",
            "true",
            "false",
            "1",
            "0",
            "strict",
            "lax",
            "unspecified",
        ],
        ("accumulator-rule", "phase") => &["start", "end"],
        ("function", "new-each-time") => &["yes", "no", "true", "false", "1", "0", "maybe"],
        ("function", "streamability") => &[
            "unclassified",
            "absorbing",
            "inspection",
            "filter",
            "shallow-descent",
            "deep-descent",
            "ascent",
        ],
        ("expose" | "accept", "component") => &[
            "template",
            "function",
            "attribute-set",
            "variable",
            "mode",
            "*",
        ],
        ("expose" | "accept", "visibility") => {
            &["public", "private", "final", "abstract", "hidden"]
        }
        // A mode has no abstract form (section 6.6.1).
        ("mode", "visibility") => &["public", "private", "final"],
        (_, "visibility") => &["public", "private", "final", "abstract"],
        ("context-item" | "global-context-item", "use") => &["required", "optional", "absent"],
        ("output", "standalone") => &["yes", "no", "omit", "true", "false", "1", "0"],
        ("output", "json-node-output-method" | "method") => return None,
        _ => return None,
    })
}

/// Where a child element sits, for content checks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    TopLevel,
    SequenceConstructor,
}

impl<'a, 'o> Compiler<'a, 'o> {
    fn new(options: &'a CompileOptions<'o>, packages: Vec<String>, uses: u32) -> Self {
        let mut c = Compiler {
            out: Stylesheet::default(),
            options,
            loading: Vec::new(),
            precedence: 0,
            pending: Vec::new(),
            imported: 0,
            static_depth: HashMap::new(),
            input_type_annotations: None,
            schema_imports: Vec::new(),
            pending_imports: Vec::new(),
            packages,
            uses,
            kept: Vec::new(),
            statics: StaticScope::default(),
        };
        c.statics.values.clone_from(&options.static_params);
        c.out.ignore_disable_output_escaping = options.ignore_disable_output_escaping;
        c
    }

    /// Joins the packages this one uses to it ([`crate::package::link`]).
    fn link(&mut self) -> Result<()> {
        let options = self.options;
        let mut stack = self.packages.clone();
        stack.extend(self.out.name.clone());
        crate::package::link(
            &mut self.out,
            &mut |out, u, uses| used_package(options, &stack, out, u, uses),
            &mut self.uses,
        )
    }

    fn locate(&self, pos: Pos) -> Option<Location> {
        Some(self.out.sources.location(pos))
    }

    fn at(&self, e: XsltError, pos: Pos) -> XsltError {
        let loc = self.locate(pos);
        e.at(loc)
    }

    /// Turns an expression error with a span into an error with a place.
    fn at_span(&self, (e, span): (XsltError, Span), fallback: Pos) -> XsltError {
        let pos = if span == Span::default() {
            fallback
        } else {
            self.out.xpath.pos(span).unwrap_or(fallback)
        };
        self.at(e, pos)
    }

    fn principal(&mut self, text: &[u8], uri: &str) -> Result<()> {
        // A fragment identifier names a stylesheet embedded in the
        // document by its `id` or `xml:id`.
        let (uri, fragment) = match uri.split_once('#') {
            Some((u, f)) => (u, Some(f)),
            None => (uri, None),
        };
        let file = self.out.sources.add(uri, Arc::from(text));
        self.statics.modules.insert(uri.to_owned(), Arc::from(text));
        let resolver = self.options.loader.map(|loader| EntityLoader { loader });
        let mut root = tree::read_module(
            text,
            file,
            uri,
            resolver
                .as_ref()
                .map(|r| r as &dyn urdr_xml_parse::EntityResolver),
            self.options.xml11,
        )?;
        if let Some(id) = fragment {
            let pos = root.pos;
            root = tree::embedded(root, id).ok_or_else(|| {
                self.at(
                    err(
                        "XTSE0165",
                        format!("{uri} has no embedded stylesheet with the id '{id}'"),
                    ),
                    pos,
                )
            })?;
        }
        let settings = self.root_settings(&mut root)?;
        self.out.settings = Arc::clone(&settings);
        self.out.is_package = root.is_xsl("package");
        if self.out.is_package {
            self.out.name = root.value("name").map(|n| n.trim().to_owned());
            if let Some(v) = root.value("package-version") {
                if !crate::package::valid_version(v) {
                    return Err(self.at(
                        err("XTSE0020", format!("'{v}' is not a valid package version")),
                        root.pos,
                    ));
                }
            }
        }
        self.out.declared_modes = self.out.is_package
            && root.value("declared-modes").and_then(parse_yes_no) != Some(false);
        self.out.root_pos = root.pos;
        self.loading.push(uri.to_owned());
        self.module(root, &settings, true)?;
        self.loading.pop();
        Ok(())
    }

    /// Settings of a module's root element, starting from defaults.
    fn root_settings(&self, root: &mut Element) -> Result<Arc<Settings>> {
        let base = Settings {
            version: 30,
            base_uri: root.base_uri.clone(),
            ..Settings::default()
        };
        let is_xsl_root =
            root.is_xsl("stylesheet") || root.is_xsl("transform") || root.is_xsl("package");
        if root.name.uri == XSLT_NS && !is_xsl_root {
            return Err(self.at(
                err(
                    "XTSE0150",
                    format!(
                        "xsl:{} cannot be the root of a stylesheet module",
                        root.name.local
                    ),
                ),
                root.pos,
            ));
        }
        if is_xsl_root {
            let s = self.settings(root, &base, true)?;
            self.shadow_attributes(root, &s)?;
        }
        let settings = self.settings(root, &base, is_xsl_root)?;
        if is_xsl_root && root.attr("version").is_none() {
            return Err(self.at(
                err(
                    "XTSE0010",
                    format!(
                        "xsl:{} must have a version attribute: add version=\"3.0\"",
                        root.name.local
                    ),
                ),
                root.pos,
            ));
        }
        Ok(settings)
    }

    /// The settings of `e`, from its parent's and its own standard
    /// attributes. `xsl` says whether `e` is an XSLT element (unprefixed
    /// standard attributes) or not (`xsl:`-prefixed ones).
    fn settings(&self, e: &Element, parent: &Settings, xsl: bool) -> Result<Arc<Settings>> {
        let get = |local: &str| {
            e.attrs.iter().find(|a| {
                a.name.local == local
                    && if xsl {
                        a.name.uri.is_empty()
                    } else {
                        a.name.uri == XSLT_NS
                    }
            })
        };
        let names = NameContext {
            namespaces: Arc::clone(&e.namespaces),
            default_element_namespace: parent.names.default_element_namespace.clone(),
        };
        let unchanged = e.declared.is_empty()
            && STANDARD_ATTRIBUTES.iter().all(|a| get(a).is_none())
            && e.base_uri == parent.base_uri;
        if unchanged {
            return Ok(Arc::new(Settings {
                names,
                ..parent.clone()
            }));
        }
        let mut s = Settings {
            names,
            base_uri: e.base_uri.clone(),
            ..parent.clone()
        };
        if let Some(a) = get("version") {
            s.version = parse_version(&a.value).ok_or_else(|| {
                self.at(
                    err("XTSE0110", format!("'{}' is not a valid version", a.value)),
                    a.pos,
                )
            })?;
        }
        if let Some(a) = get("xpath-default-namespace") {
            s.names.default_element_namespace = a.value.trim().to_owned();
        }
        if let Some(a) = get("expand-text") {
            s.expand_text = parse_yes_no(&a.value).ok_or_else(|| {
                self.at(
                    err(
                        "XTSE0020",
                        format!("expand-text must be yes or no, not '{}'", a.value),
                    ),
                    a.pos,
                )
            })?;
        }
        if let Some(a) = get("default-collation") {
            // The first URI that is a known collation is used; XTSE0125 if
            // none is.
            let known = a
                .value
                .split_whitespace()
                .find(|u| is_known_collation(u))
                .map(str::to_owned);
            match known {
                Some(u) => s.default_collation = Some(u),
                None => {
                    return Err(self.at(
                        err(
                            "XTSE0125",
                            format!("none of the collations '{}' is supported", a.value.trim()),
                        ),
                        a.pos,
                    ));
                }
            }
        }
        if let Some(a) = get("default-mode") {
            let v = a.value.trim();
            s.default_mode = if v == "#unnamed" {
                None
            } else {
                Some(resolve_qname(v, &s.names, None).map_err(|e| self.at(e, a.pos))?)
            };
        }
        if let Some(a) = get("default-validation") {
            let v = a.value.trim();
            if v != "preserve" && v != "strip" {
                return Err(self.at(
                    err("XTSE0020", format!("default-validation cannot be '{v}'")),
                    a.pos,
                ));
            }
            s.default_validation = Some(v.to_owned());
        }
        for (local, list) in [
            ("exclude-result-prefixes", &mut s.excluded_namespaces),
            ("extension-element-prefixes", &mut s.extension_namespaces),
        ] {
            if let Some(a) = get(local) {
                for token in a.value.split_whitespace() {
                    if token == "#all" && local == "exclude-result-prefixes" {
                        list.extend(
                            e.namespaces
                                .iter()
                                .filter(|(p, _)| p != "xml")
                                .map(|(_, u)| u.clone()),
                        );
                        continue;
                    }
                    let prefix = if token == "#default" { "" } else { token };
                    match e.namespace(prefix) {
                        // An extension instruction cannot be in a reserved
                        // namespace (section 24.2).
                        Some(u)
                            if local == "extension-element-prefixes"
                                && crate::analyze::RESERVED.contains(&u) =>
                        {
                            // XTSE0800 when an instruction is in it,
                            // else XTSE0085 for the declaration alone.
                            fn uses(e: &Element, uri: &str) -> bool {
                                e.children.iter().any(|c| match c {
                                    Node::Element(c) => c.name.uri == uri || uses(c, uri),
                                    Node::Text(..) => false,
                                })
                            }
                            let code = if uses(e, u) { "XTSE0800" } else { "XTSE0085" };
                            return Err(self.at(
                                err(
                                    code,
                                    format!("the reserved namespace {u} cannot hold extension instructions"),
                                ),
                                a.pos,
                            ));
                        }
                        Some(u) if !u.is_empty() => list.push(u.to_owned()),
                        _ => {
                            let code = match (local, prefix) {
                                ("exclude-result-prefixes", "") => "XTSE0809",
                                ("exclude-result-prefixes", _) => "XTSE0808",
                                _ => "XTSE1430",
                            };
                            return Err(self.at(
                                err(code, format!("prefix '{token}' in {local} is not declared")),
                                a.pos,
                            ));
                        }
                    }
                }
            }
        }
        Ok(Arc::new(s))
    }

    // ---- static processing ----

    /// Evaluates shadow attributes (`_name`) of an XSLT element, in place.
    fn shadow_attributes(&self, e: &mut Element, settings: &Settings) -> Result<()> {
        if !e
            .attrs
            .iter()
            .any(|a| a.name.uri.is_empty() && a.name.local.starts_with('_'))
        {
            return Ok(());
        }
        let mut xpath = XPathText::default();
        let mut i = 0;
        while i < e.attrs.len() {
            let a = &e.attrs[i];
            if !(a.name.uri.is_empty() && a.name.local.starts_with('_') && a.name.local.len() > 1) {
                i += 1;
                continue;
            }
            let pos = a.pos;
            let target = a.name.local[1..].to_owned();
            let parts = parse_avt(&mut xpath, &a.value, pos).map_err(|e| {
                let p = xpath.pos(e.1).unwrap_or(pos);
                self.at(e.0, p)
            })?;
            let mut value = String::new();
            for part in parts {
                match part {
                    AvtPart::Text(t) => value.push_str(&t),
                    AvtPart::Expr(mut expr) => {
                        resolve_names(&mut expr, &settings.names).map_err(|e| self.at(e.0, pos))?;
                        let v = static_eval::evaluate(
                            expr,
                            &settings.names,
                            &self.statics,
                            Some(&settings.base_uri),
                            &self.options.static_host,
                        )
                        .map_err(|e| self.at(e.0, pos))?;
                        value.push_str(&string_join(&v, " "));
                    }
                }
            }
            e.attrs.remove(i);
            e.attrs
                .retain(|a| !(a.name.uri.is_empty() && a.name.local == target));
            e.attrs.push(tree::Attr {
                name: XName {
                    uri: String::new(),
                    local: target,
                    prefix: None,
                },
                value,
                pos,
            });
        }
        Ok(())
    }

    /// Whether an element is kept by its `use-when` (or `xsl:use-when`).
    fn use_when(&self, e: &Element, settings: &Settings, xsl: bool) -> Result<bool> {
        let Some(a) = e.attrs.iter().find(|a| {
            a.name.local == "use-when"
                && if xsl {
                    a.name.uri.is_empty()
                } else {
                    a.name.uri == XSLT_NS
                }
        }) else {
            return Ok(true);
        };
        let mut xpath = XPathText::default();
        let mut expr = xpath
            .expr(&a.value, a.pos)
            .map_err(|e| self.at(e.0, a.pos))?;
        resolve_names(&mut expr, &settings.names).map_err(|e| self.at(e.0, a.pos))?;
        let v = static_eval::evaluate(
            expr,
            &settings.names,
            &self.statics,
            Some(&settings.base_uri),
            &self.options.static_host,
        )
        .map_err(|e| self.at(e.0, a.pos))?;
        static_eval::ebv(&v).map_err(|e| self.at(e, a.pos))
    }

    /// Evaluates a static `xsl:param` or `xsl:variable` and adds it to the
    /// static scope.
    fn static_declaration(&mut self, e: &Element, settings: &Settings) -> Result<()> {
        let name_attr = e.attr("name").ok_or_else(|| {
            self.at(
                err("XTSE0010", format!("xsl:{} must have a name", e.name.local)),
                e.pos,
            )
        })?;
        let name = resolve_qname(&name_attr.value, &settings.names, None)
            .map_err(|err| self.at(err, name_attr.pos))?;
        let key = (name.uri.clone(), name.local.clone());
        // A static variable is not a component, so it is private.
        // (On xsl:param the attribute is not allowed at all, XTSE0090.)
        if let Some(v) = e
            .attr("visibility")
            .filter(|v| e.is_xsl("variable") && v.value.trim() != "private")
        {
            return Err(self.at(
                err(
                    "XTSE0020",
                    format!("a static variable cannot have visibility '{}'", v.value),
                ),
                v.pos,
            ));
        }
        for n in &e.children {
            let content = match n {
                Node::Text(t, _) => !t.trim().is_empty(),
                // Content that use-when switches off does not count.
                Node::Element(c) => self.static_tree(c.clone(), settings)?.is_some(),
            };
            if content {
                let code = if e.attr("select").is_some() {
                    "XTSE0620"
                } else {
                    "XTSE0010"
                };
                return Err(self.at(
                    err(
                        code,
                        format!("a static xsl:{} must not have content", e.name.local),
                    ),
                    e.pos,
                ));
            }
        }
        if e.is_xsl("param")
            && e.value("required").and_then(parse_yes_no) == Some(true)
            && e.attr("select").is_some()
        {
            return Err(self.at(
                err(
                    "XTSE0010",
                    "a required xsl:param cannot have a default value",
                ),
                e.pos,
            ));
        }
        let supplied = e.is_xsl("param") && self.options.static_params.contains_key(&key);
        if supplied {
            return Ok(());
        }
        if e.is_xsl("param") && e.value("required").and_then(parse_yes_no) == Some(true) {
            return Err(self.at(
                err(
                    "XTDE0050",
                    format!(
                        "no value is supplied for the required static parameter ${}",
                        name.local
                    ),
                ),
                e.pos,
            ));
        }
        let value = match e.attr("select") {
            Some(sel) => {
                // A value with an `as` type is converted to it as a
                // function argument is; one that does not match it is
                // `XTDE0050` for a parameter (no value is supplied for
                // it), `XTTE0570` for a variable.
                let text = match e.attr("as") {
                    Some(a) => format!(
                        "function($Q{{{XSLT_NS}}}v as {}) {{ $Q{{{XSLT_NS}}}v }}(({}))",
                        a.value, sel.value
                    ),
                    None => sel.value.clone(),
                };
                let mismatch = if e.is_xsl("param") {
                    "XTDE0050"
                } else {
                    "XTTE0570"
                };
                let typed = |x: XsltError| {
                    if e.attr("as").is_some() && matches!(x.code(), "XPTY0004" | "FORG0001") {
                        err(
                            mismatch,
                            format!("the value of ${} does not match its type", name.local),
                        )
                    } else {
                        x
                    }
                };
                let mut xpath = XPathText::default();
                let mut expr = xpath
                    .expr(&text, sel.pos)
                    .map_err(|x| self.at(x.0, sel.pos))?;
                resolve_names(&mut expr, &settings.names).map_err(|x| self.at(x.0, sel.pos))?;
                let (value, run) = static_eval::evaluate_keeping(
                    expr,
                    &settings.names,
                    &self.statics,
                    Some(&settings.base_uri),
                    &self.options.static_host,
                )
                .map_err(|x| self.at(typed(x.0), sel.pos))?;
                self.kept.extend(run);
                value
            }
            // A parameter whose type the empty sequence does not match
            // is implicitly mandatory (section 9.3).
            None if e.is_xsl("param") && e.attr("as").is_some_and(|a| !allows_empty(&a.value)) => {
                return Err(self.at(
                    err(
                        "XTDE0700",
                        format!(
                            "no value is supplied for the implicitly mandatory static parameter ${}",
                            name.local
                        ),
                    ),
                    e.pos,
                ));
            }
            None if e.attr("as").is_some() => Sequence::empty(),
            None => Sequence::from(vec![urdr_xdm::Item::Atomic(urdr_xdm::AtomicValue::string(
                "",
            ))]),
        };
        let is_param = e.is_xsl("param");
        match self.static_depth.get(&key) {
            Some((depth, _)) if *depth < self.imported => return Ok(()),
            // A declaration where one is already in scope must agree
            // with it unless it has lower import precedence (section 9.7).
            Some((_, was_param))
                if *was_param != is_param
                    || self
                        .statics
                        .values
                        .get(&key)
                        .is_some_and(|old| !same_static_value(old, &value)) =>
            {
                return Err(self.at(
                    err(
                        "XTSE3450",
                        format!(
                            "the static variable ${} is declared again differently",
                            name.local
                        ),
                    ),
                    e.pos,
                ));
            }
            _ => {}
        }
        self.static_depth
            .insert(key.clone(), (self.imported, is_param));
        self.statics.values.insert(key, value);
        Ok(())
    }

    /// Applies static processing to `e`'s subtree below the top level:
    /// shadow attributes and `use-when`. Returns `None` if `e` is dropped.
    fn static_tree(
        &self,
        mut e: Element,
        parent: &Settings,
    ) -> Result<Option<(Element, Arc<Settings>)>> {
        let xsl = e.name.uri == XSLT_NS;
        if xsl {
            let s = self.settings(&e, parent, true)?;
            self.shadow_attributes(&mut e, &s)?;
        }
        let settings = self.settings(&e, parent, xsl)?;
        let keep = match self.use_when(&e, &settings, xsl) {
            // An element unknown to a forwards-compatible stylesheet is
            // ignored or replaced by its fallback, so an error in its
            // use-when does not matter (section 3.10).
            Err(_)
                if xsl
                    && names::element(&e.name.local).is_none()
                    && settings.forwards_compatible() =>
            {
                true
            }
            other => other?,
        };
        if !keep {
            return Ok(None);
        }
        Ok(Some((e, settings)))
    }

    // ---- modules ----

    fn load(
        &mut self,
        href: &str,
        base: &str,
        pos: Pos,
        import: bool,
    ) -> Result<(Element, String)> {
        let uri =
            urdr_xml_parse::uri::resolve_reference(href, base).unwrap_or_else(|| href.to_owned());
        if self.loading.contains(&uri) {
            let (code, verb) = if import {
                ("XTSE0210", "imports")
            } else {
                ("XTSE0180", "includes")
            };
            return Err(self.at(
                err(code, format!("the stylesheet module {uri} {verb} itself")),
                pos,
            ));
        }
        let Some(loader) = self.options.loader else {
            return Err(self.at(
                err(
                    "XTSE0165",
                    format!("stylesheet modules cannot be loaded here: {uri}"),
                ),
                pos,
            ));
        };
        // A fragment identifier names a stylesheet embedded in the
        // document by its `id` or `xml:id`, as for the principal module.
        let (document, fragment) = match uri.split_once('#') {
            Some((d, f)) => (d, Some(f)),
            None => (uri.as_str(), None),
        };
        let text = loader
            .load(document)
            .map_err(|m| self.at(err("XTSE0165", m), pos))?;
        let file = self.out.sources.add(document, Arc::from(text.as_slice()));
        self.statics
            .modules
            .insert(document.to_owned(), Arc::from(text.as_slice()));
        let resolver = EntityLoader { loader };
        let mut root =
            tree::read_module(&text, file, document, Some(&resolver), self.options.xml11)
                .map_err(|e| self.at(e, pos))?;
        if let Some(id) = fragment {
            root = tree::embedded(root, id).ok_or_else(|| {
                self.at(
                    err(
                        "XTSE0165",
                        format!("{document} has no embedded stylesheet with the id '{id}'"),
                    ),
                    pos,
                )
            })?;
        }
        Ok((root, uri))
    }

    /// Reads the top level of a module. `principal` is true for the
    /// principal module of the stylesheet; an included or imported
    /// module's declarations join those of the module that refers to it.
    fn module(
        &mut self,
        mut root: Element,
        settings: &Arc<Settings>,
        principal: bool,
    ) -> Result<()> {
        // Every module read from here until this one is finished is
        // imported into it, and takes the precedences from this one on.
        let imports_from = self.precedence;
        // A module whose outermost element has a false `use-when` is
        // excluded as a whole: it is read as a module without children.
        if root.name.uri == XSLT_NS && !self.use_when(&root, settings, true)? {
            root.children.clear();
        }
        if root.name.uri == XSLT_NS
            && let Some(a) = root
                .attrs
                .iter()
                .find(|a| a.name.uri.is_empty() && a.name.local == "input-type-annotations")
        {
            let v = a.value.trim();
            if v == "strip" || v == "preserve" {
                match &self.input_type_annotations {
                    Some(seen) if seen != v => {
                        return Err(self.at(
                            err(
                                "XTSE0265",
                                format!(
                                    "one stylesheet module has input-type-annotations=\"{seen}\" and another \"{v}\""
                                ),
                            ),
                            a.pos,
                        ));
                    }
                    _ => self.input_type_annotations = Some(v.to_owned()),
                }
            }
        }
        // A simplified stylesheet: a literal result element as root
        // (section 3.9).
        if root.name.uri != XSLT_NS {
            if root
                .attrs
                .iter()
                .all(|a| !(a.name.uri == XSLT_NS && a.name.local == "version"))
            {
                return Err(self.at(
                    err(
                        "XTSE0150",
                        "a simplified stylesheet's root element must have an xsl:version attribute",
                    ),
                    root.pos,
                ));
            }
            let pos = root.pos;
            let body = self.instr_children(&[Node::Element(root)], settings, pos, "template")?;
            let template = XslElement {
                name: "template",
                attrs: vec![Attribute {
                    name: "match",
                    value: Value::Pattern(self.parse_pattern("/", pos, settings)?),
                    pos,
                }],
                children: body,
                pos,
                settings: Arc::clone(settings),
            };
            self.pending.push(template);
            self.finish_module(imports_from);
            return Ok(());
        }
        self.check_attributes(&root, names::element(&root.name.local), settings)?;
        let in_package = root.is_xsl("package");
        let saved = std::mem::take(&mut self.pending);
        let saved_imports = std::mem::take(&mut self.pending_imports);
        for child in root.children {
            let el = match child {
                Node::Text(t, pos) => {
                    if t.trim().is_empty() {
                        continue;
                    }
                    return Err(self.at(
                        err(
                            "XTSE0120",
                            "text is not allowed at the top level of a stylesheet",
                        ),
                        pos,
                    ));
                }
                Node::Element(el) => el,
            };
            if el.name.uri != XSLT_NS {
                // An element its `xsl:use-when` switches off is not there,
                // so it is no error that it has no namespace (XSLT 3.0,
                // section 3.13.1).
                let conditional = el
                    .attrs
                    .iter()
                    .any(|a| a.name.local == "use-when" && a.name.uri == XSLT_NS);
                if el.name.uri.is_empty()
                    && !(conditional && {
                        let own = self.settings(&el, settings, false)?;
                        !self.use_when(&el, &own, false)?
                    })
                {
                    return Err(self.at(
                        err(
                            "XTSE0130",
                            format!(
                                "a top-level element <{}> must be in a namespace",
                                el.name.local
                            ),
                        ),
                        el.pos,
                    ));
                }
                // User-defined data elements are ignored.
                continue;
            }
            let Some((el, child_settings)) = self.static_tree(el, settings)? else {
                continue;
            };
            let local = el.name.local.clone();
            match local.as_str() {
                "import" => {
                    // XSLT 3.0 lets xsl:import appear anywhere among the
                    // declarations (XTSE0200 is gone).
                    self.check_attributes(&el, names::element("import"), &child_settings)?;
                    self.check_empty(&el)?;
                    let href = el.value("href").unwrap_or_default().trim().to_owned();
                    let (mut sub, uri) = self.load(&href, &el.base_uri, el.pos, true)?;
                    if !(sub.is_xsl("stylesheet") || sub.is_xsl("transform"))
                        && sub.name.uri == XSLT_NS
                    {
                        return Err(self.at(
                            err("XTSE0165", format!("{uri} is not a stylesheet module")),
                            el.pos,
                        ));
                    }
                    // An imported module gets lower precedence: its
                    // declarations are finished before this module's.
                    let outer = std::mem::take(&mut self.pending);
                    let outer_imports = std::mem::take(&mut self.pending_imports);
                    let sub_settings = self.root_settings(&mut sub)?;
                    self.loading.push(uri);
                    self.imported += 1;
                    let r = self.module(sub, &sub_settings, false);
                    self.imported -= 1;
                    r?;
                    self.loading.pop();
                    self.pending = outer;
                    self.pending_imports = outer_imports;
                }
                "include" => {
                    self.check_attributes(&el, names::element("include"), &child_settings)?;
                    self.check_empty(&el)?;
                    let href = el.value("href").unwrap_or_default().trim().to_owned();
                    let (mut sub, uri) = self.load(&href, &el.base_uri, el.pos, false)?;
                    if sub.name.uri == XSLT_NS
                        && !(sub.is_xsl("stylesheet") || sub.is_xsl("transform"))
                    {
                        return Err(self.at(
                            err("XTSE0165", format!("{uri} is not a stylesheet module")),
                            el.pos,
                        ));
                    }
                    let sub_settings = self.root_settings(&mut sub)?;
                    self.loading.push(uri);
                    self.module_included(sub, &sub_settings)?;
                    self.loading.pop();
                }
                "expose" if !in_package => {
                    return Err(self.at(
                        err("XTSE0010", "xsl:expose can only be a child of xsl:package"),
                        el.pos,
                    ));
                }
                "use-package" if self.imported > 0 => {
                    return Err(self.at(
                        err(
                            "XTSE3008",
                            "xsl:use-package cannot be in a module that is imported",
                        ),
                        el.pos,
                    ));
                }
                _ => {
                    self.top_level(el, &child_settings)?;
                }
            }
        }
        if principal {
            self.finish_module(imports_from);
            debug_assert!(saved.is_empty());
        } else {
            // This module (imported) is finished: its declarations get the
            // next precedence.
            self.finish_module(imports_from);
            self.pending = saved;
            self.pending_imports = saved_imports;
        }
        Ok(())
    }

    /// An included module: its declarations join the including module's
    /// precedence; its own imports still get lower precedence.
    fn module_included(&mut self, root: Element, settings: &Arc<Settings>) -> Result<()> {
        let outer = std::mem::take(&mut self.pending);
        let outer_imports = std::mem::take(&mut self.pending_imports);
        // Reading the module finishes it with a precedence of its own;
        // instead, move its declarations back to the including module.
        let before = self.out.declarations.len();
        let before_imports = self.schema_imports.len();
        self.module(root, settings, false)?;
        // `module` pushed this module's own declarations last, with the
        // highest precedence so far; give them back to the includer.
        let own_precedence = self.precedence - 1;
        let mut own = Vec::new();
        let mut i = before;
        while i < self.out.declarations.len() {
            if self.out.declarations[i].precedence == own_precedence {
                own.push(self.out.declarations.remove(i).element);
            } else {
                i += 1;
            }
        }
        let mut own_imports = Vec::new();
        let mut i = before_imports;
        while i < self.schema_imports.len() {
            if self.schema_imports[i].precedence == own_precedence {
                own_imports.push(self.schema_imports.remove(i));
            } else {
                i += 1;
            }
        }
        self.precedence -= 1;
        self.pending = outer;
        self.pending.extend(own);
        self.pending_imports = outer_imports;
        self.pending_imports.extend(own_imports);
        Ok(())
    }

    fn finish_module(&mut self, imports_from: u32) {
        let precedence = self.precedence;
        self.precedence += 1;
        for mut import in std::mem::take(&mut self.pending_imports) {
            import.precedence = precedence;
            self.schema_imports.push(import);
        }
        for element in std::mem::take(&mut self.pending) {
            self.out.declarations.push(Declaration {
                element,
                precedence,
                imports_from,
                package: 0,
            });
        }
    }

    /// Checks that an element required to be empty has no content. The
    /// tree keeps whitespace only where `xml:space="preserve"` is in
    /// scope, and that whitespace is content, except in `xsl:mode`,
    /// whose whitespace is always stripped (section 4.3).
    fn check_empty(&self, e: &Element) -> Result<()> {
        let xml_space = |t: &str| t.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
        if let Some(n) = e
            .children
            .iter()
            .find(|n| !matches!(n, Node::Text(t, _) if xml_space(t) && e.is_xsl("mode")))
        {
            let pos = match n {
                Node::Element(c) => c.pos,
                Node::Text(_, p) => *p,
            };
            return Err(self.at(
                err("XTSE0260", format!("xsl:{} must be empty", e.name.local)),
                pos,
            ));
        }
        Ok(())
    }

    /// A top-level declaration other than import and include.
    fn top_level(&mut self, el: Element, settings: &Arc<Settings>) -> Result<()> {
        let local = el.name.local.clone();
        let syntax = names::element(&local);
        let is_declaration = syntax.is_some_and(|s| s.role == Role::Declaration);
        if !is_declaration {
            if settings.forwards_compatible() {
                // Top-level elements that are not declarations are ignored
                // in forwards-compatible mode (section 3.10).
                return Ok(());
            }
            return Err(self.at(err("XTSE0010", top_level_message(&local)), el.pos));
        }
        if local == "import-schema" {
            let import = crate::schema::SchemaImport::read(&el).map_err(|e| self.at(e, el.pos))?;
            self.pending_imports.push(import);
            return Ok(());
        }
        if matches!(local.as_str(), "param" | "variable")
            && el.value("static").and_then(parse_yes_no) == Some(true)
        {
            self.static_declaration(&el, settings)?;
        }
        let compiled = self.xsl_element(el, settings, Place::TopLevel)?;
        if let Some(x) = compiled {
            self.pending.push(x);
        }
        Ok(())
    }

    // ---- elements ----

    fn check_attributes(
        &self,
        e: &Element,
        syntax: Option<&ElementSyntax>,
        settings: &Settings,
    ) -> Result<()> {
        let Some(syntax) = syntax else { return Ok(()) };
        // `type` and `validation` together (section 25.4).
        let both = |uri: &str| {
            let has = |l: &str| {
                e.attrs
                    .iter()
                    .any(|a| a.name.uri == uri && a.name.local == l)
            };
            has("type") && has("validation")
        };
        if both("") || both(XSLT_NS) {
            return Err(self.at(
                err(
                    "XTSE1505",
                    format!("xsl:{} cannot have both type and validation", syntax.name),
                ),
                e.pos,
            ));
        }
        for a in &e.attrs {
            if a.name.uri == XSLT_NS {
                return Err(self.at(
                    err(
                        "XTSE0090",
                        format!(
                            "xsl:{} cannot have the attribute {}",
                            syntax.name,
                            a.name.lexical()
                        ),
                    ),
                    a.pos,
                ));
            }
            if !a.name.uri.is_empty() {
                continue;
            }
            let n = a.name.local.as_str();
            let known = syntax.required.contains(&n)
                || syntax.optional.contains(&n)
                || STANDARD_ATTRIBUTES.contains(&n)
                || (syntax.name == "output" && n.contains(':'));
            if !known && !settings.forwards_compatible() {
                return Err(self.at(
                    err(
                        "XTSE0090",
                        format!(
                            "xsl:{} cannot have the attribute {n}{}",
                            syntax.name,
                            urdr_xq_syntax::suggest::closest(
                                n,
                                syntax.required.iter().chain(syntax.optional).copied()
                            )
                            .map(|a| format!(". Did you mean {a}?"))
                            .unwrap_or_default()
                        ),
                    ),
                    a.pos,
                ));
            }
        }
        for r in syntax.required {
            if e.attr(r).is_none() {
                return Err(self.at(
                    err(
                        "XTSE0010",
                        format!("xsl:{} must have the attribute {r}", syntax.name),
                    ),
                    e.pos,
                ));
            }
        }
        Ok(())
    }

    fn parse_pattern(&mut self, value: &str, pos: Pos, settings: &Settings) -> Result<Expr> {
        let mut e = self.out.xpath.expr(value, pos).map_err(|(e, span)| {
            // A pattern that is not even an expression is not a pattern.
            let e = if e.code() == "XPST0003" {
                XsltError::new("XTSE0340", e.message().to_owned())
            } else {
                e
            };
            self.at_span((e, span), pos)
        })?;
        self.out.xpath.named(&settings.names);
        resolve_names(&mut e, &settings.names).map_err(|x| self.at_span(x, pos))?;
        crate::pattern::check(&e, value).map_err(|x| self.at_span(x, pos))?;
        // current-group(), current-grouping-key(), current-merge-group()
        // and current-merge-key() have no value in a pattern. An
        // unprefixed function name is in the default function namespace.
        let mut probe = e.clone();
        crate::xpath::walk_exprs(&mut probe, &mut |x| match &x.kind {
            urdr_xq_syntax::ast::ExprKind::FunctionCall { name, args }
                if name.uri.as_deref() == Some(crate::names::FN_NS)
                    || name.uri.is_none() && name.prefix.is_none() =>
            {
                let code = match (name.local.as_str(), args.len()) {
                    ("current-group", 0) => "XTSE1060",
                    ("current-grouping-key", 0) => "XTSE1070",
                    ("current-merge-group", 0 | 1) => "XTSE3470",
                    ("current-merge-key", 0) => "XTSE3500",
                    _ => return Ok(()),
                };
                Err((
                    XsltError::new(
                        code,
                        format!("{}() cannot be used in a pattern", name.local),
                    ),
                    x.span,
                ))
            }
            _ => Ok(()),
        })
        .map_err(|x| self.at_span(x, pos))?;
        self_document_steps(&mut e, &self.out.xpath);
        Ok(e)
    }

    fn parse_value(
        &mut self,
        element: &str,
        a: &tree::Attr,
        settings: &Settings,
    ) -> Result<Option<Attribute>> {
        let Some(name) = names::element(element)
            .and_then(|s| {
                s.required
                    .iter()
                    .chain(s.optional)
                    .find(|n| **n == a.name.local)
            })
            .copied()
            .or_else(|| {
                STANDARD_ATTRIBUTES
                    .iter()
                    .find(|n| **n == a.name.local)
                    .copied()
            })
        else {
            // Unknown attributes of a forwards-compatible element.
            return Ok(None);
        };
        let pos = a.pos;
        let kind = attribute_kind(element, name);
        if is_boolean(element, name) && kind == Kind::Text && parse_yes_no(&a.value).is_none() {
            return Err(self.at(
                err(
                    "XTSE0020",
                    format!("{name} must be yes or no, not '{}'", a.value.trim()),
                ),
                pos,
            ));
        }
        if let Some(allowed) = enumeration(element, name)
            && kind == Kind::Text
            && !allowed.contains(&a.value.trim())
        {
            return Err(self.at(
                err("XTSE0020", format!("{name} cannot be '{}'", a.value.trim())),
                pos,
            ));
        }
        if kind == Kind::Avt
            && !a.value.contains(['{', '}'])
            && let Some(problem) = fixed_value_problem(element, name, a.value.trim())
        {
            // A fixed attribute value template can be checked now.
            return Err(self.at(err("XTSE0020", problem), pos));
        }
        if kind == Kind::Text
            && let Some(problem) = fixed_value_problem(element, name, a.value.trim())
        {
            return Err(self.at(err("XTSE0020", problem), pos));
        }
        let value = match self.attribute_value(kind, element, name, a, settings) {
            Err(e) if settings.forwards_compatible() && matches!(kind, Kind::Expr | Kind::Avt) => {
                Value::Deferred(e)
            }
            other => other?,
        };
        Ok(Some(Attribute { name, value, pos }))
    }

    fn attribute_value(
        &mut self,
        kind: Kind,
        element: &str,
        name: &str,
        a: &tree::Attr,
        settings: &Settings,
    ) -> Result<Value> {
        let pos = a.pos;
        Ok(match kind {
            Kind::Expr => {
                let mut e = self
                    .out
                    .xpath
                    .expr(&a.value, pos)
                    .map_err(|x| self.at_span(x, pos))?;
                self.out.xpath.named(&settings.names);
                resolve_names(&mut e, &settings.names).map_err(|x| self.at_span(x, pos))?;
                Value::Expr(e)
            }
            Kind::Pattern => Value::Pattern(self.parse_pattern(&a.value, pos, settings)?),
            Kind::Type => {
                let mut t = self
                    .out
                    .xpath
                    .sequence_type(&a.value, pos)
                    .map_err(|x| self.at_span(x, pos))?;
                resolve_type_names(&mut t, &settings.names, Span::default())
                    .map_err(|x| self.at_span(x, pos))?;
                Value::Type(t)
            }
            Kind::Avt => {
                let parts = self.avt(&a.value, pos, settings)?;
                // A fixed `schema-aware` on xsl:evaluate must be yes or no.
                if (element, name) == ("evaluate", "schema-aware")
                    && let [AvtPart::Text(t)] = parts.as_slice()
                    && parse_yes_no(t).is_none()
                {
                    return Err(self.at(
                        err(
                            "XTSE0020",
                            format!("schema-aware must be yes or no, not '{}'", t.trim()),
                        ),
                        pos,
                    ));
                }
                Value::Avt(parts)
            }
            Kind::Text => {
                if name == "priority" && !is_decimal(a.value.trim()) {
                    return Err(self.at(
                        err(
                            "XTSE0530",
                            format!("priority '{}' is not a number", a.value.trim()),
                        ),
                        pos,
                    ));
                }
                self.check_text(element, name, a, settings)?;
                // A separator's whitespace is its value.
                Value::Text(if name == "item-separator" {
                    a.value.clone()
                } else {
                    a.value.trim().to_owned()
                })
            }
        })
    }

    /// Checks the lexical form of an attribute read as plain text: names,
    /// lists of names, modes and single characters (XTSE0020, XTSE0280).
    fn check_text(
        &self,
        element: &str,
        name: &str,
        a: &tree::Attr,
        settings: &Settings,
    ) -> Result<()> {
        let value = a.value.trim();
        let qname = |v: &str| {
            resolve_qname(v, &settings.names, None)
                .map(|_| ())
                .map_err(|e| self.at(e, a.pos))
        };
        match text_syntax(element, name) {
            TextSyntax::Any => Ok(()),
            TextSyntax::Tokens => value.split_whitespace().try_for_each(|t| {
                crate::package::check_token(t, &settings.names).map_err(|e| self.at(e, a.pos))
            }),
            TextSyntax::Name => qname(value),
            TextSyntax::NameTests => value.split_whitespace().try_for_each(|t| {
                if t == "*"
                    || t.strip_prefix("*:").is_some_and(|l| !l.contains(':'))
                    || t.starts_with("Q{") && t.ends_with("}*")
                {
                    return Ok(());
                }
                let t = t
                    .strip_suffix(":*")
                    .map_or_else(|| t.to_owned(), |p| format!("{p}:x"));
                qname(&t)
            }),
            TextSyntax::Names => value.split_whitespace().try_for_each(|n| {
                resolve_qname(n, &settings.names, None)
                    .map(|_| ())
                    .map_err(|e| {
                        // A bad attribute-set name is XTSE0710.
                        let e = if name == "use-attribute-sets" && e.code() == "XTSE0020" {
                            err("XTSE0710", e.message())
                        } else {
                            e
                        };
                        self.at(e, a.pos)
                    })
            }),
            TextSyntax::Mode { list } => {
                // Every error in the mode list of a template rule is
                // XTSE0550; a bad single mode elsewhere is XTSE0020.
                let code = if list { "XTSE0550" } else { "XTSE0020" };
                let bad = |m: String| Err(self.at(err(code, m), a.pos));
                let tokens: Vec<&str> = value.split_whitespace().collect();
                if tokens.is_empty() || (!list && tokens.len() > 1) {
                    return bad(format!("'{value}' is not a valid mode"));
                }
                let special: &[&str] = if list {
                    &["#default", "#unnamed", "#all"]
                } else {
                    &["#default", "#unnamed", "#current"]
                };
                if list && tokens.contains(&"#all") && tokens.len() > 1 {
                    return bad("#all cannot be combined with other modes".to_owned());
                }
                for (i, t) in tokens.iter().enumerate() {
                    if tokens[..i].contains(t) {
                        return bad(format!("mode {t} is listed twice"));
                    }
                    if !special.contains(t) {
                        if let Err(e) = resolve_qname(t, &settings.names, None) {
                            if e.code() == "XTSE0280" {
                                return Err(self.at(e, a.pos));
                            }
                            return bad(format!("'{t}' is not a valid mode"));
                        }
                    }
                }
                Ok(())
            }
            TextSyntax::Char => {
                // Not trimmed: a space is a valid separator.
                let value = a.value.as_str();
                if value.chars().count() == 1 {
                    Ok(())
                } else {
                    Err(self.at(
                        err(
                            "XTSE0020",
                            format!("{name} must be a single character, not '{value}'"),
                        ),
                        a.pos,
                    ))
                }
            }
        }
    }

    fn avt(&mut self, value: &str, pos: Pos, settings: &Settings) -> Result<Vec<AvtPart>> {
        let mut parts =
            parse_avt(&mut self.out.xpath, value, pos).map_err(|x| self.at_span(x, pos))?;
        self.out.xpath.named(&settings.names);
        for p in &mut parts {
            if let AvtPart::Expr(e) = p {
                resolve_names(e, &settings.names).map_err(|x| self.at_span(x, pos))?;
            }
        }
        Ok(parts)
    }

    /// Compiles an XSLT element whose static processing is done. `None`
    /// for an element that is ignored.
    fn xsl_element(
        &mut self,
        e: Element,
        settings: &Arc<Settings>,
        place: Place,
    ) -> Result<Option<XslElement>> {
        let local = e.name.local.clone();
        let Some(syntax) = names::element(&local) else {
            return Err(self.at(
                err(
                    "XTSE0010",
                    format!(
                        "xsl:{local} is not an XSLT element{}",
                        names::element_suggestion(&local, None)
                    ),
                ),
                e.pos,
            ));
        };
        if place == Place::TopLevel && syntax.role != Role::Declaration {
            return Err(self.at(err("XTSE0010", top_level_message(&local)), e.pos));
        }
        self.check_attributes(&e, Some(syntax), settings)?;
        if place != Place::TopLevel {
            if let Some(a) = e.attr("static") {
                if parse_yes_no(&a.value) == Some(true) {
                    return Err(self.at(
                        err(
                            "XTSE0020",
                            format!("only a top-level xsl:{local} can be static"),
                        ),
                        a.pos,
                    ));
                }
            }
        }
        if local == "param" && e.value("required").and_then(parse_yes_no) == Some(true) {
            let has_content = e
                .children
                .iter()
                .any(|n| !matches!(n, Node::Text(t, _) if t.trim().is_empty()));
            if e.attr("select").is_some() || has_content {
                return Err(self.at(
                    err(
                        "XTSE0010",
                        "a required xsl:param cannot have a default value",
                    ),
                    e.pos,
                ));
            }
        }
        let mut attrs = Vec::new();
        for a in &e.attrs {
            if !a.name.uri.is_empty() {
                continue;
            }
            if let Some(parsed) = self.parse_value(&local, a, settings)? {
                attrs.push(parsed);
            }
        }
        let children = self.content(&e, &local, settings)?;
        let x = XslElement {
            name: syntax.name,
            attrs,
            children,
            pos: e.pos,
            settings: Arc::clone(settings),
        };
        self.check_select_and_content(&x)?;
        if x.name == "output"
            && let Some(href) = x.text("parameter-document")
        {
            self.parameter_document(href, &settings.base_uri, x.pos)?;
        }
        Ok(Some(x))
    }

    /// Reads the serialization parameter document an `xsl:output` names,
    /// with the module loader, so it is there when the output is
    /// serialized (XSLT 3.0, section 26.1).
    fn parameter_document(&mut self, href: &str, base: &str, pos: Pos) -> Result<()> {
        let uri =
            urdr_xml_parse::uri::resolve_reference(href, base).unwrap_or_else(|| href.to_owned());
        if self.out.parameter_documents.iter().any(|(u, _)| *u == uri) {
            return Ok(());
        }
        let text = self
            .options
            .loader
            .ok_or_else(|| format!("parameter documents cannot be loaded here: {uri}"))
            .and_then(|loader| loader.load(&uri))
            .map_err(|m| self.at(err("SEPM0017", m), pos))?;
        self.out.parameter_documents.push((uri, Arc::from(text)));
        Ok(())
    }

    /// Compiles the content of an XSLT element and checks it against the
    /// element's content model.
    fn content(
        &mut self,
        e: &Element,
        local: &str,
        settings: &Arc<Settings>,
    ) -> Result<Vec<Instr>> {
        match local {
            "text" => {
                let mut out = Vec::new();
                for n in &e.children {
                    match n {
                        // A text value template with `expand-text="yes"`.
                        Node::Text(t, p) => out.push(self.text(t, *p, settings)?),
                        Node::Element(c) => {
                            return Err(
                                self.at(err("XTSE0010", "xsl:text can contain only text"), c.pos)
                            );
                        }
                    }
                }
                Ok(out)
            }
            "mode"
            | "decimal-format"
            | "namespace-alias"
            | "output"
            | "preserve-space"
            | "strip-space"
            | "global-context-item"
            | "context-item"
            | "expose"
            | "accept"
            | "output-character"
            | "copy-of"
            | "number"
            | "import-schema" => {
                if local != "import-schema" {
                    self.check_empty(e)?;
                }
                Ok(Vec::new())
            }
            _ => self.instr_children(&e.children, settings, e.pos, local),
        }
    }

    /// Compiles children of an element whose content is a sequence
    /// constructor, possibly preceded or followed by particular XSLT
    /// elements, and checks their order.
    fn instr_children(
        &mut self,
        nodes: &[Node],
        settings: &Arc<Settings>,
        parent_pos: Pos,
        parent: &str,
    ) -> Result<Vec<Instr>> {
        let mut out = Vec::new();
        // Leading elements allowed before the sequence constructor.
        let leading: &[&str] = match parent {
            "template" => &["context-item", "param"],
            "function" | "iterate" => &["param"],
            "for-each" | "for-each-group" | "perform-sort" => &["sort"],
            _ => &[],
        };
        // Elements that are the only children allowed, with no sequence
        // constructor.
        let only: Option<&[&str]> = match parent {
            "choose" => Some(&["when", "otherwise"]),
            "apply-templates" => Some(&["sort", "with-param"]),
            "call-template" | "next-iteration" => Some(&["with-param"]),
            "apply-imports" => Some(&["with-param"]),
            "next-match" => Some(&["with-param", "fallback"]),
            "analyze-string" => Some(&["matching-substring", "non-matching-substring", "fallback"]),
            "attribute-set" => Some(&["attribute"]),
            "character-map" => Some(&["output-character"]),
            "accumulator" => Some(&["accumulator-rule"]),
            "merge" => Some(&["merge-source", "merge-action", "fallback"]),
            "merge-source" => Some(&["merge-key"]),
            "use-package" => Some(&["accept", "override"]),
            "override" => Some(&["template", "function", "variable", "param", "attribute-set"]),
            "fork" => Some(&["sequence", "for-each-group", "fallback"]),
            "evaluate" => Some(&["with-param", "fallback"]),
            _ => None,
        };
        // Elements allowed after the sequence constructor.
        let trailing: &[&str] = match parent {
            "try" => &["catch", "fallback"],
            "iterate" => &[],
            _ => &[],
        };
        let mut phase = 0; // 0: leading, 1: sequence constructor, 2: trailing
        let mut seen_when = false;
        let mut seen_otherwise = false;
        let mut seen_catch = false;
        let mut last_leading: Option<&str> = None;
        let mut on_completion = false;
        // Children that come in a fixed order, with how many of each may
        // appear (`None`: any number).
        let ordered: &[(&str, Option<usize>)] = match parent {
            "analyze-string" => &[
                ("matching-substring", Some(1)),
                ("non-matching-substring", Some(1)),
                ("fallback", None),
            ],
            "merge" => &[
                ("merge-source", None),
                ("merge-action", Some(1)),
                ("fallback", None),
            ],
            _ => &[],
        };
        let mut rank = 0;
        let mut seen_at_rank = 0;
        for (i, n) in nodes.iter().enumerate() {
            let el = match n {
                Node::Text(t, pos) => {
                    if only.is_some() {
                        if t.trim().is_empty() {
                            continue;
                        }
                        return Err(self.at(
                            err("XTSE0010", format!("xsl:{parent} cannot contain text")),
                            *pos,
                        ));
                    }
                    let next_is_leading = nodes[i + 1..].iter().find_map(|n| match n {
                        Node::Element(e) => Some(e),
                        Node::Text(..) => None,
                    });
                    if t.trim().is_empty()
                        && next_is_leading.is_some_and(|e| {
                            e.name.uri == XSLT_NS
                                && matches!(
                                    e.name.local.as_str(),
                                    "param" | "sort" | "context-item" | "on-completion"
                                )
                        })
                    {
                        // Whitespace before these is always stripped
                        // (section 4.3).
                        continue;
                    }
                    if phase == 2 {
                        if t.trim().is_empty() {
                            continue;
                        }
                        return Err(self.at(
                            err(
                                "XTSE0010",
                                format!("text is not allowed after xsl:catch in xsl:{parent}"),
                            ),
                            *pos,
                        ));
                    }
                    phase = phase.max(1);
                    out.push(self.text(t, *pos, settings)?);
                    continue;
                }
                Node::Element(el) => el.clone(),
            };
            let xsl = el.name.uri == XSLT_NS;
            let Some((el, s)) = self.static_tree(el, settings)? else {
                continue;
            };
            if !xsl {
                if let Some(allowed) = only {
                    return Err(self.at(
                        err(
                            "XTSE0010",
                            format!(
                                "xsl:{parent} can contain only {}",
                                allowed
                                    .iter()
                                    .map(|a| format!("xsl:{a}"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        ),
                        el.pos,
                    ));
                }
                if phase == 2 {
                    return Err(self.at(
                        err(
                            "XTSE0010",
                            format!("nothing may follow xsl:catch in xsl:{parent}"),
                        ),
                        el.pos,
                    ));
                }
                phase = phase.max(1);
                if el.name.uri == crate::generate::EXSLT_COMMON_NS
                    && el.name.local == "document"
                    && s.extension_namespaces.contains(&el.name.uri)
                {
                    if let Some(x) = self.exsl_document(el, &s)? {
                        out.push(Instr::Xsl(x));
                    }
                    continue;
                }
                out.push(self.non_xsl_element(el, &s)?);
                continue;
            }
            let local = el.name.local.clone();
            let l = local.as_str();
            if let Some(allowed) = only {
                if !allowed.contains(&l) {
                    if names::element(l).is_none() && s.forwards_compatible() {
                        out.push(self.unknown(el, &s)?);
                        continue;
                    }
                    return Err(self.at(
                        err(
                            "XTSE0010",
                            format!("xsl:{l} is not allowed in xsl:{parent}"),
                        ),
                        el.pos,
                    ));
                }
                if let Some(r) = ordered.iter().position(|(n, _)| *n == l) {
                    if r < rank
                        || (r == rank && ordered[r].1.is_some_and(|max| seen_at_rank >= max))
                    {
                        return Err(self.at(
                            err(
                                "XTSE0010",
                                format!("xsl:{l} is out of place in xsl:{parent}"),
                            ),
                            el.pos,
                        ));
                    }
                    if r > rank {
                        seen_at_rank = 0;
                    }
                    rank = r;
                    seen_at_rank += 1;
                }
                match (parent, l) {
                    ("choose", "when") => {
                        if seen_otherwise {
                            return Err(self.at(
                                err("XTSE0010", "xsl:when cannot follow xsl:otherwise"),
                                el.pos,
                            ));
                        }
                        seen_when = true;
                    }
                    ("choose", "otherwise") => {
                        if seen_otherwise {
                            return Err(self.at(
                                err("XTSE0010", "xsl:choose can have only one xsl:otherwise"),
                                el.pos,
                            ));
                        }
                        seen_otherwise = true;
                    }
                    _ => {}
                }
                if let Some(x) = self.xsl_element(el, &s, Place::SequenceConstructor)? {
                    out.push(Instr::Xsl(x));
                }
                continue;
            }
            if phase == 0 && leading.contains(&l) {
                if parent == "template" && l == "context-item" && last_leading.is_some() {
                    return Err(self.at(
                        err(
                            "XTSE0010",
                            "xsl:context-item must be the first child of xsl:template",
                        ),
                        el.pos,
                    ));
                }
                last_leading = Some(leading.iter().find(|x| **x == l).copied().unwrap_or(""));
                if let Some(x) = self.xsl_element(el, &s, Place::SequenceConstructor)? {
                    out.push(Instr::Xsl(x));
                }
                continue;
            }
            if l == "include" || l == "import" {
                let code = if l == "include" {
                    "XTSE0170"
                } else {
                    "XTSE0190"
                };
                return Err(self.at(
                    err(code, format!("xsl:{l} is allowed only at the top level")),
                    el.pos,
                ));
            }
            if parent == "iterate" && l == "on-completion" {
                if phase > 0 || on_completion {
                    return Err(self.at(
                        err("XTSE0010", "xsl:on-completion must come right after the xsl:param elements of xsl:iterate"),
                        el.pos,
                    ));
                }
                on_completion = true;
                if let Some(x) = self.xsl_element(el, &s, Place::SequenceConstructor)? {
                    out.push(Instr::Xsl(x));
                }
                continue;
            }
            if trailing.contains(&l) {
                if l == "catch" {
                    seen_catch = true;
                }
                if l == "fallback" && !seen_catch {
                    // A fallback before any catch is part of the sequence
                    // constructor.
                } else {
                    phase = 2;
                    if let Some(x) = self.xsl_element(el, &s, Place::SequenceConstructor)? {
                        out.push(Instr::Xsl(x));
                    }
                    continue;
                }
            }
            if phase == 2 {
                return Err(self.at(
                    err("XTSE0010", format!("xsl:{l} cannot follow xsl:catch")),
                    el.pos,
                ));
            }
            // A sequence constructor instruction.
            let syntax = names::element(l);
            let is_instruction =
                syntax.is_some_and(|x| x.role == Role::Instruction) || names::also_instruction(l);
            if !is_instruction {
                // An unknown instruction runs its xsl:fallback children;
                // without any it is a static error even in forwards-
                // compatible mode (section 3.9).
                let has_fallback = el
                    .children
                    .iter()
                    .any(|n| matches!(n, Node::Element(c) if c.is_xsl("fallback")));
                if syntax.is_none() && s.forwards_compatible() && has_fallback {
                    phase = 1;
                    out.push(self.unknown(el, &s)?);
                    continue;
                }
                let message = match syntax {
                    None => format!(
                        "xsl:{l} is not an XSLT instruction{}",
                        names::element_suggestion(l, Some(Role::Instruction))
                    ),
                    Some(x) if x.role == Role::Declaration => format!(
                        "xsl:{l} is not allowed here, in xsl:{parent}: it is a top-level \
                         declaration, so it belongs directly in xsl:stylesheet"
                    ),
                    Some(_) => format!("xsl:{l} is not allowed here, in xsl:{parent}"),
                };
                return Err(self.at(err("XTSE0010", message), el.pos));
            }
            phase = 1;
            if let Some(x) = self.xsl_element(el, &s, Place::SequenceConstructor)? {
                out.push(Instr::Xsl(x));
            }
        }
        if parent == "choose" && !seen_when {
            return Err(self.at(
                err("XTSE0010", "xsl:choose must have at least one xsl:when"),
                parent_pos,
            ));
        }
        if parent == "try" && !seen_catch {
            return Err(self.at(
                err("XTSE0010", "xsl:try must have at least one xsl:catch"),
                parent_pos,
            ));
        }
        if matches!(parent, "perform-sort")
            && !out
                .iter()
                .any(|i| matches!(i, Instr::Xsl(x) if x.name == "sort"))
        {
            return Err(self.at(
                err(
                    "XTSE0010",
                    "xsl:perform-sort must have at least one xsl:sort",
                ),
                parent_pos,
            ));
        }
        if parent == "merge" {
            let sources = out
                .iter()
                .filter(|i| matches!(i, Instr::Xsl(x) if x.name == "merge-source"))
                .count();
            let actions = out
                .iter()
                .filter(|i| matches!(i, Instr::Xsl(x) if x.name == "merge-action"))
                .count();
            if sources == 0 || actions != 1 {
                return Err(self.at(
                    err(
                        "XTSE0010",
                        "xsl:merge must have xsl:merge-source elements and one xsl:merge-action",
                    ),
                    parent_pos,
                ));
            }
        }
        if matches!(parent, "accumulator" | "merge-source") && out.is_empty() {
            return Err(self.at(
                err("XTSE0010", format!("xsl:{parent} must have content")),
                parent_pos,
            ));
        }
        Ok(out)
    }

    fn text(&mut self, t: &str, pos: Pos, settings: &Settings) -> Result<Instr> {
        if settings.expand_text {
            let parts = self.avt(t, pos, settings)?;
            return Ok(Instr::TextTemplate(parts, pos));
        }
        Ok(Instr::Text(t.to_owned(), pos))
    }

    /// An element in a sequence constructor that is not in the XSLT
    /// namespace: a literal result element, or an extension instruction.
    fn non_xsl_element(&mut self, el: Element, settings: &Arc<Settings>) -> Result<Instr> {
        if !el.name.uri.is_empty() && settings.extension_namespaces.contains(&el.name.uri) {
            return self.unknown(el, settings);
        }
        let known_xsl_attrs = [
            "use-attribute-sets",
            "type",
            "validation",
            "inherit-namespaces",
            "default-collation",
            "default-mode",
            "default-validation",
            "exclude-result-prefixes",
            "expand-text",
            "extension-element-prefixes",
            "use-when",
            "version",
            "xpath-default-namespace",
        ];
        let mut attrs = Vec::new();
        let mut xsl_attrs = Vec::new();
        let has = |l: &str| {
            el.attrs
                .iter()
                .any(|a| a.name.uri == XSLT_NS && a.name.local == l)
        };
        if has("type") && has("validation") {
            return Err(self.at(
                err(
                    "XTSE1505",
                    "a literal result element cannot have both xsl:type and xsl:validation",
                ),
                el.pos,
            ));
        }
        for a in &el.attrs {
            if a.name.uri == XSLT_NS {
                if !known_xsl_attrs.contains(&a.name.local.as_str())
                    && !settings.forwards_compatible()
                {
                    return Err(self.at(
                        err(
                            "XTSE0805",
                            format!(
                                "xsl:{} is not allowed on a literal result element",
                                a.name.local
                            ),
                        ),
                        a.pos,
                    ));
                }
                match a.name.local.as_str() {
                    "validation"
                        if !["strict", "lax", "preserve", "strip"].contains(&a.value.trim()) =>
                    {
                        return Err(self.at(
                            err(
                                "XTSE0020",
                                format!("xsl:validation cannot be '{}'", a.value.trim()),
                            ),
                            a.pos,
                        ));
                    }
                    "inherit-namespaces" if parse_yes_no(&a.value).is_none() => {
                        return Err(self.at(
                            err("XTSE0020", "xsl:inherit-namespaces must be yes or no"),
                            a.pos,
                        ));
                    }
                    _ => {}
                }
                xsl_attrs.push((a.name.local.clone(), a.value.clone()));
                continue;
            }
            let parts = self.avt(&a.value, a.pos, settings)?;
            attrs.push((a.name.clone(), parts, a.pos));
        }
        let children = self.instr_children(&el.children, settings, el.pos, "")?;
        Ok(Instr::Literal(LiteralElement {
            name: el.name,
            attrs,
            xsl_attrs,
            children,
            pos: el.pos,
            settings: Arc::clone(settings),
        }))
    }

    /// EXSLT's `exsl:document`, the `xsl:document` of the XSLT 1.1 draft
    /// that stylesheets written for XSLT 1.0 use to write several results
    /// (decision `exsl-document`). It is compiled as the
    /// `xsl:result-document` it became: the attributes have the same
    /// names and meanings, except `version`, the version of the output
    /// method, which `xsl:result-document` calls `output-version`. Its
    /// `xsl:fallback` children are for processors without it and are left
    /// out. The standard attributes written in the XSLT namespace
    /// (`xsl:use-when` and the like) have been applied already.
    fn exsl_document(
        &mut self,
        mut el: Element,
        settings: &Arc<Settings>,
    ) -> Result<Option<XslElement>> {
        el.name.uri = XSLT_NS.to_owned();
        el.name.local = "result-document".to_owned();
        el.attrs.retain(|a| a.name.uri != XSLT_NS);
        for a in &mut el.attrs {
            if a.name.uri.is_empty() && a.name.local == "version" {
                a.name.local = "output-version".to_owned();
            }
        }
        el.children
            .retain(|n| !matches!(n, Node::Element(c) if c.is_xsl("fallback")));
        self.xsl_element(el, settings, Place::SequenceConstructor)
    }

    /// An element that only runs through its `xsl:fallback` children.
    fn unknown(&mut self, el: Element, settings: &Arc<Settings>) -> Result<Instr> {
        let mut fallbacks = Vec::new();
        for n in &el.children {
            if let Node::Element(c) = n {
                if c.is_xsl("fallback") {
                    if let Some((c, s)) = self.static_tree(c.clone(), settings)? {
                        if let Some(x) = self.xsl_element(c, &s, Place::SequenceConstructor)? {
                            fallbacks.push(Instr::Xsl(x));
                        }
                    }
                }
            }
        }
        Ok(Instr::Unknown(UnknownElement {
            name: el.name,
            fallbacks,
            pos: el.pos,
        }))
    }

    /// Elements that may have a `select` attribute or content, not both.
    fn check_select_and_content(&self, x: &XslElement) -> Result<()> {
        let code = match x.name {
            "variable" | "param" | "with-param" => "XTSE0620",
            "sort" => "XTSE1015",
            "attribute" => "XTSE0840",
            "comment" => "XTSE0940",
            "processing-instruction" => "XTSE0880",
            "namespace" => "XTSE0910",
            "value-of" => "XTSE0870",
            "sequence" => "XTSE3185",
            "key" => "XTSE1205",
            "catch" => "XTSE3150",
            "try" => "XTSE3140",
            "map-entry" => "XTSE3280",
            "merge-key" => "XTSE3200",
            "break" | "on-completion" => "XTSE3125",
            "accumulator-rule" => "XTSE3350",
            "on-empty" | "on-non-empty" => "XTSE3215",
            "perform-sort" => "XTSE1040",
            _ => return Ok(()),
        };
        let select = if x.name == "key" { "use" } else { "select" };
        if x.attr(select).is_none() {
            if x.name == "key" {
                let has_content = x
                    .children
                    .iter()
                    .any(|c| !matches!(c, Instr::Xsl(f) if f.name == "fallback"));
                if !has_content {
                    return Err(self.at(
                        err("XTSE1205", "xsl:key must have a use attribute or content"),
                        x.pos,
                    ));
                }
            }
            return Ok(());
        }
        let content = x.children.iter().any(|c| match c {
            Instr::Xsl(f) => !matches!(f.name, "fallback" | "sort" | "catch"),
            Instr::Text(t, _) => !t.is_empty(),
            _ => true,
        });
        // xsl:try's catches are not content in this sense.
        if content {
            return Err(self.at(
                err(
                    code,
                    format!("xsl:{} cannot have both {select} and content", x.name),
                ),
                x.pos,
            ));
        }
        Ok(())
    }
}

/// Whether Urdr supports a collation URI.
pub(crate) fn is_known_collation(uri: &str) -> bool {
    uri == "http://www.w3.org/2005/xpath-functions/collation/codepoint"
        || uri == "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive"
        || uri == "urn:urdr:collation:fold"
        || uri.starts_with("http://www.w3.org/2013/collation/UCA")
}

fn string_join(v: &Sequence, sep: &str) -> String {
    v.iter()
        .map(|i| match i {
            urdr_xdm::Item::Atomic(a) => urdr_xsd_types::to_string(a),
            urdr_xdm::Item::Node(n) => n.string_value(),
            other => format!("{other:?}"),
        })
        .collect::<Vec<_>>()
        .join(sep)
}

/// Gives the first step of each relative path in pattern `e` the self
/// axis when it tests `document-node()` without naming an axis
/// (section 5.5.3): `document-node()/a` matches `a` children of a
/// document.
fn self_document_steps(e: &mut Expr, text: &crate::xpath::XPathText) {
    use urdr_xq_syntax::ast::{Axis, BinaryOp, ExprKind, KindTest, NodeTest, PathRoot, StepKind};
    match &mut e.kind {
        ExprKind::Binary {
            op: BinaryOp::Union | BinaryOp::Intersect | BinaryOp::Except,
            lhs,
            rhs,
        } => {
            self_document_steps(lhs, text);
            self_document_steps(rhs, text);
        }
        ExprKind::Path {
            root: PathRoot::Relative,
            steps,
        } => {
            if let Some(first) = steps.first_mut() {
                let explicit = text.slice(first.span).trim_start().starts_with("child");
                if let StepKind::Axis {
                    axis: axis @ Axis::Child,
                    test: NodeTest::Kind(KindTest::Document(_)),
                    ..
                } = &mut first.kind
                {
                    if !explicit {
                        *axis = Axis::SelfAxis;
                    }
                }
            }
        }
        _ => {}
    }
}

/// Whether `s` is in the lexical space of `xs:decimal`: an optional sign
/// and digits with at most one decimal point, no exponent.
fn is_decimal(s: &str) -> bool {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    !(int.is_empty() && frac.is_empty())
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit())
}

/// The message for `xsl:local` directly in `xsl:stylesheet` where it may
/// not be: a misspelt declaration, or an instruction that belongs in a
/// template.
fn top_level_message(local: &str) -> String {
    match names::element(local) {
        None => format!(
            "xsl:{local} is not an XSLT element{}",
            names::element_suggestion(local, Some(Role::Declaration))
        ),
        Some(x) if x.role == Role::Instruction || names::also_instruction(local) => format!(
            "xsl:{local} is not allowed at the top level: it is an instruction, so it \
             belongs inside a template or function"
        ),
        Some(_) => format!("xsl:{local} is not allowed at the top level"),
    }
}
