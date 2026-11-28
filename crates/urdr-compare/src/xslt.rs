//! Runs one XSLT transformation on files with Urdr's XSLT engine, timing
//! each phase, for the comparison with Saxon-HE
//! (`docs/testing/xslt-comparison.md`).
//!
//! Stylesheets, `fn:doc` and `fn:unparsed-text` read files under one root
//! folder; nothing outside it is read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use urdr_xdm::{AtomicValue, Item, NodeHandle, Sequence};
use urdr_xml_parse::ParseOptions;
use urdr_xml_parse::tree::Tree;
use urdr_xq_exec::{AvailableDocuments, DynamicError};
use urdr_xslt::compile::{CompileOptions, FileLoader};
use urdr_xslt::{SpaceRules, StylesheetCache, TransformOptions};

use crate::Error;

/// The time each phase of one run took.
#[derive(Debug, Clone, Copy, Default)]
pub struct Phases {
    /// Reading and compiling the stylesheet modules.
    pub compile: Duration,
    /// Generating, analyzing and planning the query the stylesheet becomes.
    pub prepare: Duration,
    /// Parsing the source document.
    pub parse: Duration,
    /// Evaluating the transformation, `fn:doc` reads included.
    pub transform: Duration,
    /// Serializing the principal result and the result documents.
    pub serialize: Duration,
}

impl Phases {
    /// The whole run.
    #[must_use]
    pub fn total(&self) -> Duration {
        self.compile + self.prepare + self.parse + self.transform + self.serialize
    }
}

/// One transformation to run.
#[derive(Debug, Clone)]
pub struct Job {
    /// The principal stylesheet module.
    pub stylesheet: PathBuf,
    /// The source document, if any.
    pub source: Option<PathBuf>,
    /// The initial template, when there is no source (a local name in no
    /// namespace).
    pub initial_template: Option<String>,
    /// String parameters, by local name in no namespace.
    pub params: Vec<(String, String)>,
    /// The folder `fn:doc` and `fn:unparsed-text` may read.
    pub root: PathBuf,
    /// How many threads the transformation may use
    /// (`urdr_xslt::TransformOptions::cores`, decision `query-cores`);
    /// `None` runs it on one, with nothing divided. The result is the
    /// same for every number; without one, only the names `fn:generate-id`
    /// gives nodes made inside a loop differ.
    pub cores: Option<std::num::NonZeroUsize>,
}

/// The serialized results of one run.
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// The principal result.
    pub principal: Vec<u8>,
    /// Result documents by their `href`.
    pub documents: Vec<(String, Vec<u8>)>,
    /// `xsl:message` texts.
    pub messages: usize,
}

/// Runs `job` once, compiling the stylesheet for it.
///
/// # Errors
/// Any static or dynamic error, as its W3C code and message.
pub fn run(job: &Job) -> Result<(Output, Phases), Error> {
    run_kept(job, &StylesheetCache::new(0))
}

