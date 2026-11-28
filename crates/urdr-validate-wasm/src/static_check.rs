//! Static checks of queries and stylesheets in the browser: an XQuery
//! module, an XPath expression or an XSLT stylesheet is parsed and
//! analysed as the engine does before running it, without running it, so
//! that Urðr Studio can mark its errors as you type in a project file or
//! in the offline app, as the server's `Explain` does for a query.
//!
//! Modules a query imports and stylesheets a stylesheet includes or
//! imports are read through the same conversation as schemas
//! ([`crate::validate`]): the caller passes every text it has
//! ([`CheckRequest::files`]); the answer lists the addresses still needed
//! ([`CheckReport::needed`]); the caller fetches those and asks again.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use serde_json::{Value, json};
use urdr_xq_analyze::{LibrarySource, ModuleResolver, StaticContext, analyze_program};
use urdr_xq_syntax::{Language, Version};

use crate::absolute;

/// What to check.
#[derive(Debug, Clone, Default)]
pub struct CheckRequest {
    /// The query's or stylesheet's text.
    pub text: String,
    /// Its absolute URI, against which imports resolve, such as
    /// `project:/xslt/main.xsl`.
    pub uri: String,
    /// Related modules' texts by absolute URI.
    pub files: HashMap<String, String>,
}

/// One problem. Offsets are UTF-8 byte offsets in the checked text; line
/// and column count from 1, 0 when unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckProblem {
    /// The W3C error code, such as `XPST0003`.
    pub code: String,
    /// What is wrong, for people.
    pub message: String,
    /// Byte range in the checked text, when known.
    pub span: Option<(u32, u32)>,
    /// Line and column, when known (XSLT reports these).
    pub line: u32,
    /// See [`CheckProblem::line`].
    pub column: u32,
    /// The URI of the module the problem is in, when it is not the checked
    /// text itself.
    pub uri: Option<String>,
}

/// What a check found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckReport {
    /// Problems, in the order found. A check stops at the first error, as
    /// a processor does.
    pub problems: Vec<CheckProblem>,
    /// Absolute URIs the check needed and was not given. While any are
    /// listed, no problem is reported for their absence.
    pub needed: Vec<String>,
}

/// Reads a [`CheckRequest`] from JSON: `{"text", "uri", "files"?: {uri: text}}`.
///
/// # Errors
/// A message when the JSON is not such an object.
pub fn check_request_from_json(text: &str) -> Result<CheckRequest, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let Some(source) = v.get("text").and_then(Value::as_str) else {
        return Err("the request has no text".to_owned());
    };
    let mut files = HashMap::new();
    if let Some(map) = v.get("files").and_then(Value::as_object) {
        for (uri, text) in map {
            if let Some(t) = text.as_str() {
                files.insert(uri.clone(), t.to_owned());
            }
        }
    }
    Ok(CheckRequest {
        text: source.to_owned(),
        uri: v
            .get("uri")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        files,
    })
}

/// A report as JSON: `{"problems": [{"code", "message", "start", "end",
/// "line", "column", "uri"}], "needed": [...]}`.
#[must_use]
pub fn check_report_to_json(report: &CheckReport) -> String {
    json!({
        "problems": report.problems.iter().map(|p| json!({
            "code": p.code,
            "message": p.message,
            "start": p.span.map(|s| s.0),
            "end": p.span.map(|s| s.1),
            "line": p.line,
            "column": p.column,
            "uri": p.uri,
        })).collect::<Vec<_>>(),
        "needed": report.needed,
    })
    .to_string()
}

/// Library modules for XQuery, from the texts the caller passed; one it
/// did not pass is written down as needed.
struct Libraries<'a> {
    files: &'a HashMap<String, String>,
    base: &'a str,
    needed: RefCell<BTreeSet<String>>,
}

impl ModuleResolver for Libraries<'_> {
    fn resolve(&self, namespace: &str, locations: &[String]) -> Vec<String> {
        self.library(namespace, locations, None)
            .unwrap_or_default()
            .into_iter()
            .map(|l| l.text)
            .collect()
    }

    fn library(
        &self,
        _namespace: &str,
        locations: &[String],
        base: Option<&str>,
    ) -> Result<Vec<LibrarySource>, String> {
        let base = base.unwrap_or(self.base);
        let mut found = Vec::new();
        for l in locations {
            let uri = absolute(l, base);
            match self.files.get(&uri) {
                Some(text) => found.push(LibrarySource {
                    text: text.clone(),
                    location: Some(uri.clone()),
                    base_uri: Some(uri),
                }),
                None => {
                    self.needed.borrow_mut().insert(uri);
                }
            }
        }
        Ok(found)
    }
}

