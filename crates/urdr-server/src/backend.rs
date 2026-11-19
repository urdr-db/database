//! What the server needs from the engine.
//!
//! The server talks to the engine through [`Backend`] so the protocol layer
//! can be tested on its own. [`urdr_engine::Engine`] is the real
//! implementation.

use std::sync::Arc;

use urdr_engine::{CancelToken, Engine, EngineError, QueryRequest, SerializedItem, StoreMode};

/// Result items of a query, produced one at a time.
pub type ItemStream = Box<dyn Iterator<Item = Result<SerializedItem, EngineError>> + Send>;

/// Engine operations on behalf of an authenticated user. Calls may block;
/// the server runs them off the network threads.
#[allow(missing_docs)]
pub trait Backend: Send + Sync + 'static {
    fn create_database(&self, user: &str, name: &str) -> Result<(), EngineError>;
    fn drop_database(&self, user: &str, name: &str) -> Result<(), EngineError>;
    fn create_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError>;
    fn drop_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError>;
    fn store_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<(), EngineError>;
    fn retrieve_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<Arc<[u8]>, EngineError>;
    fn delete_document(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError>;
    fn execute(
        &self,
        user: &str,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<ItemStream, EngineError>;
}

impl Backend for Engine {
    fn create_database(&self, user: &str, name: &str) -> Result<(), EngineError> {
        self.session(user).create_database(name)
    }

    fn drop_database(&self, user: &str, name: &str) -> Result<(), EngineError> {
        self.session(user).drop_database(name)
    }

    fn create_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError> {
        self.session(user).create_collection(database, path)
    }

    fn drop_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError> {
        self.session(user).drop_collection(database, path)
    }

    fn store_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<(), EngineError> {
        self.session(user)
            .store_document(database, path, mode, data)
    }

    fn retrieve_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<Arc<[u8]>, EngineError> {
        self.session(user).retrieve_document(database, path)
    }

    fn delete_document(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError> {
        self.session(user).delete_document(database, path)
    }

    fn execute(
        &self,
        user: &str,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<ItemStream, EngineError> {
        self.session(user).execute(request, cancel)
    }
}