/// Runs `job` once as the server runs a transformation: the compiled
/// stylesheet and its plan are taken from `kept` when the texts are as
/// they were (decision `stylesheet-cache`), and compiled and kept there
/// otherwise. On a later run of the same job, [`Phases::compile`] is the
/// time to read the texts again and compare them, and [`Phases::prepare`]
/// the time to look the plan up.
///
/// # Errors
/// Any static or dynamic error, as its W3C code and message.
pub fn run_kept(job: &Job, kept: &StylesheetCache) -> Result<(Output, Phases), Error> {
    let mut phases = Phases::default();
    let started = Instant::now();
    let text = std::fs::read(&job.stylesheet)?;
    let options = CompileOptions {
        loader: Some(&FileLoader),
        ..CompileOptions::default()
    };
    let compiled = kept
        .compile(&text, &file_uri(&job.stylesheet), &options)
        .map_err(|e| Error(format!("{}: {e}", e.code())))?;
    let stylesheet = &*compiled.stylesheet;
    phases.compile = started.elapsed();

    let started = Instant::now();
    let entry = job
        .initial_template
        .as_ref()
        .map(|t| urdr_xslt::Entry::Template((String::new(), t.clone())));
    let entry = entry.or(job.source.as_ref().map(|_| urdr_xslt::Entry::Mode(None)));
    let prepared = compiled
        .prepare(entry.as_ref())
        .map_err(|e| Error(format!("{}: {e}", e.code())))?;
    phases.prepare = started.elapsed();

    let started = Instant::now();
    let space = Arc::new(SpaceRules::of(stylesheet));
    let files = Arc::new(Files {
        // Canonical, as the paths it is compared with are: on macOS the
        // temporary folder /var/folders/... is /private/var/folders/...
        root: std::path::absolute(&job.root)?
            .canonicalize()
            .or_else(|_| std::path::absolute(&job.root))?,
        space: Arc::clone(&space),
        parsed: Mutex::default(),
        given: Mutex::default(),
    });
    let context_item = match &job.source {
        Some(source) => {
            // The source is read before the transformation starts, so
            // the threads the transformation may use are free for it.
            let threads = job.cores.map_or(1, std::num::NonZeroUsize::get);
            Some(Item::Node(
                files
                    .read(&file_uri(source), Some(threads))
                    .map_err(|e| Error(format!("cannot read {}: {e}", source.display())))?,
            ))
        }
        None => None,
    };
    phases.parse = started.elapsed();

    let params: HashMap<_, _> = job
        .params
        .iter()
        .map(|(k, v)| {
            (
                (String::new(), k.clone()),
                Sequence::one(Item::Atomic(AtomicValue::string(v.clone()))),
            )
        })
        .collect();
    let messages = Arc::new(urdr_xslt::Messages::default());
    let started = Instant::now();
    let result = urdr_xslt::run(
        stylesheet,
        &prepared,
        TransformOptions {
            context_item,
            params,
            documents: Some(Arc::clone(&files) as Arc<dyn AvailableDocuments>),
            messages: Some(Arc::clone(&messages)),
            base_output_uri: job.source.as_ref().map(|s| file_uri(s)),
            cores: job.cores,
            ..TransformOptions::default()
        },
    )
    .map_err(|e| Error(format!("{}: {e}", e.code())))?;
    phases.transform = started.elapsed();

    let started = Instant::now();
    let write = |value: &Sequence, params: Result<_, urdr_xslt::XsltError>| {
        let params = params.map_err(|e| Error(format!("{}: {e}", e.code())))?;
        urdr_xml_serialize::serialize_to_bytes(value, &params)
            .map_err(|e| Error(format!("{}: {}", e.code(), e.message())))
    };
    let principal = write(&result.principal, result.output)?;
    let documents = result
        .result_documents
        .into_iter()
        .map(|d| Ok((d.href, write(&d.value, d.output)?)))
        .collect::<Result<_, Error>>()?;
    phases.serialize = started.elapsed();
    Ok((
        Output {
            principal,
            documents,
            messages: messages.take_all().len(),
        },
        phases,
    ))
}

