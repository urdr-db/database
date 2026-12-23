//! [`Transaction`]: several steps on one database that commit together
//! or not at all (U-05, decision U-D1).

use std::sync::Arc;

use crate::error::EngineError;
use crate::query::{CancelToken, QueryRequest};
use crate::resources::{ResourceInfo, StoreMode, Version};
use crate::txns::Scope;
use crate::{Engine, Executed, Resource};

/// A transaction on one database, open across calls: stores, deletions,
/// retrievals and queries made through it see each other's changes, and
/// nobody else sees them until [`Transaction::commit`]. Begin one with
/// [`crate::Session::begin`].
///
/// Like every transaction it reads one snapshot, taken when it began
/// (snapshot isolation). If it changes data that another open
/// transaction has changed, that step fails with `urdr:TXN0001`; so does
/// a single request that changes data an open transaction has changed.
///
/// A step that fails before it changed anything leaves the transaction
/// open. A step that fails while writing, such as a write conflict,
/// rolls the whole transaction back; later calls fail with
/// `urdr:TXN0003`. So does every call once the transaction was left
/// untouched for longer than the engine's idle timeout
/// ([`Engine::with_transaction_timeout`]), which rolls it back.
///
/// Dropping an open transaction rolls it back. While any transaction is
/// open, its database cannot be compacted, and a compaction that runs waits
/// for its end.
#[derive(Debug)]
pub struct Transaction {
    engine: Engine,
    user: String,
    database: String,
    id: u64,
    open: bool,
}

impl Transaction {
    pub(crate) fn begin(engine: &Engine, user: &str, database: &str) -> Result<Self, EngineError> {
        let idle = engine.txn_idle;
        let owner = user.to_owned();
        let id = engine.resources.call(database, move |ctx| {
            Box::pin(async move { crate::txns::begin(ctx, &owner, idle).await })
        })?;
        Ok(Self {
            engine: engine.clone(),
            user: user.to_owned(),
            database: database.to_owned(),
            id,
            open: true,
        })
    }

    /// The database the transaction is on.
    #[must_use]
    pub fn database(&self) -> &str {
        &self.database
    }

    fn scope(&self) -> Scope {
        Scope::Open(self.id)
    }

