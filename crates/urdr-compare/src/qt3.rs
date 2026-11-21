//! BaseX and eXist-db as QT3 processors, for reference lines next to
//! Urdr's QT3 pass rates (decision `qt3-references`).
//!
//! The QT3 runner (`urdr-qt3-runner`) drives every engine: the same pinned
//! catalog, the same dependency filter (Urdr's feature list) and the same
//! grading code. [`RemoteProcessor`] sends each test to a server as one
//! *harness query* that
//!
//! 1. evaluates the test query with the engine's own dynamic evaluation
//!    (`xquery:eval` in BaseX, `util:eval` in eXist-db), with the
//!    environment's documents and parameters bound and its static base URI
//!    set;
//! 2. encodes the result as XML with each item's type (atomic values as
//!    their most specific built-in type and lexical form, nodes serialized,
//!    maps and arrays member by member), which [`decode`] turns back into
//!    an XDM sequence, so `assert-eq`, `assert-deep-eq`,
//!    `assert-permutation` and `assert-xml` are graded by the same Rust code
//!    as Urdr's results;
//! 3. evaluates the expected values and the free-form `assert` and
//!    `assert-type` checks on the same engine, as Urdr's runner evaluates
//!    them on Urdr's engine.
//!
//! Tests with serialization assertions also run the test query directly,
//! so the engine applies the query's own output declarations.
//!
//! What the harness cannot set up on a server (collections, library
//! modules mapped by the catalog, environment decimal formats, resources
//! or documents known only by a URI that is not their file's location) is
//! reported as "not supported" with a reason starting `harness:`. Those
//! tests fail, as for Urdr, and the reports count them separately, so a
//! gap in this harness is never mistaken for a gap in the engine.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use urdr_qt3_runner::urdr::compare;
use urdr_qt3_runner::{
    Assertion, Execution, Expected, Processor, QueryValue, TestRequest, UrdrProcessor,
};
use urdr_xdm::{AtomicType, AtomicValue, FunctionItem, Item, NodeHandle, NodeKind, Sequence};
use urdr_xml_parse::ParseOptions;
use urdr_xml_parse::tree::parse_tree;
use urdr_xml_serialize::Params;

use crate::{Error, string_literal};

/// The prefix of every reason for a test the harness could not set up.
pub const HARNESS_GAP: &str = "harness:";

/// The namespace of the harness's own errors.
const HARNESS_NS: &str = "urn:urdr-harness";

/// The W3C error namespace.
const ERR_NS: &str = "http://www.w3.org/2005/xqt-errors";

/// How each engine evaluates a query string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// BaseX: `xquery:eval($query, $bindings, $options)`.
    BaseX,
    /// eXist-db: `util:eval` and `util:eval-with-context`.
    Exist,
}

/// A server that runs XQuery and returns the serialized result.
pub trait Engine {
    /// The name in reports, such as `BaseX 13.0`.
    fn name(&self) -> String;
    /// How the engine evaluates query strings.
    fn dialect(&self) -> Dialect;
    /// Runs `query` and returns its serialized result, or the error the
    /// server reported.
    ///
    /// # Errors
    /// The query failed or the server could not be reached.
    fn query(&mut self, query: &str) -> Result<String, Error>;
    /// Starts a fresh session, after an answer that did not belong to its
    /// question. Nothing by default.
    ///
    /// # Errors
    /// If the server cannot be reached again.
    fn reset(&mut self) -> Result<(), Error> {
        Ok(())
    }
}

/// A BaseX session that can log in again.
#[derive(Debug)]
pub struct BaseXEngine {
    address: String,
    user: String,
    password: String,
    session: crate::basex::BaseX,
}

impl BaseXEngine {
    /// Connects to `host:port` and logs in.
    ///
    /// # Errors
    /// If the server cannot be reached or refuses the login.
    pub fn connect(address: &str, user: &str, password: &str) -> Result<Self, Error> {
        Ok(Self {
            address: address.to_owned(),
            user: user.to_owned(),
            password: password.to_owned(),
            session: crate::basex::BaseX::connect(address, user, password, "qt3")?,
        })
    }
}

impl Engine for BaseXEngine {
    fn name(&self) -> String {
        "BaseX".into()
    }

    fn dialect(&self) -> Dialect {
        Dialect::BaseX
    }

    fn query(&mut self, query: &str) -> Result<String, Error> {
        let (result, _) = self.session.command(&format!("XQUERY {query}"))?;
        Ok(String::from_utf8_lossy(&result).into_owned())
    }

    fn reset(&mut self) -> Result<(), Error> {
        self.session =
            crate::basex::BaseX::connect(&self.address, &self.user, &self.password, "qt3")?;
        Ok(())
    }
}

impl Engine for crate::exist::Exist {
    fn name(&self) -> String {
        "eXist-db".into()
    }

    fn dialect(&self) -> Dialect {
        Dialect::Exist
    }

    fn query(&mut self, query: &str) -> Result<String, Error> {
        self.xquery(query)
    }

    /// Waits up to three minutes for the server to answer again: a query
    /// that exhausts its memory can take the server down, and the
    /// container restarts it.
    fn reset(&mut self) -> Result<(), Error> {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(180);
        loop {
            match self.xquery("1") {
                Ok(_) => return Ok(()),
                Err(e) if std::time::Instant::now() > until => return Err(e),
                Err(_) => std::thread::sleep(std::time::Duration::from_secs(2)),
            }
        }
    }
}

