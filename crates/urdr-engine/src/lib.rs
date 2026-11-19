//! Embeddable engine API: open a database, run queries, manage transactions.
//!
//! Layer: 6. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! **Unstable.** This API will change without notice until Urdr 1.0
//! (architecture invariant 20).
//!
//! # Status (Phase 1, slice 1)
//!
//! [`Engine`] manages databases, collections and documents on disk. Each
//! database is a directory under the engine's root with its own log; inside
//! it, the catalog (P1-13) and node store (P1-12) keep collections and XML
//! documents in transactions (P1-10), so committed data survives a crash or
//! restart. Every call is one transaction. [`Session::execute`] runs
//! queries on the evaluator as far as it goes (P1-03); unsupported
//! constructs fail with `urdr:NIMP0001`.
//!
//! # Example
//!
//! ```
//! use urdr_engine::{Engine, StoreMode};
//!
//! # let dir = tempfile::tempdir().unwrap();
//! let engine = Engine::open(dir.path())?;
//! let session = engine.session("admin");
//! session.create_database("dict")?;
//! session.create_collection("dict", "haller")?;
//! session.store_document("dict", "haller/1.xml", StoreMode::Create, b"<entry num=\"1\"/>".to_vec())?;
//! assert_eq!(&*session.retrieve_document("dict", "haller/1.xml")?, b"<entry num=\"1\"/>");
//! # Ok::<(), urdr_engine::EngineError>(())
//! ```
#![forbid(unsafe_code)]

mod error;
mod names;
mod query;
mod resources;
mod run;
mod vars;
mod worker;

pub use error::{EngineError, ErrorCode, URDR_ERRORS, W3C_ERRORS};
pub use query::{
    CancelToken, DocumentRef, ItemKind, OutputMethod, QueryLanguage, QueryRequest, SerializedItem,
    Value,
};
pub use resources::StoreMode;

use std::path::Path;
use std::sync::Arc;

use resources::Resources;

/// A database engine instance. Cheap to clone; clones share the data.
///
/// Each open database has a thread of its own. The threads stop, and the
/// database files close, when the last clone is dropped.
#[derive(Clone, Debug)]
pub struct Engine {
    resources: Arc<Resources>,
}

impl Engine {
    /// Opens the engine whose databases live under `root`, creating the
    /// directory if needed. Every database in it is opened, and recovered
    /// if the last run crashed. Only one engine may use a directory at a
    /// time.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, EngineError> {
        Ok(Self {
            resources: Arc::new(Resources::open(root.as_ref())?),
        })
    }

    /// Opens a session for an authenticated user.
    ///
    /// Authentication happens before this call (see `urdr-security`); the
    /// session carries the user name so that permission checks can run in
    /// the storage access path once roles and grants exist (P1-21).
    pub fn session(&self, user: &str) -> Session {
        Session {
            engine: self.clone(),
            user: user.to_owned(),
        }
    }
}

/// Operations on behalf of one user.
#[derive(Clone, Debug)]
pub struct Session {
    engine: Engine,
    user: String,
}

impl Session {
    /// The user this session acts for.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// Creates a database. `urdr:RES0002` if it exists.
    pub fn create_database(&self, name: &str) -> Result<(), EngineError> {
        self.engine.resources.create_database(name)
    }

    /// Drops a database with everything in it. `urdr:RES0001` if missing.
    pub fn drop_database(&self, name: &str) -> Result<(), EngineError> {
        self.engine.resources.drop_database(name)
    }

    /// Creates a collection; its parent collection must exist.
    pub fn create_collection(&self, database: &str, path: &str) -> Result<(), EngineError> {
        self.engine.resources.create_collection(database, path)
    }

    /// Drops a collection with everything in it.
    pub fn drop_collection(&self, database: &str, path: &str) -> Result<(), EngineError> {
        self.engine.resources.drop_collection(database, path)
    }

    /// Stores an XML document, after checking that it is well-formed under
    /// the parser's security limits (`urdr:DOC0001` otherwise). Replacing
    /// a document is atomic: queries see the old one or the new one.
    pub fn store_document(
        &self,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<(), EngineError> {
        self.engine
            .resources
            .store_document(database, path, mode, data)
    }

    /// A stored document as UTF-8 XML, as stored in the sense of
    /// architecture invariant 21: canonical-equal to what was stored, with
    /// the XML declaration, comments, processing instructions, entity
    /// references, CDATA sections and the document type declaration as
    /// written. Only whitespace the parser does not report (inside tags,
    /// and between top-level nodes) may differ.
    pub fn retrieve_document(&self, database: &str, path: &str) -> Result<Arc<[u8]>, EngineError> {
        let doc = self.engine.resources.document(database, path)?;
        Ok(urdr_xml_serialize::write_events(&doc.events())
            .into_bytes()
            .into())
    }

    /// Deletes a document. `urdr:RES0001` if missing.
    pub fn delete_document(&self, database: &str, path: &str) -> Result<(), EngineError> {
        self.engine.resources.delete_document(database, path)
    }

    /// Runs a query and returns its result items one at a time, each
    /// serialized on its own with the requested output method.
    ///
    /// The query sees the document named by [`QueryRequest::context`] as
    /// its initial context item, and [`QueryRequest::variables`] as the
    /// values of its external variables: an XQuery query declares them
    /// with `declare variable $name external;`, an XPath query uses them
    /// directly. Constructs the evaluator does not support yet fail with
    /// `urdr:NIMP0001`.
    pub fn execute(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Box<dyn Iterator<Item = Result<SerializedItem, EngineError>> + Send>, EngineError>
    {
        run::execute(&self.engine.resources, request, cancel)
    }
}
