//! Streaming pull-based executor and dynamic context.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! [`evaluate`] runs a plan from `urdr-xq-plan` as a tree of lazy
//! iterators (decision 27): each operator pulls items from its inputs only
//! when its own consumer asks for the next item. A query that is stopped
//! after its first result does only the work for that result, and a
//! positional predicate such as `[1]` stops its input once it has matched.
//!
//! Operators that must see all of their input before they can answer
//! (sorting path results into document order, for example) collect it
//! first. Path expressions stream when they start from a single node and
//! take a forward axis step, which covers `/a/b` and `//a` from the
//! document node.
//!
//! Nodes come from any [`urdr_xdm::TreeSource`]; the evaluator never waits
//! for storage while it navigates (the node store loads a document before
//! the query runs).
//!
//! Updating expressions (XQuery Update) change nothing while the query
//! runs: they add primitives to a pending update list, which
//! [`evaluate_updating`] hands to the host to check and apply.
//!
//! [`SchemaXPath`] lends the engine to validators: it implements
//! `urdr_xml_validate::xpath::XPathCompiler`, through which XSD assertions,
//! type alternatives and Schematron rules run full XPath (SA-09).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod axis;
mod budget;
mod building;
mod compat;
mod construct;
mod division;
pub use budget::MemoryBudget;
pub use construct::{DOCUMENT_CONTENT, NO_NAMESPACE_DEFAULT, RESULT_CONTENT};
pub use division::{Lent, SharedCores, lend_threads};
pub use flwor::ORDER_KEYS;
mod documents;
mod eval;
mod evaluate;
mod file;
mod flwor;
mod folder;
mod fulltext;
mod functions;
mod held;
mod keyed;
mod load;
mod prepared;
mod random;
mod resources;
mod schema_xpath;
mod sent;
mod stack;
mod steps;
mod update;
mod validate;
mod validation;
mod xqft;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::time::Instant;

pub use file::{file_uri_path, writes_files};
pub use folder::FolderCollection;
pub use functions::builtin_schema_documents;
pub use schema_xpath::SchemaXPath;
pub use stack::set_thread_stack;
pub use urdr_xq_functions::FILE_NAMESPACE;
pub use urdr_xq_plan::{ERR_NAMESPACE, Span, URDR_NAMESPACE, VarName};

use urdr_xdm::{AtomicValue, Item, NodeHandle, Sequence, XdmError};
use urdr_xq_plan::{ModulePlace, Op, PlanError};

/// An error raised while running a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicError {
    /// The error code's namespace: [`ERR_NAMESPACE`], [`URDR_NAMESPACE`],
    /// or [`FILE_NAMESPACE`] for the errors of the EXPath File functions.
    pub namespace: &'static str,
    /// The local part of the code, such as `XPTY0004`.
    pub code: &'static str,
    /// A human-readable message.
    pub message: String,
    /// The source span of the expression that raised it.
    pub span: Span,
    /// An error raised by `fn:error`, whose code may be any QName; then
    /// `namespace` and `code` are `err:FOER0000` for hosts that report
    /// only static codes, and [`DynamicError::code_name`] gives the real
    /// one.
    pub raised: Option<Box<RaisedError>>,
    /// Raised while evaluating a global variable's initializer: no
    /// `try`/`catch` that refers to the variable catches it (XQuery 3.1,
    /// section 3.17).
    pub(crate) global: bool,
    /// Where it was raised, once known: `Some(Some(place))` inside a
    /// library module with a place, `Some(None)` elsewhere. Set where the
    /// error leaves the code of a module ([`urdr_xq_plan::OpKind::Scope`]);
    /// `None` until then, which is the main module.
    pub(crate) module: Option<Option<Arc<ModulePlace>>>,
}

/// The code and value of an error raised by `fn:error`.
#[derive(Clone)]
pub struct RaisedError {
    /// The error code.
    pub code: urdr_xdm::QName,
    /// The error object (`$err:value` in a `catch` clause), in the form
    /// that crosses threads: an error is handed from the thread that
    /// raised it to whoever asked for the query.
    pub value: urdr_xdm::SentSequence,
}

impl fmt::Debug for RaisedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RaisedError({})", self.code)
    }
}

impl PartialEq for RaisedError {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
    }
}

impl Eq for RaisedError {}

impl DynamicError {
    /// The library module whose code raised the error, when it has a place
    /// ([`urdr_xq_plan::LowerOptions::places`]): [`DynamicError::span`] is
    /// then a span of that module's text, not the query's.
    #[must_use]
    pub fn module(&self) -> Option<&ModulePlace> {
        self.module.as_ref().and_then(|m| m.as_deref())
    }

    /// The error, marked as raised in the code of `place` (`None` for a
    /// module without one) unless it was marked before, nearer to where it
    /// was raised.
    pub(crate) fn raised_in(mut self, place: Option<&Arc<ModulePlace>>) -> Self {
        if self.module.is_none() {
            self.module = Some(place.cloned());
        }
        self
    }

    /// A W3C error.
    #[must_use]
    pub fn w3c(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            namespace: ERR_NAMESPACE,
            code,
            message: message.into(),
            span,
            raised: None,
            global: false,
            module: None,
        }
    }

    /// An error with one of Urdr's own codes (in [`URDR_NAMESPACE`]), such
    /// as `FTQY0001`.
    #[must_use]
    pub fn urdr(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            namespace: URDR_NAMESPACE,
            code,
            message: message.into(),
            span,
            raised: None,
            global: false,
            module: None,
        }
    }

    /// An error of the EXPath File functions, in [`FILE_NAMESPACE`], such
    /// as `file:not-found`.
    #[must_use]
    pub fn file(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            namespace: FILE_NAMESPACE,
            ..Self::w3c(code, message, span)
        }
    }

    /// `urdr:CANC0001` or `urdr:TIME0001`.
    #[must_use]
    pub fn stopped(reason: StopReason, span: Span) -> Self {
        let (code, message) = match reason {
            StopReason::Cancelled => ("CANC0001", "the query was cancelled"),
            StopReason::TimedOut => ("TIME0001", "the query exceeded its time limit"),
            StopReason::OutOfMemory => ("LIMT0001", "the query exceeded its memory limit"),
            StopReason::ServerBusy => (
                "LIMT0005",
                "the queries running on the server hold all the memory it gives queries; \
                 try again when fewer run",
            ),
        };
        Self {
            namespace: URDR_NAMESPACE,
            code,
            message: message.into(),
            span,
            raised: None,
            global: false,
            module: None,
        }
    }

    /// Wraps a data model error raised by the expression at `span`.
    #[must_use]
    pub fn from_xdm(e: &XdmError, span: Span) -> Self {
        Self::w3c(e.code(), e.message(), span)
    }

    /// The code as `(namespace URI, local name)`.
    #[must_use]
    pub fn code_name(&self) -> (&str, &str) {
        match &self.raised {
            Some(r) => (r.code.namespace().unwrap_or(""), r.code.local_name()),
            None => (self.namespace, self.code),
        }
    }

    /// The code with its conventional prefix, such as `err:XPTY0004`;
    /// a code of `fn:error` in another namespace is written `Q{uri}local`.
    #[must_use]
    pub fn prefixed_code(&self) -> String {
        if let Some(r) = &self.raised {
            return match r.code.namespace() {
                Some(ERR_NAMESPACE) => format!("err:{}", r.code.local_name()),
                Some(ns) => format!("Q{{{ns}}}{}", r.code.local_name()),
                None => r.code.local_name().to_owned(),
            };
        }
        let prefix = match self.namespace {
            URDR_NAMESPACE => "urdr",
            FILE_NAMESPACE => "file",
            _ => "err",
        };
        format!("{prefix}:{}", self.code)
    }
}

impl From<PlanError> for DynamicError {
    fn from(e: PlanError) -> Self {
        Self {
            namespace: e.namespace,
            code: e.code,
            message: e.message,
            span: e.span,
            raised: None,
            global: false,
            module: None,
        }
    }
}

impl fmt::Display for DynamicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.prefixed_code(), self.message)
    }
}

impl std::error::Error for DynamicError {}

/// Most threads [`default_cores`] gives a query.
const DEFAULT_CORES: usize = 4;