/// Encodes items as XML with their types (portable XQuery 3.1). Payload
/// text holding characters XML cannot carry unchanged (control
/// characters, carriage returns) is sent as code points.
const ENCODER: &str = r#"
declare function local:type($a as xs:anyAtomicType) as xs:string {
  if ($a instance of xs:untypedAtomic) then 'untypedAtomic'
  else if ($a instance of xs:ENTITY) then 'ENTITY'
  else if ($a instance of xs:IDREF) then 'IDREF'
  else if ($a instance of xs:ID) then 'ID'
  else if ($a instance of xs:NCName) then 'NCName'
  else if ($a instance of xs:Name) then 'Name'
  else if ($a instance of xs:NMTOKEN) then 'NMTOKEN'
  else if ($a instance of xs:language) then 'language'
  else if ($a instance of xs:token) then 'token'
  else if ($a instance of xs:normalizedString) then 'normalizedString'
  else if ($a instance of xs:string) then 'string'
  else if ($a instance of xs:anyURI) then 'anyURI'
  else if ($a instance of xs:boolean) then 'boolean'
  else if ($a instance of xs:positiveInteger) then 'positiveInteger'
  else if ($a instance of xs:negativeInteger) then 'negativeInteger'
  else if ($a instance of xs:nonPositiveInteger) then 'nonPositiveInteger'
  else if ($a instance of xs:unsignedByte) then 'unsignedByte'
  else if ($a instance of xs:unsignedShort) then 'unsignedShort'
  else if ($a instance of xs:unsignedInt) then 'unsignedInt'
  else if ($a instance of xs:unsignedLong) then 'unsignedLong'
  else if ($a instance of xs:nonNegativeInteger) then 'nonNegativeInteger'
  else if ($a instance of xs:byte) then 'byte'
  else if ($a instance of xs:short) then 'short'
  else if ($a instance of xs:int) then 'int'
  else if ($a instance of xs:long) then 'long'
  else if ($a instance of xs:integer) then 'integer'
  else if ($a instance of xs:decimal) then 'decimal'
  else if ($a instance of xs:float) then 'float'
  else if ($a instance of xs:double) then 'double'
  else if ($a instance of xs:dayTimeDuration) then 'dayTimeDuration'
  else if ($a instance of xs:yearMonthDuration) then 'yearMonthDuration'
  else if ($a instance of xs:duration) then 'duration'
  else if ($a instance of xs:dateTime) then 'dateTime'
  else if ($a instance of xs:date) then 'date'
  else if ($a instance of xs:time) then 'time'
  else if ($a instance of xs:gYearMonth) then 'gYearMonth'
  else if ($a instance of xs:gYear) then 'gYear'
  else if ($a instance of xs:gMonthDay) then 'gMonthDay'
  else if ($a instance of xs:gDay) then 'gDay'
  else if ($a instance of xs:gMonth) then 'gMonth'
  else if ($a instance of xs:hexBinary) then 'hexBinary'
  else if ($a instance of xs:base64Binary) then 'base64Binary'
  else if ($a instance of xs:NOTATION) then 'NOTATION'
  else 'anyAtomicType'
};
declare function local:txt($s as xs:string) as item() {
  let $c := string-to-codepoints($s)
  return if (exists(($c[. lt 32 and . ne 9 and . ne 10], $c[. ge 127 and . le 159])))
    then attribute c { string-join(for $x in $c return string($x), ' ') }
    else text { $s }
};
declare function local:enc($items as item()*) as element()* {
  for $i in $items return
  if ($i instance of map(*)) then
    <m>{ for $k in map:keys($i) return <e>{ local:enc($k) }<v>{ local:enc($i($k)) }</v></e> }</m>
  else if ($i instance of array(*)) then
    <y>{ for $p in 1 to array:size($i) return <v>{ local:enc($i($p)) }</v> }</y>
  else if ($i instance of function(*)) then <f/>
  else if ($i instance of document-node()) then <n k="d">{ local:txt(serialize($i)) }</n>
  else if ($i instance of element()) then <n k="e">{ local:txt(serialize($i)) }</n>
  else if ($i instance of attribute()) then
    <n k="a" u="{ namespace-uri($i) }" l="{ local-name($i) }"
       p="{ prefix-from-QName(node-name($i)) }">{ local:txt(string($i)) }</n>
  else if ($i instance of text()) then <n k="t">{ local:txt(string($i)) }</n>
  else if ($i instance of comment()) then <n k="c">{ local:txt(string($i)) }</n>
  else if ($i instance of processing-instruction()) then
    <n k="p" l="{ local-name($i) }">{ local:txt(string($i)) }</n>
  else if ($i instance of node()) then <n k="x"/>
  else if ($i instance of xs:QName) then
    <a t="QName" u="{ namespace-uri-from-QName($i) }" p="{ prefix-from-QName($i) }">{
      local-name-from-QName($i) }</a>
  else <a t="{ local:type($i) }">{ local:txt(string($i)) }</a>
};
declare function local:err($code as xs:QName?, $description as xs:string?) as element() {
  <error u="{ namespace-uri-from-QName($code) }" l="{ local-name-from-QName($code) }">{
    local:txt(string($description)) }</error>
};
"#;

/// Everything a harness query needs from one test.
#[derive(Debug, Default)]
struct Plan {
    /// The test query, with any declarations the engine needs inserted.
    query: String,
    /// Static base URI, if the test has one.
    base_uri: Option<String>,
    /// `declare namespace` lines for the environment's namespaces.
    namespaces: String,
    /// The same without `output`, which the harness declares itself.
    harness_namespaces: String,
    /// XQuery expression for the context item.
    context: Option<String>,
    /// (namespace URI, local name, XQuery expression) of bound variables.
    variables: Vec<(String, String, String)>,
    /// Free-form checks with `$result` bound (`assert`, `assert-type`).
    checks: Vec<String>,
    /// Expected values to evaluate (`assert-eq`, `assert-deep-eq`,
    /// `assert-permutation`).
    expected: Vec<String>,
    /// Whether the test needs the engine's own serialization.
    serializes: bool,
}

/// What came back for one test.
#[derive(Debug)]
pub struct RemoteValue {
    value: urdr_qt3_runner::urdr::UrdrValue,
    checks: HashMap<String, Result<bool, String>>,
    expected: HashMap<String, Result<Sequence, String>>,
    serialized: Option<Result<String, String>>,
}

impl QueryValue for RemoteValue {
    fn count(&self) -> usize {
        self.value.count()
    }

    fn as_boolean(&self) -> Option<bool> {
        self.value.as_boolean()
    }

    fn string_value(&self) -> String {
        self.value.string_value()
    }

