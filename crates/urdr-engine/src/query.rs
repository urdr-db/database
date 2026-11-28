//! Query requests and serialized results.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The language a query is written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QueryLanguage {
    /// XQuery (the default).
    #[default]
    XQuery,
    /// XPath.
    XPath,
}

/// The Serialization 3.1 output method for result items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputMethod {
    /// `xml` (the default).
    #[default]
    Xml,
    /// `json`.
    Json,
    /// `adaptive`.
    Adaptive,
    /// `text`.
    Text,
    /// `html`.
    Html,
    /// `xhtml`.
    Xhtml,
}

/// One item of a value bound to an external variable.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `xs:string`.
    String(String),
    /// `xs:integer` in the signed 64-bit range.
    Integer(i64),
    /// `xs:double`.
    Double(f64),
    /// `xs:boolean`.
    Boolean(bool),
    /// Any other atomic type: type name and lexical form.
    Atomic {
        /// The type as an EQName or prefixed name.
        type_name: String,
        /// The lexical form.
        lexical: String,
    },
    /// A well-formed XML document, bound as a document node.
    Xml(String),
    /// A JSON text, bound as by `fn:parse-json`.
    Json(String),
}

/// A query and how to run it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueryRequest {
    /// The query text.
    pub query: String,
    /// Its language.
    pub language: QueryLanguage,
    /// Language version such as `"3.1"`; empty for the default. A version
    /// declaration in the prolog takes precedence.
    pub language_version: String,
    /// External variables: namespace URI (empty for none), local name and
    /// value (a sequence of items).
    pub variables: Vec<(String, String, Vec<Value>)>,
    /// Output method for result items, when the caller chooses one: it
    /// then wins over the query's `declare option output:method`. `None`
    /// keeps the query's method, or `xml` when it declares none (decision
    /// `output-precedence`).
    pub output_method: Option<OutputMethod>,
    /// Further serialization parameters, by name as in Serialization 3.1,
    /// in order; later ones win, and all win over the query's declarations.
    pub output_parameters: Vec<(String, String)>,
    /// Time limit for evaluating the query, in milliseconds; 0 for none
    /// (decision 45). A query that runs longer fails with `urdr:TIME0001`.
    /// Serializing results, and waiting for the caller to pull them, does
    /// not count. The engine's [`QueryLimits::time`] still applies: a
    /// request can only shorten it.
    pub timeout_ms: u32,
    /// The stored document that is the query's initial context item, if
    /// any: `//lemma` then searches that document.
    pub context: Option<DocumentRef>,
    /// The implicit timezone for this query, in minutes east of UTC
    /// (-840 to 840): the timezone a date or time written without one is
    /// taken to be in, and the one `fn:current-dateTime` reports. `None`
    /// uses the engine's ([`crate::Engine::with_implicit_timezone`]),
    /// which is UTC unless set (decision `implicit-timezone`).
    pub implicit_timezone: Option<i16>,
    /// Most threads the query runs the turns of its loops on; 0 for the
    /// engine's number (decision `query-cores`). The engine's
    /// [`QueryLimits::cores`] still applies: a request can ask for
    /// fewer threads, never for more. The result is the same for every
    /// number.
    pub cores: u32,
}

/// Reads a timezone offset written as `Z`, `+hh:mm` or `-hh:mm`, such as
/// `+01:00`, into minutes east of UTC.
///
/// # Errors
/// The text is not such an offset, or is beyond 14 hours either way.
pub fn parse_timezone(text: &str) -> Result<i16, String> {
    let bad = || format!("{text:?} is not a timezone offset such as +01:00, -05:00 or Z");
    let t = text.trim();
    if t == "Z" {
        return Ok(0);
    }
    let (sign, rest) = match t.as_bytes().first() {
        Some(b'+') => (1, &t[1..]),
        Some(b'-') => (-1, &t[1..]),
        _ => return Err(bad()),
    };
    let (h, m) = rest.split_once(':').ok_or_else(bad)?;
    if h.len() != 2 || m.len() != 2 || !(h.bytes().chain(m.bytes())).all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let (h, m): (i16, i16) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if m > 59 || h * 60 + m > 14 * 60 {
        return Err(bad());
    }
    Ok(sign * (h * 60 + m))
}