/// Checks an XQuery 3.1 main or library module: its syntax and static
/// errors, also those in the library modules it imports.
#[must_use]
pub fn check_xquery(request: &CheckRequest) -> CheckReport {
    check_query(
        request,
        StaticContext::new(Language::XQuery, Version::default()),
    )
}

/// Checks an XPath 3.1 expression.
#[must_use]
pub fn check_xpath(request: &CheckRequest) -> CheckReport {
    check_query(
        request,
        StaticContext::new(Language::XPath, Version::default()),
    )
}

fn check_query(request: &CheckRequest, mut context: StaticContext) -> CheckReport {
    context.base_uri = Some(request.uri.clone());
    let libraries = Libraries {
        files: &request.files,
        base: &request.uri,
        needed: RefCell::default(),
    };
    let result = analyze_program(&request.text, &context, &libraries);
    let needed: Vec<String> = libraries.needed.into_inner().into_iter().collect();
    let mut report = CheckReport {
        problems: Vec::new(),
        needed: needed.clone(),
    };
    if let Err(e) = result {
        // A module not given yet is reported as needed, not as an error:
        // the caller reads it and checks again.
        if e.code() == "XQST0059" && !needed.is_empty() {
            return report;
        }
        let span = e.span();
        // An error inside an imported module is shown on the import, with
        // the module's place in the message.
        let (span, message) = match (e.location(), e.import_span()) {
            (Some(place), Some(import)) => (
                Some((import.start, import.end)),
                format!("{place}: {}", e.message()),
            ),
            (Some(place), None) => (None, format!("{place}: {}", e.message())),
            (None, _) => (Some((span.start, span.end)), e.message().to_owned()),
        };
        report.problems.push(CheckProblem {
            code: e.code().to_owned(),
            message,
            span,
            line: 0,
            column: 0,
            uri: None,
        });
    }
    report
}

/// Stylesheet modules from the texts the caller passed.
struct Modules<'a> {
    files: &'a HashMap<String, String>,
    needed: RefCell<BTreeSet<String>>,
}

impl urdr_xslt::ModuleLoader for Modules<'_> {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        match self.files.get(uri) {
            Some(t) => Ok(t.clone().into_bytes()),
            None => {
                self.needed.borrow_mut().insert(uri.to_owned());
                Err(format!("{uri} has not been read yet"))
            }
        }
    }
}

/// Checks an XSLT 3.0 stylesheet without running it: its elements, every
/// expression, pattern and type in it, and the modules it includes and
/// imports, through both static stages (`read_stylesheet`, then
/// `prepare` with no entry point).
#[must_use]
pub fn check_xslt(request: &CheckRequest) -> CheckReport {
    let modules = Modules {
        files: &request.files,
        needed: RefCell::default(),
    };
    let options = urdr_xslt::CompileOptions {
        loader: Some(&modules),
        ..urdr_xslt::CompileOptions::default()
    };
    // Two static stages, as before a run: reading the modules checks the
    // XSLT rules and the XPath syntax; preparing generates and analyses
    // the expressions, which finds undeclared variables (XPST0008),
    // unknown functions (XPST0017) and static type errors.
    let result = urdr_xslt::read_stylesheet(request.text.as_bytes(), &request.uri, &options)
        .and_then(|s| urdr_xslt::prepare(&s, None).map(|_| ()));
    let needed: Vec<String> = modules.needed.into_inner().into_iter().collect();
    let mut report = CheckReport {
        problems: Vec::new(),
        needed: needed.clone(),
    };
    if let Err(e) = result {
        if !needed.is_empty() {
            return report;
        }
        let (line, column, uri) = match e.location() {
            Some(l) => (
                l.line,
                l.column,
                (l.uri != request.uri).then(|| l.uri.clone()),
            ),
            None => (0, 0, None),
        };
        report.problems.push(CheckProblem {
            code: e.code().to_owned(),
            message: e.message().to_owned(),
            span: None,
            line,
            column,
            uri,
        });
    }
    report
}