    /// Stores an XML document in the transaction, like
    /// [`crate::Session::store_document`]. Returns its new version, which
    /// others see once the transaction commits.
    pub fn store_document(
        &self,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<Version, EngineError> {
        self.store_document_if(path, mode, data, None)
    }

    /// Like [`Transaction::store_document`], only if the document is at
    /// `expected` as the transaction sees it (`urdr:RES0004` otherwise),
    /// as [`crate::Session::store_document_if`].
    pub fn store_document_if(
        &self,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.engine.resources.store_document_in(
            &self.user,
            self.scope(),
            &self.database,
            path,
            mode,
            data,
            expected,
        )
    }

    /// Stores a binary resource in the transaction, like
    /// [`crate::Session::store_binary_if`]. Returns its new version, which
    /// others see once the transaction commits.
    pub fn store_binary_if(
        &self,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.engine.resources.store_binary_in(
            &self.user,
            self.scope(),
            &self.database,
            path,
            mode,
            data,
            expected,
        )
    }

    /// An XML document or a binary resource as the transaction sees it,
    /// with its version, like [`crate::Session::retrieve_versioned`].
    pub fn retrieve_versioned(&self, path: &str) -> Result<(Resource, Version), EngineError> {
        let (found, version) =
            self.engine
                .resources
                .resource_in(&self.user, self.scope(), &self.database, path)?;
        Ok((crate::resource_of(found), version))
    }

    /// The paths of the collections of the transaction's database that the
    /// user may read, in path order, as they were when the transaction
    /// began: a collection created or dropped since is not seen. Like
    /// [`crate::Session::collections`] otherwise.
    pub fn collections(&self) -> Result<Vec<String>, EngineError> {
        self.engine
            .resources
            .collections_in(&self.user, self.scope(), &self.database)
    }

    /// The XML documents and binary resources directly in `collection`, by
    /// name, as the transaction sees them: its own stores and deletions
    /// included, those others committed after it began not. Like
    /// [`crate::Session::list`] otherwise: it needs read access.
    ///
    /// With [`Transaction::collections`] and
    /// [`Transaction::retrieve_versioned`], a reader sees the whole
    /// database at one moment, as an export does.
    pub fn list(&self, collection: &str) -> Result<Vec<ResourceInfo>, EngineError> {
        self.engine
            .resources
            .contents_in(&self.user, self.scope(), &self.database, collection)
    }

    /// Deletes a document in the transaction (`urdr:RES0001` if missing).
    pub fn delete_document(&self, path: &str) -> Result<(), EngineError> {
        self.delete_document_if(path, None)
    }

    /// Like [`Transaction::delete_document`], only if the document is at
    /// `expected` as the transaction sees it (`urdr:RES0004` otherwise,
    /// also if it no longer exists), as
    /// [`crate::Session::delete_document_if`].
    pub fn delete_document_if(
        &self,
        path: &str,
        expected: Option<&Version>,
    ) -> Result<(), EngineError> {
        self.engine.resources.delete_document_in(
            &self.user,
            self.scope(),
            &self.database,
            path,
            expected,
        )
    }

    /// An XML document as the transaction sees it, with its version, like
    /// [`crate::Session::retrieve_document_versioned`].
    pub fn retrieve_document_versioned(
        &self,
        path: &str,
    ) -> Result<(Arc<[u8]>, Version), EngineError> {
        let doc =
            self.engine
                .resources
                .document_in(&self.user, self.scope(), &self.database, path)?;
        let text = doc.to_xml();
        Ok((text.into_bytes().into(), Version::of_id(doc.doc_id())))
    }

    /// An XML document as the transaction sees it.
    pub fn retrieve_document(&self, path: &str) -> Result<Arc<[u8]>, EngineError> {
        self.retrieve_document_versioned(path).map(|(d, _)| d)
    }

    /// Runs a query in the transaction, like
    /// [`crate::Session::execute_update`]: it reads the transaction's
    /// database as the transaction sees it, and an updating query's
    /// changes become part of the transaction. Other databases it reads
    /// as any query does; it cannot change them (`urdr:TXN0002`).
    pub fn execute(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Executed, EngineError> {
        let (items, documents_changed) = crate::run::execute(
            &self.engine.resources,
            &self.engine.web,
            &self.user,
            request,
            self.engine.limits(),
            self.engine.implicit_timezone,
            cancel,
            crate::run::Place::Transaction(&self.database, self.id),
        )?;
        Ok(Executed {
            items,
            documents_changed,
        })
    }

    /// Runs a query in the transaction like [`Transaction::execute`], and
    /// serializes its whole result as one document, as
    /// [`crate::Session::execute_document`] does.
    ///
    /// # Errors
    /// As for [`Transaction::execute`] and
    /// [`crate::Session::execute_document`].
    pub fn execute_document(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<(crate::OutputDocument, u64), EngineError> {
        crate::run::execute_document(
            &self.engine.resources,
            &self.engine.web,
            &self.user,
            request,
            self.engine.limits(),
            self.engine.implicit_timezone,
            cancel,
            crate::run::Place::Transaction(&self.database, self.id),
        )
    }

    /// Commits: everything the transaction changed becomes visible at
    /// once, and survives a crash from now on.
    ///
    /// # Errors
    /// `urdr:TXN0003` if the transaction was rolled back already; a
    /// storage error, and then nothing is committed.
    pub fn commit(mut self) -> Result<(), EngineError> {
        self.finish(true)
    }

    /// Rolls back: nothing the transaction changed remains.
    ///
    /// # Errors
    /// `urdr:TXN0003` if the transaction was rolled back already.
    pub fn rollback(mut self) -> Result<(), EngineError> {
        self.finish(false)
    }

    fn finish(&mut self, commit: bool) -> Result<(), EngineError> {
        self.open = false;
        let (id, user) = (self.id, self.user.clone());
        self.engine.resources.call(&self.database, move |ctx| {
            Box::pin(async move { crate::txns::finish(ctx, id, &user, commit).await })
        })
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if self.open {
            // Gone already, or the database closed: nothing to roll back.
            let _ = self.finish(false);
        }
    }
}