/// How many threads a query may use when its host was told no number
/// ([`DynamicContext::cores`]): as many as the machine runs at once, up
/// to four (decision `query-cores`). On a machine with one core that is
/// one thread, which gives the same result as four give elsewhere.
/// `None` where the machine does not say how many threads it runs, as
/// in WebAssembly, where none can be started: a query then runs as it
/// does without the option.
#[must_use]
pub fn default_cores() -> Option<std::num::NonZeroUsize> {
    let machine = std::thread::available_parallelism().ok()?;
    std::num::NonZeroUsize::new(machine.get().min(DEFAULT_CORES))
}

/// The parts of the dynamic context supplied from outside the query.
#[derive(Debug, Clone, Default)]
pub struct DynamicContext {
    /// The initial context item, such as a document node; `None` leaves it
    /// absent (`XPDY0002` if the query uses it).
    pub context_item: Option<Item>,
    /// The implicit timezone, in minutes east of UTC. The default, 0, is
    /// UTC (decision `implicit-timezone`).
    pub implicit_timezone: i16,
    /// The current date and time that `fn:current-dateTime` and its
    /// relatives return. `None` reads the system clock the first time the
    /// query asks for the time, so a query that never asks never reads it.
    /// Either way the value is the same for the whole query. A platform
    /// with no clock (WebAssembly in a browser) needs this set, or those
    /// functions fail with `urdr:NIMP0001`.
    pub current_datetime: Option<urdr_xdm::DateTime>,
    /// Values of external variables, supplied by the host. An external
    /// variable with no entry here takes its default value, or raises
    /// `XPDY0002` if it has none.
    pub variables: HashMap<VarName, Sequence>,
    /// Results of the plan's index scans, looked up by the host before
    /// the query runs; `None` evaluates every scan's fallback path.
    pub index: Option<Arc<dyn IndexResults>>,
    /// The available documents and collections that `fn:doc`,
    /// `fn:collection` and their relatives return, read by the host before
    /// the query runs; `None` makes every such call fail with `FODC0002`.
    pub documents: Option<Arc<dyn AvailableDocuments>>,
    /// More sets of available documents, for code that an
    /// `urdr:documents N` pragma marks (`urdr_xq_plan::StaticScope::documents`):
    /// there `fn:doc`, `fn:doc-available`, `fn:collection` and
    /// `fn:uri-collection` read set `N`, the entry `N - 1` here, in place
    /// of [`DynamicContext::documents`], which they also read when the
    /// host gave no such entry. One URI may name a different document
    /// node in each set; within a set it names the same node every time.
    /// XSLT gives a set for each package whose whitespace rules differ
    /// from the top-level package's (XSLT 3.0, section 4.3). Empty in
    /// XQuery.
    pub document_sets: Vec<Arc<dyn AvailableDocuments>>,
    /// Lets another thread stop the query, or stops it at a deadline. The
    /// time it takes to pull result items out of [`evaluate`] counts, so a
    /// caller that waits between items should not use a deadline here.
    pub interrupt: Interrupt,
    /// How deeply function calls may nest before the query stops with
    /// `urdr:LIMT0002`. `None` means 200 on a thread that has not said
    /// how much stack it has, and no count on one that has
    /// ([`set_thread_stack`]), where the stack itself is the limit. Each
    /// level takes stack on the evaluating thread: 2.5 to 22 KB in a
    /// release build and 14 to 150 KB in a debug build, by what the
    /// function does between being called and calling again. So 200
    /// levels can take 4.4 MiB in a release build, more than the 2 MiB of
    /// a thread Rust or Tokio starts by default: a host evaluates on a
    /// thread with room for the count, sets a smaller one, or lets the
    /// thread say what it has.
    pub max_call_depth: Option<usize>,
    /// Decimal formats of the static context supplied by the host, for
    /// `fn:format-number`. Formats the query declares take precedence.
    pub decimal_formats: Vec<urdr_xq_plan::DecimalFormatDecl>,
    /// The library modules `fn:load-xquery-module` may load; `None`
    /// switches the function off, and every call fails with `FOQM0006`.
    pub modules: Option<Arc<dyn ModuleSource>>,
    /// Runs XSLT stylesheets for `fn:transform`; `None` makes every such
    /// call fail with `urdr:NIMP0001`, which no `catch` sees.
    pub transformer: Option<Arc<dyn Transformer>>,
    /// The default language, as an `xs:language` value
    /// (`fn:default-language`); `None` means `en`.
    pub default_language: Option<String>,
    /// Use XML 1.1 at run time: `fn:codepoints-to-string` accepts the C0
    /// control characters, and `fn:parse-xml` reads documents that declare
    /// XML 1.1 by the 1.1 rules. Pair it with the static context's `xml11`.
    pub xml11: bool,
    /// The language version the query was compiled for: before 3.1 a few
    /// functions and casts follow their older rules (`fn:error#1` and
    /// `fn:string-join` take the older argument types, `fn:format-number`
    /// knows no exponents, and version 1.0 casts to `xs:QName` only string
    /// literals). Pair it with the static context's `version`.
    pub version: urdr_xq_syntax::Version,
    /// Run in XPath 1.0 compatibility mode, as XSLT 1.0 stylesheets do
    /// (XPath 3.1, sections 3.1.5.2, 3.5 and 3.7.2): a built-in function
    /// given several items where it expects one takes the first, an
    /// argument where a string or a number is expected goes through
    /// `fn:string` or `fn:number`, arithmetic converts its operands to
    /// numbers (an empty operand gives `NaN`), and general comparisons
    /// follow the XPath 1.0 conversions. Off by default.
    pub xpath1_compatibility: bool,
    /// Run every function body the way all of them ran before function
    /// bodies were prepared (`docs/query/evaluation.md`, prepared function
    /// bodies): the answers are the same, only slower. It is here while
    /// both ways exist, so that one can be checked against the other. Off
    /// by default.
    pub old_evaluation: bool,
    /// How many threads may work on the query at once (decision
    /// `query-cores`). `None`, the default, is one thread and nothing
    /// else changes. With a number, the turns of a `for` loop over a
    /// variable's value that take long enough run on up to that many
    /// threads, started for the loop and ended with it, and the result is
    /// the same for every number, 1 included, at every run: the items,
    /// what `fn:trace` writes and in which order, and the error of a
    /// query that fails. It can differ from the result under `None` in
    /// two things only: the names `fn:generate-id` gives the nodes of
    /// trees the query builds, and the order of nodes of different trees
    /// ([`urdr_xdm::Place`]). The memory limit of [`Self::interrupt`]
    /// is counted for each thread as one thread would count it, so that
    /// a query is over it on several threads exactly when it is on one:
    /// what the threads hold together can be more than the limit, by up
    /// to the limit for each thread.
    ///
    /// The host's documents ([`AvailableDocuments`]), its text
    /// resources, its file access and its trace sink are asked by one
    /// thread at a time, in the order one thread would ask them, though
    /// not always by the same thread. What the host only answers from
    /// (an index scan, a collation, a schema) may be asked by several
    /// threads at once.
    ///
    /// A host that has no number of its own takes [`default_cores`].
    pub cores: Option<std::num::NonZeroUsize>,
    /// The host's count of the threads all its queries may start
    /// together under [`Self::cores`]; `None` leaves each query to its
    /// own number. See [`SharedCores`].
    pub shared_cores: Option<Arc<SharedCores>>,
    /// How much work the turns still to come of a loop must be for
    /// threads to be started for them under [`Self::cores`], in checks of
    /// the stop signal, of which a turn makes one when it begins and one
    /// for every function it calls and every node a path visits. `None`
    /// is the evaluator's own measure, 4,096: starting a thread costs
    /// about as much as a few hundred checks, and the turns of a loop
    /// that is divided must each be worth recording. `Some(0)` starts
    /// threads for every loop with two turns, whatever they cost. The
    /// result of a query does not depend on it.
    pub cores_from: Option<u64>,
    /// Receives what `fn:trace` writes: its label and value. `None`
    /// drops it. The XSLT processor uses it for `xsl:message`.
    pub trace: Option<Arc<dyn TraceSink>>,
    /// Schemas the host has loaded, such as a database's, that `validate`
    /// also looks in when no in-scope schema definition declares the node
    /// it validates (decision of 25 Nov 2026). They give the node its
    /// declaration and resolve its `xsi:type` attributes. They are not
    /// in scope: a name in the query, such as `validate type` or
    /// `element(*, T)`, still needs `import schema`.
    pub validation_schemas: Vec<Arc<urdr_xml_validate::xsd::Schema>>,
    /// Tells a `catch` clause where in the host's source an error was
    /// raised (`$err:module`, `$err:line-number`, `$err:column-number`).
    /// `None` leaves the three empty. The XSLT processor uses it for
    /// `xsl:catch`. An error that a `catch` clause raises in code with no
    /// place takes over the span of the error the clause caught: so code
    /// the host generates can raise an error again under another code
    /// and keep where it came from.
    pub error_places: Option<Arc<dyn ErrorPlaces>>,
    /// Gives the namespaces of the place an expression is written at,
    /// where they differ from one expression of the main module to the
    /// next. `None` uses the module's statically known namespaces. The
    /// XSLT processor uses it: each element of a stylesheet has its own
    /// namespaces. It is asked only when a general comparison casts an
    /// `xs:untypedAtomic` value to `xs:QName`.
    pub expression_namespaces: Option<Arc<dyn ExpressionNamespaces>>,
}

