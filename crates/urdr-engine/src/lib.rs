//! Embeddable engine API: open a database, run queries, manage transactions.
//!
//! Layer: 6. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! **Unstable.** This API will change without notice until Urdr 1.0
//! (architecture invariant 20).
//!
//! # Status (Phase 1, slice 1)
//!
//! [`Engine`] manages databases, collections and documents, and accepts
//! queries. Until the node store, catalog and transaction manager land
//! (P1-10, P1-12, P1-13), it keeps everything in memory: data does not
//! survive a restart. [`Session::execute`] runs queries on the evaluator
//! as far as it goes (P1-03); unsupported constructs fail with
//! `urdr:NIMP0001`.
//!
//! # Example
//!
//! ```
//! use urdr_engine::{Engine, StoreMode};
//!
//! let engine = Engine::in_memory();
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

pub use error::{EngineError, ErrorCode, URDR_ERRORS, W3C_ERRORS};
pub use query::{
    CancelToken, DocumentRef, ItemKind, OutputMethod, QueryLanguage, QueryRequest, SerializedItem,
    Value,
};
pub use resources::StoreMode;

use std::sync::Arc;

use resources::Resources;

/// A database engine instance. Cheap to clone; clones share the data.
#[derive(Clone, Debug)]
pub struct Engine {
    resources: Arc<Resources>,
}

impl Engine {
    /// An engine that keeps all data in memory.
    pub fn in_memory() -> Self {
        Self {
            resources: Arc::new(Resources::default()),
        }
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

    /// Stores an XML document exactly as given, after checking that it is
    /// well-formed under the parser's security limits (`urdr:DOC0001`
    /// otherwise).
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

    /// The bytes of a stored document, exactly as stored.
    pub fn retrieve_document(&self, database: &str, path: &str) -> Result<Arc<[u8]>, EngineError> {
        self.engine.resources.retrieve_document(database, path)
    }

    /// Deletes a document. `urdr:RES0001` if missing.
    pub fn delete_document(&self, database: &str, path: &str) -> Result<(), EngineError> {
        self.engine.resources.delete_document(database, path)
    }

    /// Runs a query and returns its result items one at a time, each
    /// serialized on its own with the requested output method.
    ///
    /// The query sees the document named by [`QueryRequest::context`] as
    /// its initial context item. Constructs the evaluator does not support
    /// yet fail with `urdr:NIMP0001`.
    pub fn execute(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Box<dyn Iterator<Item = Result<SerializedItem, EngineError>> + Send>, EngineError>
    {
        run::execute(&self.engine.resources, request, cancel)
    }
}