/// Checks that `minutes` is a timezone offset XQuery allows.
pub(crate) fn check_timezone(minutes: i16) -> Result<i16, crate::EngineError> {
    if (-840..=840).contains(&minutes) {
        Ok(minutes)
    } else {
        let mut e = crate::EngineError::query(
            crate::W3C_ERRORS,
            "FODT0003",
            format!("{minutes} minutes is not a valid timezone; it must be within 14 hours of UTC"),
            (0, 0),
        );
        e.span = None;
        Err(e)
    }
}

/// A stored document, named by its database and its path in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentRef {
    /// The database.
    pub database: String,
    /// The document's path, such as `haller/1.xml`.
    pub path: String,
}

/// The kind of a result item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum ItemKind {
    Document,
    Element,
    Attribute,
    Text,
    Comment,
    ProcessingInstruction,
    Namespace,
    Atomic,
    Map,
    Array,
    Function,
}

/// One result item, serialized on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerializedItem {
    /// What kind of item it is.
    pub kind: ItemKind,
    /// For atomic values, the type as a prefixed name such as `xs:integer`.
    pub type_name: Option<String>,
    /// The serialized item.
    pub data: Vec<u8>,
}

/// Lets another thread stop a running request.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// The shared flag, for the evaluator to watch.
    pub(crate) fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }

    /// Asks the request to stop.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether [`CancelToken::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Limits that apply to every query of an engine, whatever the request
/// asks (decision 64). `None` means no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueryLimits {
    /// Most bytes a query may hold at once while it evaluates: the items
    /// it materializes, estimated roughly (see `urdr_xq_exec::item_size`),
    /// the files it reads, and each XML tree it parses (`fn:doc` of a
    /// file, `fn:parse-xml`, an XML variable or parameter) at the tree's
    /// own size, about four to six times its text. A query over it
    /// fails with `urdr:LIMT0001`. All queries together are bounded by
    /// [`crate::Engine::with_query_memory_budget`].
    pub memory: Option<usize>,
    /// Most bytes of serialized results a query may return. The item that
    /// would take the total over it fails with `urdr:LIMT0002` instead.
    pub result_size: Option<u64>,
    /// Longest a query or transformation may evaluate (security report
    /// M2). A request's own `timeout_ms` can shorten it, never lengthen
    /// it; one that runs longer fails with `urdr:TIME0001`.
    pub time: Option<Duration>,
    /// Most threads a query or transformation runs the turns of its
    /// loops on (decision `query-cores`). `None`, the default, is what
    /// the evaluator takes when nobody set a number
    /// (`urdr_xq_exec::default_cores`): the machine's cores, at most
    /// four. One is one thread. The result is the same for every number.
    /// Each thread counts [`QueryLimits::memory`] as one alone would, so
    /// a query on several threads can hold that many times the limit;
    /// the threads of all queries together are capped by
    /// [`crate::Engine::with_query_helper_threads`], and their memory by
    /// [`crate::Engine::with_query_memory_budget`].
    pub cores: Option<NonZeroUsize>,
}

impl QueryLimits {
    /// The threads a query may use: [`QueryLimits::cores`], or the
    /// evaluator's default where none was set. `None` only where the
    /// machine cannot say how many cores it has; a query then runs on
    /// one thread.
    #[must_use]
    pub fn threads(&self) -> Option<NonZeroUsize> {
        self.cores.or_else(urdr_xq_exec::default_cores)
    }

    /// The threads a request that asked for `asked` (0 for the engine's
    /// number) may use: the fewer of what it asked for and
    /// [`QueryLimits::threads`]. A request can lower the number, never
    /// raise it.
    #[must_use]
    pub fn threads_for(&self, asked: u32) -> Option<NonZeroUsize> {
        let most = self.threads()?;
        let asked = NonZeroUsize::new(usize::try_from(asked).unwrap_or(usize::MAX));
        Some(asked.map_or(most, |asked| asked.min(most)))
    }

    /// When a request started at `started` with `timeout_ms` (0 for none)
    /// must stop: the earlier of its own limit and [`QueryLimits::time`].
    #[must_use]
    pub fn deadline(&self, started: Instant, timeout_ms: u32) -> Option<Instant> {
        let asked = (timeout_ms > 0).then(|| Duration::from_millis(u64::from(timeout_ms)));
        let limit = match (asked, self.time) {
            (Some(a), Some(t)) => a.min(t),
            (a, t) => a.or(t)?,
        };
        Some(started + limit)
    }
}