/// Where in the source an error was raised: the values a `catch` clause
/// sees as `$err:module`, `$err:line-number` and `$err:column-number`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ErrorPlace {
    /// The URI of the module.
    pub module: String,
    /// The line, from 1.
    pub line: u32,
    /// The column, from 1.
    pub column: u32,
}

/// Turns the span of an expression into its place in the source the host
/// compiled the query from ([`DynamicContext::error_places`]).
pub trait ErrorPlaces: fmt::Debug + Send + Sync {
    /// The place of the expression at `span` of the main module, or `None`
    /// for an expression that is not written in the host's source, such
    /// as code the host generated.
    fn place(&self, span: Span) -> Option<ErrorPlace>;
}

/// The namespaces in scope where an expression of the main module is
/// written ([`DynamicContext::expression_namespaces`]).
pub trait ExpressionNamespaces: fmt::Debug + Send + Sync {
    /// The namespace `prefix` is bound to for the expression at `span`:
    /// `Some(None)` when it is not bound there. The empty prefix asks for
    /// the default namespace of element and type names. `None` for an
    /// expression that is not written in the host's source, such as code
    /// the host generated: the module's namespaces apply to it.
    fn namespace(&self, span: Span, prefix: &str) -> Option<Option<String>>;
}

/// Where `fn:trace` output goes ([`DynamicContext::trace`]).
pub trait TraceSink: fmt::Debug + Send + Sync {
    /// Receives one call of `fn:trace`: its label (empty without one) and
    /// its value.
    fn trace(&self, label: &str, value: &Sequence);
}

/// The place of each library module the analyzer loaded
/// ([`urdr_xq_analyze::Program::sources`]), for
/// [`urdr_xq_plan::LowerOptions::places`]: `None` for one its resolver gave
/// no location. A module without its own base URI has its location as
/// its base URI.
#[must_use]
pub fn module_places(sources: &[urdr_xq_analyze::LibrarySource]) -> Vec<Option<ModulePlace>> {
    sources
        .iter()
        .map(|source| {
            let name = source.location.as_deref()?;
            Some(ModulePlace {
                name: name.into(),
                base_uri: source.base_uri.as_deref().unwrap_or(name).into(),
                text: source.text.as_str().into(),
            })
        })
        .collect()
}

/// Library modules a host offers to `fn:load-xquery-module`.
pub trait ModuleSource: fmt::Debug + Send + Sync {
    /// The source text of each library module file with target namespace
    /// `namespace`; `locations` are the caller's location hints. Empty if
    /// there is none.
    fn resolve(&self, namespace: &str, locations: &[String]) -> Vec<String>;

    /// The library modules for `namespace`, with their places, as
    /// [`urdr_xq_analyze::ModuleResolver::library`]: `locations` are the
    /// caller's hints, or the `at` hints of a loaded module's own import,
    /// and `base` is the static base URI of the code that makes the call or
    /// the import, if it has one. By default
    /// [`ModuleSource::resolve`], with no places.
    ///
    /// # Errors
    /// As [`urdr_xq_analyze::ModuleResolver::library`].
    fn library(
        &self,
        namespace: &str,
        locations: &[String],
        base: Option<&str>,
    ) -> Result<Vec<urdr_xq_analyze::LibrarySource>, String> {
        let _ = base;
        Ok(self
            .resolve(namespace, locations)
            .into_iter()
            .map(|text| urdr_xq_analyze::LibrarySource {
                text,
                ..urdr_xq_analyze::LibrarySource::default()
            })
            .collect())
    }

    /// The schema for `namespace` that a loaded module's `import schema`
    /// finds, as [`urdr_xq_analyze::ModuleResolver::schema`]; by default
    /// none can be imported (`XQST0009`).
    ///
    /// # Errors
    /// As [`urdr_xq_analyze::ModuleResolver::schema`].
    fn schema(
        &self,
        namespace: &str,
        locations: &[String],
    ) -> Result<Option<Arc<urdr_xml_validate::xsd::Schema>>, urdr_xq_analyze::SchemaImportError>
    {
        let _ = (namespace, locations);
        Err(urdr_xq_analyze::SchemaImportError::NotSupported)
    }
}

/// The most distinct error codes [`static_code`] keeps.
const MAX_CODES: usize = 1024;

/// An error code as a `'static` string, as [`DynamicError::code`] holds
/// it, for codes known only when the query runs, such as an XSLT
/// stylesheet's. Each distinct code is kept once; past [`MAX_CODES`] of
/// them the answer is `FOER0000`, so that a stylesheet raising ever new
/// codes cannot make a server keep ever more of them.
#[must_use]
pub fn static_code(code: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static CODES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut codes = CODES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(c) = codes.get(code) {
        return c;
    }
    if codes.len() >= MAX_CODES {
        return "FOER0000";
    }
    let leaked: &'static str = Box::leak(code.to_owned().into_boxed_str());
    codes.insert(leaked);
    leaked
}

/// Runs XSLT transformations for `fn:transform` (Functions and Operators
/// 3.1, section 16.3.3). The XSLT processor sits above the evaluator, so
/// the host supplies it.
pub trait Transformer: fmt::Debug + Send + Sync {
    /// Runs the transformation `options` describes and returns the result
    /// map. The evaluator applies the `post-process` option to the map
    /// afterwards. `base_uri` is the static base URI of the calling expression,
    /// against which a relative `stylesheet-location` resolves.
    /// `interrupt` is the calling query's, so the transformation shares
    /// its time and memory limits.
    ///
    /// # Errors
    /// `FOXT0002` for options it cannot use, `FOXT0003` when the
    /// transformation fails, and the query's own stop errors.
    fn transform(
        &self,
        options: &urdr_xdm::XdmMap,
        base_uri: Option<&str>,
        interrupt: &Interrupt,
    ) -> Result<urdr_xdm::XdmMap, DynamicError>;

    /// Like [`Transformer::transform`], and hands over the runs whose
    /// function items the result map holds: a transformation with raw
    /// delivery can return a function of its stylesheet, which is of use
    /// to the caller only if it can still be called. A processor that
    /// evaluates such a transformation with [`evaluate_kept`] returns the
    /// [`KeptRun`] here; the evaluator keeps it for as long as the
    /// calling run lives, and for as long as that run is kept itself.
    ///
    /// The evaluator calls this method. By default it is
    /// [`Transformer::transform`] with nothing kept: a function item in
    /// the result then cannot be called (`XPTY0004`), unless it is an
    /// inline function that needs nothing of its stylesheet.
    ///
    /// # Errors
    /// Those of [`Transformer::transform`].
    fn transform_kept(
        &self,
        options: &urdr_xdm::XdmMap,
        base_uri: Option<&str>,
        interrupt: &Interrupt,
    ) -> Result<(urdr_xdm::XdmMap, Vec<KeptRun>), DynamicError> {
        self.transform(options, base_uri, interrupt)
            .map(|result| (result, Vec::new()))
    }
}

/// Why a query was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The client cancelled it: `urdr:CANC0001`.
    Cancelled,
    /// It ran past its time limit: `urdr:TIME0001`.
    TimedOut,
    /// It held more items than its memory limit allows: `urdr:LIMT0001`.
    OutOfMemory,
    /// It needed memory when the queries running on the server held all
    /// of their shared budget ([`MemoryBudget`]): `urdr:LIMT0005`. The
    /// same query may run once fewer others do.
    ServerBusy,
}

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const TIMED_OUT: u8 = 2;
const OUT_OF_MEMORY: u8 = 3;
const SERVER_BUSY: u8 = 4;