    fn serialize(&self) -> Result<String, String> {
        self.serialized
            .clone()
            .unwrap_or_else(|| Err(format!("{HARNESS_GAP} no serialized result")))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A server as a QT3 processor.
pub struct RemoteProcessor {
    engine: Box<dyn Engine>,
    /// Numbers the harness queries.
    asked: u64,
    /// Urdr's processor answers which dependencies are met, so every
    /// engine runs the same tests.
    filter: UrdrProcessor,
}

impl std::fmt::Debug for RemoteProcessor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteProcessor")
            .field("engine", &self.engine.name())
            .finish_non_exhaustive()
    }
}

impl RemoteProcessor {
    /// Wraps an engine.
    #[must_use]
    pub fn new(engine: Box<dyn Engine>) -> Self {
        Self {
            engine,
            asked: 0,
            filter: UrdrProcessor::new(),
        }
    }
}

/// The `file:` URI of a path, with `..` and links resolved, so a server
/// that sees the suite at the same place finds it.
#[must_use]
pub fn file_uri(path: &Path) -> String {
    let path = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    format!("file://{}", path.display())
}

/// Resolves a relative URI reference against a base (RFC 3986, enough for
/// the suite's relative paths).
#[must_use]
pub fn resolve(reference: &str, base: &str) -> String {
    let has_scheme = reference
        .split_once(':')
        .is_some_and(|(s, _)| !s.is_empty() && !s.contains('/'));
    if has_scheme {
        return reference.to_owned();
    }
    let dir = base.rfind('/').map_or(base, |i| &base[..=i]);
    let joined = if reference.starts_with('/') {
        let scheme_end = base.find("://").map_or(0, |i| i + 3);
        let host_end = base[scheme_end..]
            .find('/')
            .map_or(base.len(), |i| scheme_end + i);
        format!("{}{reference}", &base[..host_end])
    } else {
        format!("{dir}{reference}")
    };
    // Remove dot segments after the authority.
    let start = joined.find("://").map_or(0, |i| i + 3);
    let path_start = joined[start..]
        .find('/')
        .map_or(joined.len(), |i| start + i);
    let (head, path) = joined.split_at(path_start);
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    for (i, seg) in segments.iter().enumerate() {
        match *seg {
            "." => {
                if i == segments.len() - 1 {
                    out.push("");
                }
            }
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
                if i == segments.len() - 1 {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    format!("{head}{}", out.join("/"))
}

/// The byte offset just after an `xquery version …;` declaration at the
/// start of `query` (after whitespace and comments), or 0.
fn after_version_decl(query: &str) -> usize {
    let mut i = 0;
    let bytes = query.as_bytes();
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if query[i..].starts_with("(:") {
            // Comments nest.
            let mut depth = 0;
            while i < bytes.len() {
                if query[i..].starts_with("(:") {
                    depth += 1;
                    i += 2;
                } else if query[i..].starts_with(":)") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        break;
    }
    let rest = &query[i..];
    let is_decl = rest.starts_with("xquery")
        && rest[6..]
            .split_whitespace()
            .next()
            .is_some_and(|w| w == "version" || w == "encoding");
    if is_decl && let Some(semi) = rest.find(';') {
        return i + semi + 1;
    }
    0
}

/// Whether `query` declares `$name` itself.
fn declares(query: &str, name: &str) -> bool {
    let needle = format!("${name}");
    query.match_indices("declare").any(|(i, _)| {
        let rest = query[i + 7..].trim_start();
        rest.strip_prefix("variable")
            .map(str::trim_start)
            .is_some_and(|r| {
                r.starts_with(&needle)
                    && !r[needle.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_' || c == '.')
            })
    })
}

/// Whether `query` has a prolog other than a version declaration.
fn has_prolog(query: &str) -> bool {
    let rest = &query[after_version_decl(query)..];
    rest.split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .filter(|w| !w.is_empty())
        .take(1)
        .any(|w| w == "declare" || w == "import" || w == "module")
}

/// Inserts declarations for variables the query uses but does not declare
/// (BaseX binds only declared variables): just before the query body.
fn declare_variables(query: &str, names: &[String]) -> Result<String, String> {
    if names.is_empty() {
        return Ok(query.to_owned());
    }
    let decls: String = names
        .iter()
        .map(|n| format!("declare variable ${n} external; "))
        .collect();
    let at = if has_prolog(query) {
        let module = urdr_xq_syntax::parse(query, urdr_xq_syntax::ParseOptions::default())
            .map_err(|_| format!("{HARNESS_GAP} cannot place variable declarations"))?;
        module
            .body
            .as_ref()
            .map(|b| b.span.range().start)
            .ok_or_else(|| format!("{HARNESS_GAP} not a main module"))?
    } else {
        after_version_decl(query)
    };
    Ok(format!("{}{decls}{}", &query[..at], &query[at..]))
}

/// The lexical name of a QName-like variable name with its namespace from
/// the environment.
fn split_name(name: &str, namespaces: &[(String, String)]) -> (String, String) {
    match name.split_once(':') {
        Some((p, l)) => (
            namespaces
                .iter()
                .rev()
                .find(|(prefix, _)| prefix == p)
                .map(|(_, u)| u.clone())
                .unwrap_or_default(),
            l.to_owned(),
        ),
        None => (String::new(), name.to_owned()),
    }
}

/// Collects the expressions the engine must evaluate for `a`.
fn collect(a: &Assertion, plan: &mut Plan) {
    match a {
        Assertion::AllOf(list) | Assertion::AnyOf(list) => {
            for x in list {
                collect(x, plan);
            }
        }
        Assertion::Not(x) => collect(x, plan),
        Assertion::Assert(e) => plan.checks.push(e.clone()),
        Assertion::AssertType(t) => plan.checks.push(format!("$result instance of {t}")),
        Assertion::AssertEq(e) | Assertion::AssertDeepEq(e) | Assertion::AssertPermutation(e) => {
            plan.expected.push(e.clone());
        }
        Assertion::SerializationMatches { .. } | Assertion::AssertSerializationError(_) => {
            plan.serializes = true;
        }
        _ => {}
    }
}

fn plan(request: &TestRequest<'_>, dialect: Dialect) -> Result<Plan, String> {
    let mut p = Plan::default();
    collect(&request.test_case.result, &mut p);
    let mut base = Some(file_uri(&request.test_set.file));
    let mut namespaces: Vec<(String, String)> = Vec::new();
    let mut undeclared: Vec<String> = Vec::new();
    if let Some(env) = request.environment {
        if !env.schemas.is_empty() {
            return Err(format!("{HARNESS_GAP} schema import"));
        }
        if !env.collections.is_empty() {
            return Err(format!("{HARNESS_GAP} collections"));
        }
        match env.static_base_uri.as_deref() {
            Some("#UNDEFINED") => return Err(format!("{HARNESS_GAP} no static base URI")),
            Some(u) => base = Some(u.to_owned()),
            None => {}
        }
        namespaces = env
            .namespaces
            .iter()
            .map(|n| (n.prefix.clone(), n.uri.clone()))
            .collect();
        let base_now = base.clone().unwrap_or_default();
        for r in &env.resources {
            if resolve(&r.uri, &base_now) != file_uri(&r.file) {
                return Err(format!("{HARNESS_GAP} resource known by another URI"));
            }
        }
        for s in &env.sources {
            let Some(file) = &s.file else {
                return Err(format!("{HARNESS_GAP} a source without a file"));
            };
            let uri = file_uri(file);
            // A document reached only through `fn:doc` must be found at
            // its URI; one bound to the context item or a variable is
            // reached through the binding.
            if s.role.is_none()
                && let Some(u) = &s.uri
                && resolve(u, &base_now) != uri
            {
                return Err(format!("{HARNESS_GAP} document known by another URI"));
            }
            let doc = format!("doc({})", string_literal(&uri));
            match s.role.as_deref() {
                Some(".") => p.context = Some(doc),
                Some(role) => {
                    if let Some(var) = role.strip_prefix('$') {
                        let (ns, local) = split_name(var, &namespaces);
                        if !declares(&request.query, var) {
                            undeclared.push(var.to_owned());
                        }
                        p.variables.push((ns, local, doc));
                    }
                }
                None => {}
            }
        }
        for param in &env.params {
            let (ns, local) = split_name(&param.name, &namespaces);
            if !param.declared && !declares(&request.query, &param.name) {
                undeclared.push(param.name.clone());
            }
            if let Some(select) = &param.select {
                p.variables.push((ns, local, format!("({select})")));
            }
        }
        if let Some(expr) = &env.context_item {
            p.context = Some(match &p.context {
                Some(doc) => format!("{doc} ! ({expr})"),
                None => format!("({expr})"),
            });
        }
    }
    p.namespaces = namespaces
        .iter()
        .map(|(prefix, uri)| format!("declare namespace {prefix} = {};\n", string_literal(uri)))
        .collect();
    p.harness_namespaces = namespaces
        .iter()
        .filter(|(prefix, _)| prefix != "output")
        .map(|(prefix, uri)| format!("declare namespace {prefix} = {};\n", string_literal(uri)))
        .collect();
    p.base_uri = base;
    let mut query = with_module_locations(&request.query, request);
    // Decimal formats matter only to `fn:format-number`; shared
    // environments declare them for whole test sets.
    if let Some(env) = request.environment
        && !env.decimal_formats.is_empty()
        && query.contains("format-number")
    {
        query = with_decimal_formats(&query, env, &namespaces)?;
    }
    p.query = match dialect {
        // BaseX binds only declared variables and takes the base URI as
        // an option.
        Dialect::BaseX => declare_variables(&query, &undeclared)?,
        // eXist-db binds undeclared variables, but takes the base URI only
        // from the query.
        Dialect::Exist => {
            if p.context.is_some() && !p.variables.is_empty() {
                return Err(format!(
                    "{HARNESS_GAP} a context item and variables together"
                ));
            }
            match &p.base_uri {
                Some(b) if !query.contains("declare base-uri") => {
                    let at = after_version_decl(&query);
                    format!(
                        "{}declare base-uri {};\n{}",
                        &query[..at],
                        string_literal(b),
                        &query[at..]
                    )
                }
                _ => query,
            }
        }
    };
    Ok(p)
}

/// The query with location hints added to each `import module` that has
/// none, from the catalog's `<module>` entries for the test: the servers
/// cannot be told which file holds a module, but they follow hints.
fn with_module_locations(query: &str, request: &TestRequest<'_>) -> String {
    let modules = &request.test_case.modules;
    if modules.is_empty() {
        return query.to_owned();
    }
    let mut out = String::with_capacity(query.len());
    let mut rest = query;
    while let Some(i) = rest.find("import module") {
        let (head, tail) = rest.split_at(i);
        out.push_str(head);
        let Some(end) = tail.find(';') else {
            rest = tail;
            break;
        };
        let decl = &tail[..end];
        // The namespace URI is the first string literal.
        let uri = decl.find(['"', '\'']).and_then(|q| {
            let quote = &decl[q..=q];
            decl[q + 1..].find(quote).map(|e| &decl[q + 1..q + 1 + e])
        });
        let has_hint = decl
            .split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            .any(|w| w == "at");
        out.push_str(decl);
        if let Some(uri) = uri
            && !has_hint
        {
            let files: Vec<String> = modules
                .iter()
                .filter(|m| m.uri == uri)
                .map(|m| string_literal(&file_uri(&m.file)))
                .collect();
            if !files.is_empty() {
                out.push_str(" at ");
                out.push_str(&files.join(", "));
            }
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// The query with the environment's decimal formats declared in its
/// prolog, just after any version declaration.
fn with_decimal_formats(
    query: &str,
    env: &urdr_qt3_runner::Environment,
    namespaces: &[(String, String)],
) -> Result<String, String> {
    if query.contains("decimal-format") {
        return Err(format!(
            "{HARNESS_GAP} environment and query both declare decimal formats"
        ));
    }
    let mut decls = String::new();
    for f in &env.decimal_formats {
        match &f.name {
            None => decls.push_str("declare default decimal-format"),
            Some(name) => {
                if let Some((prefix, _)) = name.split_once(':') {
                    let uri = f
                        .properties
                        .get(&format!("xmlns:{prefix}"))
                        .cloned()
                        .or_else(|| {
                            namespaces
                                .iter()
                                .rev()
                                .find(|(p, _)| p == prefix)
                                .map(|(_, u)| u.clone())
                        })
                        .ok_or_else(|| format!("{HARNESS_GAP} unbound decimal-format prefix"))?;
                    if !query.contains(&format!("declare namespace {prefix}")) {
                        decls.push_str(&format!(
                            "declare namespace {prefix} = {};\n",
                            string_literal(&uri)
                        ));
                    }
                }
                decls.push_str(&format!("declare decimal-format {name}"));
            }
        }
        for (k, v) in &f.properties {
            if k == "name" || k.starts_with("xmlns") {
                continue;
            }
            decls.push_str(&format!(" {k} = {}", string_literal(v)));
        }
        decls.push_str(";\n");
    }
    let at = after_version_decl(query);
    Ok(format!("{}{decls}{}", &query[..at], &query[at..]))
}

/// `QName(uri, local)` as XQuery.
fn qname_expr(uri: &str, local: &str) -> String {
    format!("QName({}, {})", string_literal(uri), string_literal(local))
}

/// Builds the harness query. `nonce` comes back on the answer, so an
/// answer to another question is noticed.
fn harness(p: &Plan, dialect: Dialect, nonce: u64) -> String {
    let mut q = String::new();
    // The harness's own answer is plain XML whatever the session last
    // used. `err` is a predeclared prefix. Namespace declarations come
    // before option declarations in a prolog.
    q.push_str(
        "declare namespace output = \"http://www.w3.org/2010/xslt-xquery-serialization\";\n",
    );
    q.push_str(&p.harness_namespaces);
    q.push_str(
        "declare option output:method \"xml\";\n\
         declare option output:indent \"no\";\n\
         declare option output:omit-xml-declaration \"yes\";\n",
    );
    q.push_str(ENCODER);
    let gap = |why: &str| {
        format!(
            "error(QName({}, 'GAP'), {})",
            string_literal(HARNESS_NS),
            string_literal(why)
        )
    };
    let main = match dialect {
        Dialect::BaseX => {
            let mut bindings: Vec<String> = Vec::new();
            if let Some(c) = &p.context {
                bindings.push(format!("'': {c}"));
            }
            for (ns, local, expr) in &p.variables {
                bindings.push(format!("{}: {expr}", qname_expr(ns, local)));
            }
            let mut options = vec!["'timeout': 10".to_owned()];
            if let Some(b) = &p.base_uri {
                options.push(format!("'base-uri': {}", string_literal(b)));
            }
            format!(
                "xquery:eval({}, map {{ {} }}, map {{ {} }})",
                string_literal(&p.query),
                bindings.join(", "),
                options.join(", ")
            )
        }
        Dialect::Exist => {
            if let Some(c) = &p.context {
                format!(
                    "util:eval-with-context({}, (), false(), {c})",
                    string_literal(&p.query)
                )
            } else {
                // eXist-db flattens the bindings, so a variable must hold
                // exactly one item.
                let mut bindings: Vec<String> = Vec::new();
                for (ns, local, expr) in &p.variables {
                    bindings.push(format!(
                        "{}, (let $v := {expr} return if (count($v) eq 1) then $v else {})",
                        qname_expr(ns, local),
                        gap("a variable that is not one item")
                    ));
                }
                format!(
                    "util:eval({}, false(), ({}))",
                    string_literal(&p.query),
                    bindings.join(", ")
                )
            }
        }
    };
    let check_call = |expr: &str| -> String {
        match dialect {
            Dialect::BaseX => format!(
                "xquery:eval({}, map {{ 'result': $result }})",
                string_literal(&format!(
                    "{}declare variable $result external;\n{expr}",
                    p.namespaces
                ))
            ),
            Dialect::Exist => format!(
                "util:eval({}, false(), (QName('', 'urdr-result'), array {{ $result }}))",
                string_literal(&format!(
                    "{}let $result := $urdr-result?* return ({expr})",
                    p.namespaces
                ))
            ),
        }
    };
    let eval_call = |expr: &str| -> String {
        let text = format!("{}{expr}", p.namespaces);
        match dialect {
            Dialect::BaseX => format!("xquery:eval({})", string_literal(&text)),
            Dialect::Exist => format!("util:eval({}, false())", string_literal(&text)),
        }
    };
    let mut checks = String::new();
    for (i, c) in p.checks.iter().enumerate() {
        checks.push_str(&format!(
            ",\n      <c i=\"{i}\">{{ try {{ let $v := {} return if (count($v) eq 1 and $v instance of xs:boolean) then string($v) else 'not one boolean' }} catch * {{ 'error ' || string($err:code) }} }}</c>",
            check_call(c)
        ));
    }
    let mut expected = String::new();
    for (i, e) in p.expected.iter().enumerate() {
        expected.push_str(&format!(
            "<x i=\"{i}\">{{ try {{ local:enc({}) }} catch * {{ local:err($err:code, $err:description) }} }}</x>",
            eval_call(e)
        ));
    }
    q.push_str(&format!(
        "<r n=\"{nonce}\">{{\n  try {{\n    let $result := {main}\n    return (<ok>{{ local:enc($result) }}</ok>{checks})\n  }} catch * {{ local:err($err:code, $err:description) }}\n}}{expected}</r>"
    ));
    q
}

/// Local name of an element.
fn local(n: &NodeHandle) -> String {
    n.name()
        .map(|q| q.local_name().to_owned())
        .unwrap_or_default()
}

/// An attribute's value, or `""`.
fn attr(n: &NodeHandle, name: &str) -> String {
    n.attributes()
        .find(|a| local(a) == name)
        .map(|a| a.string_value())
        .unwrap_or_default()
}

fn elements(n: &NodeHandle) -> impl Iterator<Item = NodeHandle> + '_ {
    n.children().filter(|c| c.kind() == NodeKind::Element)
}

/// The text an encoder element carries.
fn payload(n: &NodeHandle) -> Result<String, String> {
    let codes = attr(n, "c");
    if codes.is_empty() {
        return Ok(n.string_value());
    }
    codes
        .split(' ')
        .map(|c| {
            c.parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .ok_or_else(|| format!("bad code point {c}"))
        })
        .collect()
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#xD;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            _ => out.push(c),
        }
    }
}

fn parse(text: &str) -> Result<NodeHandle, String> {
    parse_tree(text.as_bytes(), ParseOptions::default())
        .map(|t| t.root_handle())
        .map_err(|e| format!("cannot parse a returned node: {e}"))
}

/// The only child of a wrapper element parsed from `xml`.
fn wrapped(xml: &str) -> Result<NodeHandle, String> {
    let root = parse(xml)?;
    let w = elements(&root).next().ok_or("empty wrapper")?;
    w.children()
        .next()
        .ok_or_else(|| "nothing in the wrapper".to_owned())
}

struct Prefixes(String, String);

impl urdr_xsd_types::PrefixResolver for Prefixes {
    fn resolve(&self, prefix: &str) -> Option<String> {
        if prefix == self.0 {
            Some(self.1.clone())
        } else if prefix == "xml" {
            Some("http://www.w3.org/XML/1998/namespace".into())
        } else {
            None
        }
    }
}

/// Turns an encoded item back into an XDM item.
fn item(n: &NodeHandle) -> Result<Item, String> {
    match local(n).as_str() {
        "a" => {
            let ty = attr(n, "t");
            let at = AtomicType::from_local_name(&ty)
                .ok_or_else(|| format!("unknown atomic type {ty}"))?;
            let text = payload(n)?;
            let value = if at == AtomicType::QName {
                let prefix = attr(n, "p");
                let lexical = if prefix.is_empty() {
                    text
                } else {
                    format!("{prefix}:{text}")
                };
                urdr_xsd_types::parse(at, &lexical, &Prefixes(prefix, attr(n, "u")))
            } else if at == AtomicType::UntypedAtomic {
                Ok(AtomicValue::untyped(text.as_str()))
            } else if at == AtomicType::String {
                Ok(AtomicValue::string(text.as_str()))
            } else {
                urdr_xsd_types::parse(at, &text, &urdr_xsd_types::NoPrefixes)
            };
            value
                .map(Item::Atomic)
                .map_err(|e| format!("cannot read a returned {ty} {:?}: {e}", payload(n)))
        }
        "n" => {
            let text = payload(n)?;
            let node = match attr(n, "k").as_str() {
                "d" => parse(&text).or_else(|_| {
                    // Not one element: compare as the wrapper's content.
                    parse(&format!("<urdr-document>{text}</urdr-document>"))
                })?,
                "e" => {
                    let root = parse(&text)?;
                    elements(&root)
                        .next()
                        .ok_or("an element without an element")?
                }
                "a" => {
                    let (u, l, p) = (attr(n, "u"), attr(n, "l"), attr(n, "p"));
                    let mut xml = String::from("<w");
                    if u.is_empty() {
                        xml.push_str(&format!(" {l}=\""));
                    } else {
                        let p = if p.is_empty() { "ns0".into() } else { p };
                        xml.push_str(&format!(" xmlns:{p}=\""));
                        escape(&u, &mut xml);
                        xml.push_str(&format!("\" {p}:{l}=\""));
                    }
                    escape(&text, &mut xml);
                    xml.push_str("\"/>");
                    let root = parse(&xml)?;
                    let w = elements(&root).next().ok_or("no wrapper")?;
                    w.attributes()
                        .find(|a| local(a) == l)
                        .ok_or("no attribute")?
                }
                "t" => {
                    let mut xml = String::from("<w>");
                    escape(&text, &mut xml);
                    xml.push_str("</w>");
                    wrapped(&xml)?
                }
                "c" => wrapped(&format!("<w><!--{text}--></w>"))?,
                "p" => wrapped(&format!("<w><?{} {text}?></w>", attr(n, "l")))?,
                _ => return Err("a namespace node".into()),
            };
            Ok(Item::Node(node))
        }
        "m" => {
            let mut map = urdr_xdm::XdmMap::new();
            for e in elements(n) {
                let mut parts = elements(&e);
                let key = parts.next().ok_or("a map entry without a key")?;
                let value = parts.next().ok_or("a map entry without a value")?;
                let Item::Atomic(k) = item(&key)? else {
                    return Err("a map key that is not atomic".into());
                };
                map.insert(k, decode(&value)?);
            }
            Ok(Item::Map(map))
        }
        "y" => {
            let mut array = urdr_xdm::XdmArray::new();
            for v in elements(n) {
                array.push(decode(&v)?);
            }
            Ok(Item::Array(array))
        }
        "f" => Ok(Item::Function(FunctionItem::new(None, 0, Arc::new(())))),
        other => Err(format!("unexpected <{other}> in the result")),
    }
}

/// The sequence encoded in the children of `n`.
///
/// # Errors
/// If an item cannot be read back.
pub fn decode(n: &NodeHandle) -> Result<Sequence, String> {
    let mut items = Vec::new();
    for e in elements(n) {
        items.push(item(&e)?);
    }
    Ok(Sequence::from(items))
}

/// An error code as the runner compares it.
fn error_code(n: &NodeHandle) -> (String, String) {
    let (u, l) = (attr(n, "u"), attr(n, "l"));
    let description = payload(n).unwrap_or_default();
    let code = if u == ERR_NS {
        format!("err:{l}")
    } else if let Some(c) = w3c_code(&description).filter(|_| !looks_like_code(&l)) {
        // eXist-db reports some errors raised inside `util:eval` as Java
        // exceptions with the W3C code in the description.
        format!("err:{c}")
    } else if u.is_empty() {
        l
    } else {
        format!("Q{{{u}}}{l}")
    };
    (code, description)
}

fn looks_like_code(l: &str) -> bool {
    l.len() == 8
        && l[..4].bytes().all(|b| b.is_ascii_uppercase())
        && l[4..].bytes().all(|b| b.is_ascii_digit())
}

/// The first `err:XXXX0000` code in a message.
fn w3c_code(message: &str) -> Option<String> {
    message.match_indices("err:").find_map(|(i, _)| {
        let c = message.get(i + 4..i + 12)?;
        looks_like_code(c).then(|| c.to_owned())
    })
}

/// The code in an error message of a direct run (`[SEPM0009]` from BaseX,
/// `err:SEPM0009` from eXist-db).
fn message_code(message: &str) -> String {
    if let Some(c) = w3c_code(message) {
        return format!("err:{c}");
    }
    message
        .match_indices('[')
        .find_map(|(i, _)| {
            let c = message.get(i + 1..i + 9)?;
            (looks_like_code(c) && message.get(i + 9..i + 10) == Some("]"))
                .then(|| format!("err:{c}"))
        })
        .unwrap_or_else(|| message.chars().take(200).collect())
}

fn expected_text(e: &Expected) -> Result<String, String> {
    match e {
        Expected::Inline(s) => Ok(s.clone()),
        Expected::File(p) => {
            std::fs::read_to_string(p).map_err(|e| format!("cannot read {}: {e}", p.display()))
        }
    }
}

/// Parses an XML fragment wrapped in an element, for `assert-xml`, as
/// Urdr's runner does.
fn fragment(text: &str) -> Result<NodeHandle, String> {
    let text = text.trim_start_matches('\u{feff}');
    let text = match text.strip_prefix("<?xml") {
        Some(rest) => rest.split_once("?>").map_or("", |(_, r)| r),
        None => text,
    };
    let text = text.trim_matches([' ', '\t', '\n', '\r']);
    let root = parse(&format!("<urdr-fragment>{text}</urdr-fragment>"))?;
    root.children()
        .next()
        .ok_or_else(|| "empty fragment".to_owned())
}

impl RemoteProcessor {
    fn run(&mut self, request: &TestRequest<'_>) -> Execution {
        let dialect = self.engine.dialect();
        let p = match plan(request, dialect) {
            Ok(p) => p,
            Err(why) => return Execution::Unsupported(why),
        };
        let mut tries = 0;
        let (root, r) = loop {
            tries += 1;
            self.asked += 1;
            let nonce = self.asked;
            let query = harness(&p, dialect, nonce);
            let answer = self.engine.query(&query);
            if std::env::var_os("URDR_QT3_HARNESS_DEBUG").is_some() {
                eprintln!(
                    "--- {}\n{query}\n--- answer\n{answer:?}",
                    request.test_case.name
                );
            }
            let text = match answer {
                Ok(t) => t,
                // The session or the server may be gone: start again once.
                Err(_) if tries == 1 && self.engine.reset().is_ok() => continue,
                Err(e) => {
                    return Execution::Unsupported(format!(
                        "{HARNESS_GAP} the harness query failed: {}",
                        e.0.chars().take(300).collect::<String>()
                    ));
                }
            };
            let root = match parse(text.trim()) {
                Ok(r) => r,
                Err(e) => return Execution::Unsupported(format!("{HARNESS_GAP} {e}")),
            };
            let Some(r) = elements(&root).next() else {
                return Execution::Unsupported(format!("{HARNESS_GAP} empty answer"));
            };
            if attr(&r, "n") == nonce.to_string() {
                break (root, r);
            }
            // The session answered an earlier question: start a new one.
            eprintln!(
                "{}: an answer to another query came back; logging in again",
                request.test_case.name
            );
            if tries > 1 || self.engine.reset().is_err() {
                return Execution::Unsupported(format!(
                    "{HARNESS_GAP} the server's answers are out of step"
                ));
            }
        };
        let _ = &root;
        let mut sequence = None;
        let mut checks = HashMap::new();
        let mut expected = HashMap::new();
        for e in elements(&r) {
            match local(&e).as_str() {
                "error" => {
                    if attr(&e, "u") == HARNESS_NS {
                        return Execution::Unsupported(format!(
                            "{HARNESS_GAP} {}",
                            payload(&e).unwrap_or_default()
                        ));
                    }
                    let (code, message) = error_code(&e);
                    return Execution::Error { code, message };
                }
                "ok" => match decode(&e) {
                    Ok(s) => sequence = Some(s),
                    Err(why) => {
                        return Execution::Unsupported(format!("{HARNESS_GAP} {why}"));
                    }
                },
                "c" => {
                    let i: usize = attr(&e, "i").parse().unwrap_or(usize::MAX);
                    if let Some(expr) = p.checks.get(i) {
                        let v = e.string_value();
                        checks.insert(
                            expr.clone(),
                            match v.as_str() {
                                "true" => Ok(true),
                                "false" => Ok(false),
                                other => Err(format!("check gave {other}")),
                            },
                        );
                    }
                }
                "x" => {
                    let i: usize = attr(&e, "i").parse().unwrap_or(usize::MAX);
                    if let Some(expr) = p.expected.get(i) {
                        let value = match elements(&e).next() {
                            Some(err) if local(&err) == "error" => {
                                let (code, message) = error_code(&err);
                                Err(format!("expected value raised {code}: {message}"))
                            }
                            _ => decode(&e),
                        };
                        expected.insert(expr.clone(), value);
                    }
                }
                _ => {}
            }
        }
        let Some(sequence) = sequence else {
            return Execution::Unsupported(format!("{HARNESS_GAP} no result"));
        };
        let serialized = p.serializes.then(|| {
            if request
                .environment
                .is_some_and(|e| !e.sources.is_empty() || !e.params.is_empty())
            {
                return Err(format!("{HARNESS_GAP} serializing with an environment"));
            }
            let query = match (dialect, &p.base_uri) {
                (Dialect::BaseX, _) | (_, None) => request.query.clone(),
                (Dialect::Exist, Some(_)) => p.query.clone(),
            };
            self.engine.query(&query).map_err(|e| message_code(&e.0))
        });
        Execution::Value(Box::new(RemoteValue {
            value: urdr_qt3_runner::urdr::UrdrValue(sequence, Ok(Params::default())),
            checks,
            expected,
            serialized,
        }))
    }
}

impl Processor for RemoteProcessor {
    fn name(&self) -> String {
        self.engine.name()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        self.filter.supports(kind, value)
    }

    fn execute(&mut self, request: &TestRequest<'_>) -> Execution {
        self.run(request)
    }

    fn check(&mut self, value: &dyn QueryValue, assertion: &Assertion) -> Result<bool, String> {
        let v = value
            .as_any()
            .downcast_ref::<RemoteValue>()
            .ok_or("not a value of this processor")?;
        let result = &v.value.0;
        let expected = |e: &String| -> Result<Sequence, String> {
            v.expected
                .get(e)
                .cloned()
                .unwrap_or_else(|| Err("expected value not evaluated".into()))
        };
        match assertion {
            Assertion::Assert(e) => v
                .checks
                .get(e)
                .cloned()
                .unwrap_or_else(|| Err("check not evaluated".into())),
            Assertion::AssertType(t) => v
                .checks
                .get(&format!("$result instance of {t}"))
                .cloned()
                .unwrap_or_else(|| Err("check not evaluated".into())),
            Assertion::AssertEq(e) => {
                let x = expected(e)?;
                Ok(match (result.as_singleton(), x.as_singleton()) {
                    (Some(Item::Atomic(a)), Some(Item::Atomic(b))) => compare::atomic_equal(a, b),
                    _ => false,
                })
            }
            Assertion::AssertDeepEq(e) => Ok(compare::deep_equal(result, &expected(e)?)),
            Assertion::AssertPermutation(e) => Ok(compare::permutation(result, &expected(e)?)),
            Assertion::AssertXml { expected, .. } => {
                let params = Params {
                    omit_xml_declaration: true,
                    ..Params::default()
                };
                let actual = urdr_xml_serialize::serialize(result, &params)
                    .map_err(|e| format!("err:{}", e.code()))?;
                let expected = fragment(&expected_text(expected)?)?;
                let actual = fragment(&actual)?;
                Ok(compare::xml_equal(&actual, &expected))
            }
            Assertion::SerializationMatches { expected, flags } => {
                let actual = value.serialize()?;
                let regex = urdr_xsd_regex::Regex::new(
                    &expected_text(expected)?,
                    flags.as_deref().unwrap_or(""),
                )
                .map_err(|e| format!("bad regex in catalog: {}", e.message()))?;
                regex
                    .is_match(&actual)
                    .map_err(|e| format!("regex failed: {}", e.message()))
            }
            other => Err(format!("unexpected assertion {other:?}")),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    #[test]
    fn relative_uris_resolve_against_the_test_set() {
        let base = "file:///suite/fn/doc.xml";
        assert_eq!(resolve("../docs/a.xml", base), "file:///suite/docs/a.xml");
        assert_eq!(resolve("b.xml", base), "file:///suite/fn/b.xml");
        assert_eq!(resolve("./c/./d.xml", base), "file:///suite/fn/c/d.xml");
        assert_eq!(resolve("/x.xml", base), "file:///x.xml");
        assert_eq!(resolve("http://a/b", base), "http://a/b");
    }

    #[test]
    fn version_declarations_and_comments_are_skipped() {
        let q = "(: c (: nested :) :) xquery version \"3.1\"; 1";
        assert_eq!(&q[after_version_decl(q)..], " 1");
        assert_eq!(after_version_decl("xquery-thing"), 0);
        assert_eq!(after_version_decl("1 + 1"), 0);
    }

    #[test]
    fn variable_declarations_are_found_and_placed() {
        assert!(declares("declare variable $x external; $x", "x"));
        assert!(!declares("declare variable $xy external; $xy", "x"));
        assert!(!has_prolog("xquery version \"3.1\"; $x"));
        assert!(has_prolog("declare namespace a = \"u\"; $x"));
        assert_eq!(
            declare_variables("$x + 1", &["x".into()]).unwrap(),
            "declare variable $x external; $x + 1"
        );
        let q = "declare namespace a = \"u\"; $x";
        assert_eq!(
            declare_variables(q, &["x".into()]).unwrap(),
            "declare namespace a = \"u\"; declare variable $x external; $x"
        );
    }

    #[test]
    fn encoded_results_decode_to_xdm() {
        let root = parse(
            "<ok><a t=\"integer\">42</a><a t=\"string\" c=\"97 13 98\"/>\
             <a t=\"QName\" u=\"urn:x\" p=\"x\">n</a>\
             <n k=\"e\">&lt;b a=\"1\"&gt;t&lt;/b&gt;</n><n k=\"a\" u=\"\" l=\"id\" p=\"\">v</n>\
             <n k=\"t\">text</n><m><e><a t=\"string\">k</a><v><a t=\"boolean\">true</a></v></e></m>\
             <y><v/><v><a t=\"double\">1.5</a></v></y><f/></ok>",
        )
        .unwrap();
        let ok = elements(&root).next().unwrap();
        let s = decode(&ok).unwrap();
        assert_eq!(s.len(), 9);
        let v = urdr_qt3_runner::urdr::UrdrValue(s.clone(), Ok(Params::default()));
        assert!(v.string_value().starts_with("42 a\rb "));
        let Item::Node(e) = &s.as_slice()[3] else {
            panic!("not a node")
        };
        assert_eq!(e.kind(), NodeKind::Element);
        assert_eq!(e.string_value(), "t");
        let Item::Node(a) = &s.as_slice()[4] else {
            panic!("not a node")
        };
        assert_eq!(a.kind(), NodeKind::Attribute);
        assert!(matches!(&s.as_slice()[6], Item::Map(m) if m.len() == 1));
        assert!(matches!(&s.as_slice()[7], Item::Array(a) if a.len() == 2));
    }

    #[test]
    fn error_codes_are_read_from_codes_and_messages() {
        let root = parse(&format!(
            "<r><error u=\"{ERR_NS}\" l=\"FOAR0001\">x</error>\
             <error u=\"http://exist-db.org/xquery/java\" l=\"StaticXQueryException\">\
             org.exist.xquery.XPathException: err:XPST0003 unexpected</error></r>"
        ))
        .unwrap();
        let r = elements(&root).next().unwrap();
        let errs: Vec<_> = elements(&r).map(|e| error_code(&e).0).collect();
        assert_eq!(errs, ["err:FOAR0001", "err:XPST0003"]);
        assert_eq!(
            message_code("Stopped at x, 1/2:\n[SEPM0009] bad"),
            "err:SEPM0009"
        );
    }
}
