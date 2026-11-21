//! Runs jobs on Urdr, in process, through the engine API.

use std::path::PathBuf;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, ItemKind, OutputMethod,
    QueryRequest, ScramCredential, StoreMode,
};

use crate::{Doc, Item, Job, Outcome, Processor, ProcessorError, canonical};

const DATABASE: &str = "difftest";
const COLLECTION: &str = "docs";

/// Urdr with a fresh database under `dir` (removed and created again on
/// every run).
#[derive(Debug)]
pub struct Urdr {
    dir: PathBuf,
    timeout_ms: u32,
}

impl Urdr {
    /// Urdr storing its data under `dir`, with a time limit per query.
    #[must_use]
    pub fn new(dir: PathBuf, timeout_ms: u32) -> Self {
        Self { dir, timeout_ms }
    }
}

fn engine_err(e: &EngineError) -> ProcessorError {
    ProcessorError(format!("Urdr: {}: {}", e.code, e.message))
}

impl Processor for Urdr {
    fn name(&self) -> String {
        "Urdr".to_owned()
    }

    fn run(&mut self, docs: &[Doc], jobs: &[Job<'_>]) -> Result<Vec<Outcome>, ProcessorError> {
        if self.dir.exists() {
            std::fs::remove_dir_all(&self.dir)?;
        }
        // Sessions act as the built-in administrator, which needs no
        // login; the credential is never used.
        let admin = ScramCredential::new("difftest administrator", 4096)
            .map_err(|e| ProcessorError(format!("Urdr: {e}")))?;
        let access = std::sync::Arc::new(AccessControl::in_memory(admin));
        let session = Engine::open(&self.dir, access)
            .map_err(|e| engine_err(&e))?
            .session("admin");
        session
            .create_database(DATABASE)
            .map_err(|e| engine_err(&e))?;
        session
            .create_collection(DATABASE, COLLECTION)
            .map_err(|e| engine_err(&e))?;
        for d in docs {
            session
                .store_document(DATABASE, &path(d), StoreMode::Create, d.data.clone())
                .map_err(|e| {
                    ProcessorError(format!("Urdr cannot store {}: {}", d.name, e.message))
                })?;
        }
        let cancel = CancelToken::new();
        Ok(jobs
            .iter()
            .map(|job| {
                let request = QueryRequest {
                    query: job.query.text.clone(),
                    output_method: Some(OutputMethod::Xml),
                    timeout_ms: self.timeout_ms,
                    context: Some(DocumentRef {
                        database: DATABASE.to_owned(),
                        path: path(&docs[job.doc]),
                    }),
                    ..QueryRequest::default()
                };
                run_one(&session, &request, &cancel)
            })
            .collect())
    }
}

fn path(d: &Doc) -> String {
    format!("{COLLECTION}/{}", d.name)
}

fn run_one(
    session: &urdr_engine::Session,
    request: &QueryRequest,
    cancel: &CancelToken,
) -> Outcome {
    let code = |e: EngineError| Outcome::Error(e.code.to_string());
    let items = match session.execute(request, cancel) {
        Ok(items) => items,
        Err(e) => return code(e),
    };
    let mut out = Vec::new();
    for item in items {
        let item = match item {
            Ok(i) => i,
            Err(e) => return code(e),
        };
        let text = String::from_utf8_lossy(&item.data).into_owned();
        out.push(match item.kind {
            ItemKind::Atomic => Item::Atomic(text),
            // The reference drivers take the string value of everything that
            // is not a node, which fails for maps, arrays and functions.
            ItemKind::Map | ItemKind::Array | ItemKind::Function => {
                return Outcome::Error("FOTY0013".to_owned());
            }
            _ => Item::Node(canonical(&text)),
        });
    }
    Outcome::Items(out)
}