/// How often [`Interrupt::check`] reads the clock: once every this many
/// calls, so a check stays a count and the read of one flag most of the
/// time.
const CLOCK_EVERY: u32 = 256;

#[derive(Debug, Default)]
struct InterruptState {
    stop: AtomicU8,
    deadline: Option<Instant>,
    /// A flag set elsewhere that means "cancelled".
    cancelled: Option<Arc<AtomicBool>>,
}

/// A stop signal for a running query, shared between the evaluator and
/// whoever may stop it. The evaluator checks it at every node an axis step
/// visits, so even a query that returns nothing for a long time stops
/// promptly.
///
/// A clone shares everything: the signal, the count of checks and the
/// memory count. A thread that runs a turn of a divided loop (decision
/// `query-cores`) has an interrupt with the same signal and counts of
/// its own, so that no two threads write the same count. It counts the
/// memory it holds on from what the thread that came to the loop held
/// there, as if it were that thread: so a query is over its limit on
/// several threads exactly when it is on one, and what the threads hold
/// together can be more than the limit, by up to the limit for each
/// thread. Such a thread learns that the query was stopped at its next
/// look at the clock.
#[derive(Debug, Clone, Default)]
pub struct Interrupt(Arc<Own>);

/// What the interrupt of one thread holds. It is one allocation, so that
/// an interrupt, and with it a [`Reservation`], is one pointer, and a
/// check reads nothing behind a second one: a reservation is made for
/// every sequence a query materializes, and a check at every node.
#[derive(Debug, Default)]
struct Own {
    /// Why the query was stopped, as this thread last saw it in the
    /// state ([`Interrupt::seen`]).
    stop: AtomicU8,
    /// How many checks have been made, to read the clock once in a
    /// while.
    calls: AtomicU32,
    /// Bytes currently held, by the estimate of [`item_size`], as this
    /// interrupt's thread counts them.
    held: AtomicUsize,
    /// Most bytes the query may hold in materialized items, if limited.
    memory_limit: Option<usize>,
    /// This thread's share of the memory all queries of the server may
    /// hold together, if there is a limit to that.
    share: Option<budget::Share>,
    /// The signal, the deadline and the flag of whoever may cancel.
    state: Arc<InterruptState>,
    /// The divided work this interrupt's thread does a part of, if it
    /// does: the thread stops when its part is no longer wanted.
    left: Option<Arc<Left>>,
}

/// Says that parts of a divided piece of work are no longer wanted: an
/// earlier part failed, or whoever takes the result has enough. The
/// threads that do the parts stop at their next look at the clock, as for
/// a query that is cancelled; what they give is not looked at.
#[derive(Debug, Default)]
pub(crate) struct Left {
    left: AtomicBool,
    /// The divided work this one is a part of.
    outer: Option<Arc<Left>>,
}

impl Left {
    /// For work that is a part of `outer`.
    pub(crate) fn inside(outer: Option<Arc<Left>>) -> Arc<Left> {
        Arc::new(Left {
            left: AtomicBool::new(false),
            outer,
        })
    }

    /// Says that the parts are no longer wanted.
    pub(crate) fn leave(&self) {
        self.left.store(true, Ordering::Relaxed);
    }

    /// Whether this work or one it is a part of was left.
    pub(crate) fn is_left(&self) -> bool {
        let mut work = Some(self);
        while let Some(w) = work {
            if w.left.load(Ordering::Relaxed) {
                return true;
            }
            work = w.outer.as_deref();
        }
        false
    }
}

impl Interrupt {
    /// An interrupt that never fires on its own.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An interrupt that fires when `deadline` passes, if there is one,
    /// or when `cancelled` becomes true, if given. Both are looked at once
    /// every few hundred checks.
    #[must_use]
    pub fn with(deadline: Option<Instant>, cancelled: Option<Arc<AtomicBool>>) -> Self {
        Self::with_memory_limit(deadline, cancelled, None)
    }

    /// Like [`Interrupt::with`], and also fires when the items the query
    /// holds at once (sequences it materializes, such as a sorted path
    /// result or a variable's value) exceed `memory_limit` bytes. The size
    /// of an item is estimated by [`item_size`], so the limit is rough: it
    /// stops a runaway query, it does not account for every byte.
    #[must_use]
    pub fn with_memory_limit(
        deadline: Option<Instant>,
        cancelled: Option<Arc<AtomicBool>>,
        memory_limit: Option<usize>,
    ) -> Self {
        Self::with_limits(deadline, cancelled, memory_limit, None)
    }

    /// Like [`Interrupt::with_memory_limit`], and also takes what the
    /// query counts from `budget`, the memory all queries of the server
    /// share, if given: the query stops with `urdr:LIMT0005` when the
    /// budget has no room for what it needs.
    #[must_use]
    pub fn with_limits(
        deadline: Option<Instant>,
        cancelled: Option<Arc<AtomicBool>>,
        memory_limit: Option<usize>,
        budget: Option<Arc<MemoryBudget>>,
    ) -> Self {
        Interrupt(Arc::new(Own {
            stop: AtomicU8::new(RUNNING),
            calls: AtomicU32::new(0),
            held: AtomicUsize::new(0),
            memory_limit,
            share: budget.map(budget::Share::new),
            state: Arc::new(InterruptState {
                deadline,
                cancelled,
                ..InterruptState::default()
            }),
            left: None,
        }))
    }

    /// An interrupt for a thread that does a part of the divided work
    /// `left`, with this one's signal and counts of its own: it also
    /// stops, as if cancelled, once that work is left. The query
    /// itself is not stopped by that. The thread counts the memory it
    /// holds for itself, on from what this thread holds now; if that
    /// goes over the limit, the part fails with `urdr:LIMT0001` and the
    /// query goes on until whoever divided the work raises that error
    /// ([`Self::raised_by_part`]): an earlier part may fail first, or the
    /// part may turn out not to be wanted.
    pub(crate) fn for_part(&self, left: Arc<Left>) -> Interrupt {
        Interrupt(Arc::new(Own {
            stop: AtomicU8::new(self.seen()),
            calls: AtomicU32::new(0),
            held: AtomicUsize::new(self.0.held.load(Ordering::Relaxed)),
            memory_limit: self.0.memory_limit,
            share: self.0.share.as_ref().map(budget::Share::another),
            state: Arc::clone(&self.0.state),
            left: Some(left),
        }))
    }

    /// An interrupt with this one's signal and memory limit, counting
    /// on its own from nothing, and taking nothing from the budget all
    /// queries share. For work whose results may outlive the request,
    /// such as the static expressions of a stylesheet the server keeps
    /// compiled for later requests: a tree such work makes would hold
    /// its count in the budget for as long as it is kept.
    #[must_use]
    pub fn outside_the_budget(&self) -> Interrupt {
        Interrupt(Arc::new(Own {
            stop: AtomicU8::new(self.seen()),
            calls: AtomicU32::new(0),
            held: AtomicUsize::new(0),
            memory_limit: self.0.memory_limit,
            share: None,
            state: Arc::clone(&self.0.state),
            left: None,
        }))
    }

    /// An interrupt with this one's signal that counts on its own from
    /// nothing, up to `memory_limit`, and takes what it counts from the
    /// budget all queries share, but for the last quarter of it, which
    /// stays for what queries cannot do without. For memory of the query that has a limit
    /// beside the query's own and can be given up: the stored documents
    /// it holds ([`Reservation::try_grow`]).
    #[must_use]
    pub fn beside(&self, memory_limit: Option<usize>) -> Interrupt {
        Interrupt(Arc::new(Own {
            stop: AtomicU8::new(self.seen()),
            calls: AtomicU32::new(0),
            held: AtomicUsize::new(0),
            memory_limit,
            share: self.0.share.as_ref().map(budget::Share::modest),
            state: Arc::clone(&self.0.state),
            left: None,
        }))
    }

    /// Notes that `error`, which a part of divided work failed with, is
    /// now the error of this thread's own work: if it is the memory
    /// limit and this thread does no part of other divided work, the
    /// query is stopped, as it is when one thread goes over the limit.
    pub(crate) fn raised_by_part(&self, error: &DynamicError) {
        if self.0.left.is_none() && error.raised.is_none() && error.namespace == URDR_NAMESPACE {
            match error.code {
                "LIMT0001" => self.stop(StopReason::OutOfMemory),
                "LIMT0005" => self.stop(StopReason::ServerBusy),
                _ => {}
            }
        }
    }