/// The `file:` URI of a path.
#[must_use]
pub fn file_uri(path: &Path) -> String {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

/// Files under one folder, for `fn:doc` and `fn:unparsed-text`.
#[derive(Debug)]
struct Files {
    root: PathBuf,
    space: Arc<SpaceRules>,
    parsed: Mutex<HashMap<PathBuf, Arc<Tree>>>,
    /// The tree `fn:doc` gave for each URI so far. A URI asked for again
    /// is answered from here, without finding its file once more, and a
    /// turn of a divided loop is given it without waiting for its turn
    /// (`AvailableDocuments::doc_at_hand`).
    given: Mutex<HashMap<String, Arc<Tree>>>,
}

fn error(code: &'static str, message: String) -> DynamicError {
    DynamicError::w3c(code, message, urdr_xq_plan::Span::default())
}

impl Files {
    fn file(&self, uri: &str) -> Option<PathBuf> {
        // `file:///C:/x` is `C:/x` on Windows, not `/C:/x`.
        let path = urdr_qt3_runner::urdr::uri_path(uri)?;
        let path = Path::new(&path).canonicalize().ok()?;
        path.starts_with(&self.root).then_some(path)
    }

    /// Notes that `fn:doc(uri)` gives `tree`.
    fn give(&self, uri: &str, tree: &Arc<Tree>) {
        if let Ok(mut given) = self.given.lock() {
            given.insert(uri.to_owned(), Arc::clone(tree));
        }
    }
}

impl urdr_xml_parse::EntityResolver for Files {
    fn resolve(
        &self,
        _public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> std::io::Result<(Box<dyn std::io::Read>, String)> {
        let missing = || std::io::Error::new(std::io::ErrorKind::NotFound, system_id.to_owned());
        let uri = if urdr_xml_parse::uri::has_scheme(system_id) {
            system_id.to_owned()
        } else {
            base.and_then(|b| urdr_xml_parse::uri::resolve_reference(system_id, b))
                .ok_or_else(missing)?
        };
        let file = self.file(&uri).ok_or_else(missing)?;
        Ok((Box::new(std::fs::File::open(file)?), uri))
    }
}

impl Files {
    /// The document at `uri`, read if it is not read yet: on up to
    /// `threads` threads, or with `None`, for a run that asks, on the
    /// thread that asks and on those the run has free
    /// (`urdr_xq_exec::lend_threads`), as many as a document of its
    /// length can use.
    fn read(&self, uri: &str, threads: Option<usize>) -> Result<NodeHandle, DynamicError> {
        if let Some(node) = self.doc_at_hand(uri) {
            return Ok(node);
        }
        let not_found = || error("FODC0002", format!("there is no document '{uri}'"));
        let file = self.file(uri).ok_or_else(not_found)?;
        let mut parsed = self
            .parsed
            .lock()
            .map_err(|_| error("FODC0002", "the document cache is poisoned".into()))?;
        if let Some(t) = parsed.get(&file) {
            self.give(uri, t);
            return Ok(t.root_handle());
        }
        let bytes = std::fs::read(&file).map_err(|_| not_found())?;
        let options = ParseOptions {
            base_uri: Some(uri),
            xml11: true,
            resolver: Some(self as &dyn urdr_xml_parse::EntityResolver),
            ..ParseOptions::default()
        };
        let can_use = urdr_xml_parse::divide::threads_for(bytes.len());
        let lent = match threads {
            Some(_) => None,
            None => Some(urdr_xq_exec::lend_threads(can_use.saturating_sub(1))),
        };
        let threads = threads.unwrap_or_else(|| 1 + lent.as_ref().map_or(0, |l| l.count()));
        let tree = urdr_xslt::parse_source_on(&bytes, options, &self.space, threads)
            .map_err(|e| error("FODC0002", format!("cannot parse '{uri}': {e}")))?;
        drop(lent);
        parsed.insert(file, Arc::clone(&tree));
        self.give(uri, &tree);
        Ok(tree.root_handle())
    }
}

impl AvailableDocuments for Files {
    /// A document the transformation asks for is read on the thread that
    /// asks and on those the run has free.
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        self.read(uri, None)
    }

    fn doc_at_hand(&self, uri: &str) -> Option<NodeHandle> {
        let given = self.given.lock().ok()?;
        given.get(uri).map(|t| t.root_handle())
    }

    /// A folder under the root is the collection of its files, as in
    /// the server (decision `folder-collections`); they are read one
    /// after the other, on the thread that asks.
    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        self.uri_collection(uri)?
            .iter()
            .map(|file| self.read(file, None))
            .collect()
    }

    fn uri_collection(&self, uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        match uri.and_then(urdr_xq_exec::FolderCollection::parse) {
            Some(folder) => urdr_qt3_runner::urdr::folder_files(&folder?, &self.root),
            None => Err(error(
                "FODC0002",
                format!("there is no collection {}", uri.unwrap_or("(default)")),
            )),
        }
    }

    fn unparsed_text(&self, uri: &str, _encoding: Option<&str>) -> Result<String, DynamicError> {
        let missing = || error("FOUT1170", format!("there is no text resource '{uri}'"));
        let file = self.file(uri).ok_or_else(missing)?;
        let bytes = std::fs::read(file).map_err(|_| missing())?;
        String::from_utf8(bytes).map_err(|_| error("FOUT1190", format!("'{uri}' is not UTF-8")))
    }
}