    /// The divided work this interrupt's thread does a part of.
    pub(crate) fn part_of(&self) -> Option<&Arc<Left>> {
        self.0.left.as_ref()
    }

    /// How many checks have been made: a measure of the work the
    /// thread has done that reads no clock.
    pub(crate) fn checks(&self) -> u32 {
        self.0.calls.load(Ordering::Relaxed)
    }

    /// Counts `bytes` more as held until the returned reservation is
    /// dropped (or grown further with [`Reservation::grow`]).
    ///
    /// # Errors
    /// `urdr:LIMT0001` at `span` if that takes the query over its memory
    /// limit, or `urdr:LIMT0005` if the server's queries hold all of their
    /// shared budget; the query is then stopped.
    #[inline]
    pub fn reserve(&self, bytes: usize, span: Span) -> Result<Reservation, DynamicError> {
        if self.0.memory_limit.is_none() && self.0.share.is_none() {
            return Ok(Reservation {
                interrupt: None,
                bytes: 0,
            });
        }
        self.reserve_counted(bytes, span)
    }

    /// [`Self::reserve`] for a query that has a memory limit.
    fn reserve_counted(&self, bytes: usize, span: Span) -> Result<Reservation, DynamicError> {
        let mut r = Reservation {
            interrupt: Some(self.clone()),
            bytes: 0,
        };
        r.grow(bytes, span)?;
        Ok(r)
    }

    /// Stops the query. The first reason given wins.
    pub fn stop(&self, reason: StopReason) {
        let code = match reason {
            StopReason::Cancelled => CANCELLED,
            StopReason::TimedOut => TIMED_OUT,
            StopReason::OutOfMemory => OUT_OF_MEMORY,
            StopReason::ServerBusy => SERVER_BUSY,
        };
        let state = &self.0.state;
        let _ = state
            .stop
            .compare_exchange(RUNNING, code, Ordering::Relaxed, Ordering::Relaxed);
        self.seen();
    }

    /// Why the query was stopped, as the state has it now, noted for
    /// this thread's checks.
    fn seen(&self) -> u8 {
        let code = self.0.state.stop.load(Ordering::Relaxed);
        self.0.stop.store(code, Ordering::Relaxed);
        code
    }

    /// Why the query was stopped, if it was. Reads the clock.
    #[must_use]
    pub fn reason(&self) -> Option<StopReason> {
        if self
            .0
            .state
            .cancelled
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            self.stop(StopReason::Cancelled);
        }
        if let Some(deadline) = self.0.state.deadline {
            if Instant::now() >= deadline {
                self.stop(StopReason::TimedOut);
            }
        }
        match self.seen() {
            CANCELLED => Some(StopReason::Cancelled),
            TIMED_OUT => Some(StopReason::TimedOut),
            OUT_OF_MEMORY => Some(StopReason::OutOfMemory),
            SERVER_BUSY => Some(StopReason::ServerBusy),
            _ => None,
        }
    }

    /// `Err` with `urdr:CANC0001` or `urdr:TIME0001` once the query should
    /// stop.
    ///
    /// # Errors
    /// The stop reason, as an error raised at `span`.
    pub fn check(&self, span: Span) -> Result<(), DynamicError> {
        // The count is read and then written, not added to in one step.
        // An addition that no other thread can tear is the most costly
        // instruction of a check, and each thread that evaluates a query
        // has a count of its own ([`Self::for_part`]). Were two threads
        // to check one interrupt at once, some checks would go uncounted
        // and the clock would be read a little later.
        let calls = self.0.calls.load(Ordering::Relaxed);
        self.0.calls.store(calls.wrapping_add(1), Ordering::Relaxed);
        let stopped = if calls % CLOCK_EVERY == 0 {
            self.reason().or_else(|| self.left_part())
        } else {
            match self.0.stop.load(Ordering::Relaxed) {
                RUNNING => None,
                CANCELLED => Some(StopReason::Cancelled),
                TIMED_OUT => Some(StopReason::TimedOut),
                OUT_OF_MEMORY => Some(StopReason::OutOfMemory),
                _ => Some(StopReason::ServerBusy),
            }
        };
        match stopped {
            None => Ok(()),
            Some(reason) => Err(DynamicError::stopped(reason, span)),
        }
    }

    /// `Cancelled` for a thread whose part of a divided piece of work is
    /// no longer wanted.
    #[cold]
    fn left_part(&self) -> Option<StopReason> {
        self.0
            .left
            .as_ref()
            .is_some_and(|left| left.is_left())
            .then_some(StopReason::Cancelled)
    }

    /// [`Self::check`] by a thread that has waited: it reads the clock
    /// every time.
    ///
    /// # Errors
    /// The stop reason, as an error raised at `span`.
    pub(crate) fn look(&self, span: Span) -> Result<(), DynamicError> {
        match self.reason().or_else(|| self.left_part()) {
            None => Ok(()),
            Some(reason) => Err(DynamicError::stopped(reason, span)),
        }
    }

    /// `Err` once the query was stopped, without reading the clock.
    fn check_stopped(&self, span: Span) -> Result<(), DynamicError> {
        match self.seen() {
            RUNNING => Ok(()),
            CANCELLED => Err(DynamicError::stopped(StopReason::Cancelled, span)),
            TIMED_OUT => Err(DynamicError::stopped(StopReason::TimedOut, span)),
            OUT_OF_MEMORY => Err(DynamicError::stopped(StopReason::OutOfMemory, span)),
            _ => Err(DynamicError::stopped(StopReason::ServerBusy, span)),
        }
    }
}

/// Bytes counted against a query's memory limit, given back on drop.
#[derive(Debug)]
pub struct Reservation {
    /// The interrupt of a query that has a memory limit. A query without
    /// one counts nothing, so its reservations hold nothing: taking and
    /// giving back a share in the interrupt for each of them would cost
    /// more than everything else a reservation does.
    interrupt: Option<Interrupt>,
    bytes: usize,
}

impl Reservation {
    /// Counts `bytes` more.
    ///
    /// # Errors
    /// `urdr:LIMT0001` at `span` if that takes the query over its memory
    /// limit, or `urdr:LIMT0005` if the server's queries hold all of their
    /// shared budget; the query is then stopped.
    #[inline]
    pub fn grow(&mut self, bytes: usize, span: Span) -> Result<(), DynamicError> {
        if self.interrupt.is_none() {
            return Ok(());
        }
        self.grow_counted(bytes, span)
    }

    /// [`Self::grow`] for a query that has a memory limit.
    fn grow_counted(&mut self, bytes: usize, span: Span) -> Result<(), DynamicError> {
        let Some(interrupt) = &self.interrupt else {
            return Ok(());
        };
        self.bytes += bytes;
        let used = interrupt.0.held.fetch_add(bytes, Ordering::Relaxed) + bytes;
        // Counted in the share whatever the outcome, as in `held`: the
        // reservation gives both back when it is dropped.
        let room = interrupt
            .0
            .share
            .as_ref()
            .is_none_or(|share| share.hold(bytes));
        let over = if interrupt.0.memory_limit.is_some_and(|limit| used > limit) {
            Some(StopReason::OutOfMemory)
        } else if !room {
            Some(StopReason::ServerBusy)
        } else {
            None
        };
        if let Some(reason) = over {
            if interrupt.0.left.is_some() {
                // A part of divided work: the error is the part's.
                return Err(DynamicError::stopped(reason, span));
            }
            interrupt.stop(reason);
        }
        interrupt.check_stopped(span)
    }
}

impl Reservation {
    /// The bytes counted.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Counts `bytes` in all from now on: more, as [`Self::grow`] does,
    /// or fewer, given back at once. For memory first counted at an
    /// estimate and then at what it turned out to be.
    ///
    /// # Errors
    /// As [`Self::grow`], when the count grows.
    pub fn resize(&mut self, bytes: usize, span: Span) -> Result<(), DynamicError> {
        if let Some(more) = bytes.checked_sub(self.bytes) {
            return self.grow(more, span);
        }
        let fewer = self.bytes - bytes;
        if let Some(interrupt) = &self.interrupt {
            interrupt.0.held.fetch_sub(fewer, Ordering::Relaxed);
            if let Some(share) = &interrupt.0.share {
                share.release(fewer);
            }
        }
        self.bytes = bytes;
        Ok(())
    }

    /// Counts `bytes` more if the query stays within its memory limit
    /// and the server's budget has room; otherwise counts nothing, leaves
    /// the query running and returns `false`. For memory a query can do
    /// without, such as an index that only saves time.
    pub fn try_grow(&mut self, bytes: usize) -> bool {
        let Some(interrupt) = &self.interrupt else {
            return true;
        };
        let used = interrupt.0.held.fetch_add(bytes, Ordering::Relaxed) + bytes;
        if interrupt.0.memory_limit.is_some_and(|limit| used > limit)
            || interrupt
                .0
                .share
                .as_ref()
                .is_some_and(|share| !share.try_hold(bytes))
        {
            interrupt.0.held.fetch_sub(bytes, Ordering::Relaxed);
            return false;
        }
        self.bytes += bytes;
        true
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(interrupt) = &self.interrupt {
            interrupt.0.held.fetch_sub(self.bytes, Ordering::Relaxed);
            if let Some(share) = &interrupt.0.share {
                share.release(self.bytes);
            }
        }
    }
}

/// How many bytes a query counts, before it parses XML text of `len`
/// bytes into a tree, for the memory parsing takes: the tree, which is
/// three and a half to six times the size of the text (more for many
/// small elements, less for long text), and the room its tables take
/// while they grow. Once the tree is built, the query counts the tree's
/// own size instead ([`urdr_xdm::TreeSource::heap_bytes`]). Text too
/// large for the query so fails before its memory is used.
#[must_use]
pub fn parse_estimate(len: usize) -> usize {
    len.saturating_mul(PARSE_FACTOR)
}

/// How many times the size of XML text [`parse_estimate`] counts. A TEI
/// dictionary's tree is about 4.6 times its text, and a 100 MB file of
/// records took at most 6.3 times its size while it was read in parts,
/// with the file itself.
pub const PARSE_FACTOR: usize = 5;

/// The estimated size of an item held in memory: the item itself plus the
/// text of a string-like atomic value. Nodes count only their handle, since
/// the tree they live in is held anyway.
#[must_use]
pub fn item_size(item: &Item) -> usize {
    match item {
        Item::Atomic(a) => atomic_size(a),
        _ => std::mem::size_of::<Item>(),
    }
}

/// [`item_size`] of an atomic value.
pub(crate) fn atomic_size(a: &AtomicValue) -> usize {
    std::mem::size_of::<Item>() + a.as_str().map_or(0, str::len)
}

/// Nodes a host reads as the query comes to them, instead of having
/// them all before it runs: the documents of a collection, or the nodes
/// an index found in them (decision `collection-pieces`).
///
/// The evaluator asks for them where it takes them one after the other,
/// and lets go of each when it has no more use for it, so a host that
/// drops a document once nothing holds a node of it needs memory for the
/// documents the query is at, not for the collection. The turns of a
/// divided loop ask from several threads at once (decision
/// `query-cores`), each for the nodes of its own turns, so each reads and
/// works on documents of its own.
///
/// The number of the nodes is known before any is read. What
/// [`read`](Self::read) gives must depend on the position alone, not on
/// when or on which thread it is asked, nor on what was read before: as
/// [`AvailableDocuments::doc_out_of_turn`] says for a document. A node
/// read twice is the same node.
pub trait LateItems: fmt::Debug + Send + Sync {
    /// How many nodes there are.
    fn len(&self) -> usize;

    /// Whether there are none.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The nodes from position `at` (from 0) on: at least one if there is
    /// one, and at most `most`, all of them in the document of the first.
    /// The nodes after them are not worked out, so a caller that wants
    /// more asks again.
    ///
    /// # Errors
    /// A document that cannot be read, or that takes the query over its
    /// memory limit.
    fn read(&self, at: usize, most: usize) -> Result<Vec<NodeHandle>, DynamicError>;
}

/// Index scan results the host supplies (the index hook of P1-02).
///
/// The host looks up the scans that `urdr_xq_plan::index_scans` and
/// `urdr_xq_plan::range_scans` list before evaluation starts, because the
/// evaluator never waits for storage. Path and range scans share one
/// numbering.
/// Results come as an iterator, so a host may later hand them out in
/// batches.
pub trait IndexResults: fmt::Debug + Send + Sync {
    /// The nodes of scan `id` in the document whose document node is
    /// `root`, in document order without duplicates; `None` if the host
    /// has no result for that scan and document, in which case the
    /// evaluator runs the scan's fallback instead. A range scan's nodes
    /// may include nodes outside its range: the filters above it decide.
    fn scan(
        &self,
        id: usize,
        root: &NodeHandle,
    ) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>>;

    /// The nodes of scan `id`, a scan that starts at a call of `fn:doc` or
    /// `fn:collection`, across all the documents that call returns, in
    /// document order without duplicates (decision `collection-reads`).
    /// `None` if the host has no result, in which case the evaluator runs
    /// the scan's fallback, which calls the function. The default has
    /// none.
    fn scan_source(&self, id: usize) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>> {
        let _ = id;
        None
    }

    /// The nodes [`scan_source`](Self::scan_source) stands for, for a
    /// host that reads their documents as the query comes to them
    /// ([`LateItems`]). Asked first: a host that has them here has none in
    /// `scan_source`. The default has none.
    fn scan_late(&self, id: usize) -> Option<Arc<dyn LateItems>> {
        let _ = id;
        None
    }

    /// How many nodes scan `id` stands for, when the query only counts
    /// them or asks whether there are any: when every place the scan
    /// occurs is the whole argument of `fn:count`, `fn:exists` or
    /// `fn:empty` (`urdr_xq_plan::counts_its_argument`), bare or under the
    /// one predicate its value key came from
    /// (`urdr_xq_plan::exact_scan`). For a bare scan that is how many
    /// nodes [`scan_source`](Self::scan_source) would give; for a scan
    /// under its predicate, how many of them the predicate keeps, which a
    /// host may only say when its index decides every one. A host can
    /// then count the nodes in its index without reading their documents;
    /// the evaluator asks for the number first and, given one, never asks
    /// for the nodes. For a scan the query never counts, only asks about
    /// with `fn:exists` or `fn:empty`, any number above zero stands for
    /// "some": a host may stop at the first node. `None` if the host has
    /// no count, in which case the evaluator asks
    /// [`scan_source`](Self::scan_source) and filters as usual. The
    /// default has none.
    fn scan_count(&self, id: usize) -> Option<usize> {
        let _ = id;
        None
    }

    /// The hits of full-text scan `id` (an `ft:search` the host's index
    /// answers, listed by `urdr_xq_plan::fulltext_scans`): the matching
    /// units with their scores, best first, ties in document order,
    /// without duplicates; at least the first `limit` of them when the
    /// scan shows a limit. An error if the index refused the query (a
    /// prefix matching too many words: `urdr:FTQY0001`). `None` if the
    /// host has no result, in which case the evaluator searches the nodes
    /// directly. The default has none.
    fn fulltext(&self, id: usize) -> Option<Result<Vec<(NodeHandle, f64)>, DynamicError>> {
        let _ = id;
        None
    }

    /// How many hits full-text scan `id` has, when the query only counts
    /// them or asks whether there are any: when it is the argument of
    /// `fn:count`, `fn:exists` or `fn:empty`, wherever it occurs. The same
    /// hits as [`fulltext`](Self::fulltext) would give, before the `limit`
    /// option, so a host can count them in its index without reading the
    /// nodes. `None` if the host has no count, in which case the evaluator
    /// asks [`fulltext`](Self::fulltext). The default has none.
    fn fulltext_count(&self, id: usize) -> Option<Result<usize, DynamicError>> {
        let _ = id;
        None
    }

    /// Called when the query has used every hit [`fulltext`](Self::fulltext)
    /// gave for full-text scan `id` and asks for the next one, unless the
    /// scan's `limit` option cut them first. A host that gave only the
    /// best few hits learns that the query may need more: it can run the
    /// query again with all of them. The evaluator stops pulling hits as
    /// soon as the query has what it needs (`[position() le N]` stops
    /// after `N` items), so a query that finds enough among the first few
    /// never calls it. The default does nothing.
    fn fulltext_ran_out(&self, id: usize) {
        let _ = id;
    }
}

/// The available documents and collections of the dynamic context, as the
/// host supplies them (XPath 3.1, section 2.1.2). URIs are compared as
/// written; the host decides what they name (for the engine, decision
/// `collection-uris`). Each method answers from what the host read before
/// the query started: the evaluator never waits for storage.
///
/// Errors carry no source span; the evaluator adds the call's.
pub trait AvailableDocuments: fmt::Debug + Send + Sync {
    /// The document node `fn:doc(uri)` returns. The same URI must give the
    /// same node every time within a query.
    ///
    /// # Errors
    /// `FODC0002` if there is no such document or it cannot be read, or
    /// `FODC0005` if `uri` is not a valid document name.
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError>;

    /// The node [`doc`](Self::doc) gives for `uri`, if the host has it
    /// at hand: it reads nothing, makes nothing and notes nothing to
    /// answer, and `doc` would give this same node now. `None` otherwise
    /// (the default), also where `doc` would fail.
    ///
    /// A turn of a divided loop that runs beside others asks this first
    /// (decision `query-cores`): given the node, it does not wait until
    /// the turns before it have ended, as it must before it calls `doc`.
    /// So this is called from any thread of a run, also while another
    /// thread is inside `doc`. A document is at hand only if it was read
    /// before the query began, or by a call of `doc` that has returned:
    /// those calls are made where one thread would make them, so a
    /// document at hand is one that a single thread would have by now,
    /// or they are made out of turn by a host for which that makes no
    /// difference ([`doc_out_of_turn`](Self::doc_out_of_turn)).
    /// A wrapper that makes its own node of each document, or notes
    /// which were asked for, passes this on only for the documents it
    /// has made or noted already.
    fn doc_at_hand(&self, uri: &str) -> Option<NodeHandle> {
        let _ = uri;
        None
    }

    /// Whether [`doc`](Self::doc) and [`doc_available`](Self::doc_available)
    /// may be called for `uri` by a turn of a divided loop that has not
    /// waited for the turns before it (decision `query-cores`): `false`
    /// by default, and the evaluator then makes those calls where one
    /// thread would make them, one turn after the other.
    ///
    /// A host that answers `true` promises that a call for `uri` gives
    /// the same, and leaves the same behind, whenever it is made and on
    /// whichever thread of the run, also while other threads are inside
    /// calls for this or other URIs:
    /// - the same URI gives the same node to every thread, read once;
    /// - where the document stands among the other trees of the query,
    ///   and the names `fn:generate-id` gives its nodes, do not depend
    ///   on which document was asked for first: the tree has a place
    ///   made from its name (`urdr_xdm::Place::named`), not a number
    ///   taken when it was read;
    /// - reading it is not counted as a tree the reading thread made
    ///   (`urdr_xdm::TreeId::made_here`), nor by the scope of places
    ///   that thread is in.
    ///
    /// Then the turns of a loop that each open a document of their own
    /// read them at the same time. A turn that would not have run on one
    /// thread, because an earlier one fails, may have read its document
    /// by then: the host must not mind a read whose result is dropped.
    fn doc_out_of_turn(&self, uri: &str) -> bool {
        let _ = uri;
        false
    }

    /// Whether `fn:doc(uri)` would return a document.
    fn doc_available(&self, uri: &str) -> bool {
        self.doc(uri).is_ok()
    }

    /// The nodes of collection `uri`, or of the default collection for
    /// `None`, as `fn:collection` returns them, in document order.
    ///
    /// # Errors
    /// `FODC0002` if there is no such collection, or no default one;
    /// `FODC0004` if `uri` is not a valid collection name.
    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError>;

    /// The items of collection `uri` (the default one for `None`), as
    /// `fn:collection` returns them. XPath 3.1 lets a collection hold any
    /// items, such as maps parsed from JSON; the default is the nodes
    /// [`AvailableDocuments::collection`] returns.
    ///
    /// # Errors
    /// As for [`AvailableDocuments::collection`].
    fn collection_items(&self, uri: Option<&str>) -> Result<Vec<Item>, DynamicError> {
        Ok(self.collection(uri)?.into_iter().map(Item::Node).collect())
    }

    /// The items [`collection_items`](Self::collection_items) would give,
    /// for a host that reads the documents of collection `uri` as the
    /// query comes to them ([`LateItems`]). The evaluator asks this first
    /// where it takes the items one after the other, and the other two
    /// where it needs all of them at once, so a host answers those too.
    /// `None` if the host has the items or cannot say (the default).
    fn collection_late(&self, uri: Option<&str>) -> Option<Arc<dyn LateItems>> {
        let _ = uri;
        None
    }

    /// How many items [`collection_items`](Self::collection_items) would
    /// give for collection `uri` (the default one for `None`), for a
    /// call of `fn:collection` that is the whole argument of `fn:count`,
    /// `fn:exists` or `fn:empty` (`urdr_xq_plan::counts_its_argument`):
    /// the evaluator asks for the number first and, given one, never asks
    /// for the items, so a host need not have read the documents. `None`
    /// if the host cannot say without them (the default), in which case
    /// the evaluator counts the items. A host that answers here may have
    /// left the documents unread, so a wrapper around it has to pass this
    /// method on: with the default, the evaluator would ask for items the
    /// host never read.
    ///
    /// # Errors
    /// As for [`AvailableDocuments::collection`].
    fn collection_count(&self, uri: Option<&str>) -> Option<Result<usize, DynamicError>> {
        let _ = uri;
        None
    }

    /// The URIs of the documents of collection `uri` (the default one for
    /// `None`), as `fn:uri-collection` returns them: each one `fn:doc`
    /// accepts.
    ///
    /// # Errors
    /// As for [`AvailableDocuments::collection`].
    fn uri_collection(&self, uri: Option<&str>) -> Result<Vec<String>, DynamicError>;

    /// The text of the resource `uri`, decoded with `encoding` when it is
    /// given and the resource does not declare one, for
    /// `fn:unparsed-text` and `fn:json-doc`. A relative URI has already
    /// been resolved against the static base URI, if the query has one.
    ///
    /// # Errors
    /// `FOUT1170` if the resource cannot be read (the default: no text
    /// resources), or `FOUT1190` if it cannot be decoded.
    fn unparsed_text(&self, uri: &str, encoding: Option<&str>) -> Result<String, DynamicError> {
        let _ = encoding;
        Err(DynamicError::w3c(
            "FOUT1170",
            format!("there is no text resource '{uri}'"),
            urdr_xq_plan::Span::default(),
        ))
    }

    /// The bytes of the resource `uri`, undecoded, for `fn:json-doc`,
    /// which decodes them itself. The default reads the resource with
    /// [`AvailableDocuments::unparsed_text`] and gives its UTF-8 bytes.
    ///
    /// # Errors
    /// `FOUT1170` if the resource cannot be read.
    fn resource_bytes(&self, uri: &str) -> Result<Vec<u8>, DynamicError> {
        self.unparsed_text(uri, None).map(String::into_bytes)
    }

    /// What is at the absolute path `path`, for the EXPath File functions
    /// (`file:exists`, `file:size` and the like), or `None` if nothing is
    /// there. The default opens no files.
    ///
    /// # Errors
    /// `file:io-error` if the path may not be used or cannot be read.
    fn file_entry(&self, path: &std::path::Path) -> Result<Option<FileEntry>, DynamicError> {
        Err(no_files(path))
    }

    /// The entries of the folder `path`, sorted by name, for `file:list`
    /// and its relatives.
    ///
    /// # Errors
    /// `file:no-dir` if `path` is not a folder, `file:io-error` as for
    /// [`AvailableDocuments::file_entry`].
    fn file_list(&self, path: &std::path::Path) -> Result<Vec<FileEntry>, DynamicError> {
        Err(no_files(path))
    }

    /// The bytes of the file `path`, for `file:read-binary`.
    ///
    /// # Errors
    /// `file:not-found`, `file:is-dir`, or `file:io-error` as for
    /// [`AvailableDocuments::file_entry`]; `urdr:LIMT0001` past the query's
    /// memory limit.
    fn file_bytes(&self, path: &std::path::Path) -> Result<Vec<u8>, DynamicError> {
        Err(no_files(path))
    }

    /// The text of the file `path` in `encoding`, for `file:read-text`:
    /// bytes that do not decode, and characters XML cannot hold, become
    /// U+FFFD with `fallback`, else they are an error.
    ///
    /// # Errors
    /// As [`AvailableDocuments::file_bytes`]; `file:unknown-encoding` for
    /// an encoding the host does not know, and `file:io-error` for text
    /// that does not decode.
    fn file_text(
        &self,
        path: &std::path::Path,
        encoding: &str,
        fallback: bool,
    ) -> Result<String, DynamicError> {
        let _ = (encoding, fallback);
        Err(no_files(path))
    }

    /// Writes `data` to the file `path` at once, replacing what it held or
    /// after it with `append`, for `file:write` and its relatives.
    ///
    /// # Errors
    /// `file:no-dir` if its folder does not exist, `file:is-dir` if it is
    /// a folder, `file:unknown-encoding`, or `file:io-error` if the path
    /// is not open for writing or writing fails.
    fn file_write(
        &self,
        path: &std::path::Path,
        data: FileData<'_>,
        append: bool,
    ) -> Result<(), DynamicError> {
        let _ = (data, append);
        Err(no_files(path))
    }

    /// Creates the folder `path` and the folders above it that are
    /// missing, for `file:create-dir`.
    ///
    /// # Errors
    /// `file:exists` if a file is in the way, `file:io-error` as for
    /// [`AvailableDocuments::file_write`].
    fn file_create_dir(&self, path: &std::path::Path) -> Result<(), DynamicError> {
        Err(no_files(path))
    }

    /// Deletes the file or folder `path`, a folder that is not empty only
    /// with `recursive`, for `file:delete`.
    ///
    /// # Errors
    /// `file:not-found`, `file:is-dir` for a folder that is not empty, or
    /// `file:io-error` as for [`AvailableDocuments::file_write`].
    fn file_delete(&self, path: &std::path::Path, recursive: bool) -> Result<(), DynamicError> {
        let _ = recursive;
        Err(no_files(path))
    }

    /// Moves the file or folder `from` to `to`, or into `to` if that is a
    /// folder, for `file:move`.
    ///
    /// # Errors
    /// `file:not-found`, `file:no-dir`, or `file:io-error` as for
    /// [`AvailableDocuments::file_write`].
    fn file_move(&self, from: &std::path::Path, to: &std::path::Path) -> Result<(), DynamicError> {
        let _ = to;
        Err(no_files(from))
    }
}

/// What [`AvailableDocuments::file_write`] writes.
#[derive(Clone, Copy, Debug)]
pub enum FileData<'a> {
    /// These bytes.
    Bytes(&'a [u8]),
    /// This text, encoded in the named encoding.
    Text {
        /// The text.
        text: &'a str,
        /// The encoding's name, such as `UTF-8`.
        encoding: &'a str,
    },
}

/// One file or folder, as [`AvailableDocuments::file_entry`] and
/// [`AvailableDocuments::file_list`] give it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Its name, without its folder.
    pub name: String,
    /// A folder.
    pub folder: bool,
    /// A plain file. An entry that is neither is a device, pipe or socket.
    pub file: bool,
    /// Reached through a symbolic link: `file:list` does not go into such
    /// a folder, so a link cannot make it go round in circles.
    pub link: bool,
    /// Its size in bytes.
    pub size: u64,
    /// When it was last changed, in nanoseconds since 1970-01-01 UTC, if
    /// known.
    pub modified: Option<i128>,
}

fn no_files(path: &std::path::Path) -> DynamicError {
    DynamicError::file(
        "io-error",
        format!(
            "cannot use {}: no files are open to this query",
            path.display()
        ),
        Span::default(),
    )
}

/// A lazy stream of result items. Errors end the stream.
pub type Items<'a> = Box<dyn Iterator<Item = Result<Item, DynamicError>> + 'a>;

/// Runs a plan. Nothing is evaluated until the first item is pulled.
pub fn evaluate<'a>(plan: &'a Op, context: &'a DynamicContext) -> Items<'a> {
    eval::run(plan, context)
}

/// Runs a plan to completion and atomizes the result, as for the key of a
/// declared index.
///
/// # Errors
/// The first dynamic error, or `FOTY0013` for a map or function item.
pub fn evaluate_atomized(
    plan: &Op,
    context: &DynamicContext,
) -> Result<Vec<urdr_xdm::AtomicValue>, DynamicError> {
    eval::atomize_all(evaluate(plan, context), plan.span)
}

/// Runs an updating query (XQuery Update) to completion: returns its
/// result and the pending update list its updating expressions made. The
/// list is not applied: the host checks and applies it
/// ([`urdr_xq_update::apply`] for in-memory trees), so a query that fails
/// changes nothing. [`evaluate`] runs the same plan but drops the list.
///
/// # Errors
/// The first dynamic error.
pub fn evaluate_updating(
    plan: &Op,
    context: &DynamicContext,
) -> Result<(Sequence, urdr_xq_update::PendingUpdates), DynamicError> {
    let pending = std::rc::Rc::default();
    let (items, _held) = eval::run_collected(plan, context, std::rc::Rc::clone(&pending))?;
    Ok((Sequence::from(items), pending.take()))
}

/// Runs a plan to completion and builds its result into a new document
/// node with the base URI `base_uri`: the node that `document { $value }`
/// makes of the result of [`evaluate_to_sequence`], under
/// `construction preserve` and `copy-namespaces preserve, inherit`. The
/// nodes the query constructs for the result are built straight into the
/// document where they would be built and then copied (see
/// `docs/query/evaluation.md`, node constructors), so a host that wants a
/// result tree, as XSLT does, does not pay for that copy.
///
/// # Errors
/// The first dynamic error. An item that cannot be added is found when
/// it comes, before the items after it are computed. A map or function
/// item in the result is `SENR0001`; an attribute or namespace node is
/// `XPTY0004` with a message that starts with [`RESULT_CONTENT`].
pub fn evaluate_to_document(
    plan: &Op,
    context: &DynamicContext,
    base_uri: Option<&str>,
) -> Result<Sequence, DynamicError> {
    let document = eval::run_document(plan, context, base_uri)?;
    Ok(Sequence::from(vec![document]))
}

/// A run that has ended and is kept, so that the function items it made
/// can still be called ([`evaluate_kept`]).
///
/// A function item that runs a program's code (a reference to a declared
/// function, an inline function, and partial applications and coerced
/// items of them) can be called only where its program is: in the run
/// that made it. While a `KeptRun` lives, any run on any thread can call
/// the items of that run as well. Such a call runs inside the kept run:
/// with the dynamic context it had (its documents, its permissions, its
/// stop signal and limits), with its global variables as they are, each
/// with one value for every thread, and with the calling thread's count
/// of nested calls there carried on from the caller's.
///
/// Dropping it ends that, on whichever thread it is dropped: a call then
/// fails with `XPTY0004`, as it does for any run that was not kept. A
/// function item holds no reference to its run, so the items of a kept
/// run may be held anywhere, by the run itself too, without keeping it
/// alive.
///
/// Several threads may call into one kept run at the same time. Each has
/// tables of its own for what it works out on the way; a variable no one
/// has read yet, or a result of a `memo` function, may then be computed
/// by more than one of them, and the first value kept is the one all of
/// them get. A thread that called into a run holds its own tables for it
/// until the run is dropped and the thread next starts a run or calls
/// into a kept one, or ends.
#[derive(Debug)]
#[must_use = "the run's function items can be called only while this lives"]
pub struct KeptRun(#[allow(dead_code)] std::sync::Arc<eval::Kept>);

/// Runs a plan to completion and collects the result, like
/// [`evaluate_to_sequence`], and keeps the run: the function items in the
/// result, or handed out by the run in any other way, can be called for
/// as long as the returned [`KeptRun`] lives.
///
/// The run holds on to `plan` and `context`, and to everything it has
/// computed (the values of its global variables, its indexes over
/// sequences, the runs it keeps itself), until the `KeptRun` is dropped.
/// So keep a run only where its result may hold a function: the
/// transformation behind `fn:transform` with raw delivery, a static
/// expression of a stylesheet whose value a later one reads.
///
/// # Errors
/// The first dynamic error; nothing is kept then.
pub fn evaluate_kept(
    plan: std::sync::Arc<Op>,
    context: DynamicContext,
) -> Result<(Sequence, KeptRun), DynamicError> {
    eval::run_kept(plan, context)
}

/// Runs a plan to completion and collects the result.
///
/// # Errors
/// The first dynamic error.
pub fn evaluate_to_sequence(plan: &Op, context: &DynamicContext) -> Result<Sequence, DynamicError> {
    let (items, _held) = eval::run_collected(plan, context, std::rc::Rc::default())?;
    Ok(Sequence::from(items))
}
