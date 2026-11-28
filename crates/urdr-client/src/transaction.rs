//! Transactions open across requests (protocol 1.2, spec/protocol §4e).

use urdr_protocol::{Message, TRANSACTIONS_MINOR};

use crate::{Client, ClientError, Listing, Query, QueryResult, Retrieved, unexpected, v1};

/// A transaction on one database, open across requests: its steps see
/// each other's changes, and nobody else sees them until
/// [`commit`](Self::commit) saves them all at once.
/// [`rollback`](Self::rollback) throws them away.
///
/// It borrows the client, so the steps of one transaction cannot mix with
/// other requests by mistake. Dropping it without committing or rolling
/// back leaves it open on the server until the connection closes or the
/// server's idle timeout ends it; [`Client::transaction`] picks it up
/// again by its [`id`](Self::id).
///
/// ```no_run
/// # async fn demo(db: &mut urdr_client::Client) -> Result<(), urdr_client::ClientError> {
/// use urdr_client::{Query, v1::StoreMode};
///
/// let mut tx = db.begin("dict").await?;
/// tx.store_document("entries/fire.xml", StoreMode::Create, b"<entry/>").await?;
/// tx.query(&Query::new("delete node doc('dict/entries/water.xml')//sense[2]")).await?;
/// tx.commit().await?;
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct Transaction<'c> {
    pub(crate) client: &'c mut Client,
    id: u64,
    database: String,
}

impl Client {
    /// Begins a transaction on `database` (protocol 1.2). It belongs to
    /// this connection: closing the connection rolls it back.
    ///
    /// # Errors
    /// `urdr:RES0001` if the database does not exist;
    /// [`ClientError::Config`] if the server speaks a protocol older than
    /// 1.2, which has no transactions.
    pub async fn begin(&mut self, database: &str) -> Result<Transaction<'_>, ClientError> {
        let negotiated = self.welcome.version.unwrap_or_default();
        if negotiated.major == 1 && negotiated.minor < TRANSACTIONS_MINOR {
            return Err(ClientError::Config(format!(
                "the server speaks protocol {}.{}, which has no transactions; they need \
                 1.{TRANSACTIONS_MINOR}",
                negotiated.major, negotiated.minor
            )));
        }
        let begin = Message::Begin(v1::Begin {
            database: database.into(),
        });
        let id = self.allocate_id();
        self.send(id, begin).await?;
        // `TransactionBegun` ends the request, which `finish` does not
        // know; wait for it here.
        loop {
            let frame = self.recv().await?;
            if frame.request_id != id {
                if let Message::Error(e) = frame.message {
                    return Err(ClientError::Server(e.into()));
                }
                continue;
            }
            return match frame.message {
                Message::TransactionBegun(b) => Ok(self.transaction(b.transaction, database)),
                Message::Error(e) => Err(ClientError::Server(e.into())),
                m => Err(unexpected("TransactionBegun", &m)),
            };
        }
    }

    /// The transaction `id` on `database` that this connection began and
    /// has not ended, as [`Transaction::id`] gave it. A wrong id makes
    /// every step fail with `urdr:TXN0003`.
    pub fn transaction(&mut self, id: u64, database: &str) -> Transaction<'_> {
        Transaction {
            client: self,
            id,
            database: database.to_owned(),
        }
    }
}

impl Transaction<'_> {
    /// The id the server gave the transaction.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The database the transaction is on.
    pub fn database(&self) -> &str {
        &self.database
    }

    /// Runs a query in the transaction: it reads the database as the
    /// transaction sees it, and an update query's changes join the
    /// transaction. It cannot change other databases (`urdr:TXN0002`).
    pub async fn query(&mut self, query: &Query) -> Result<QueryResult, ClientError> {
        self.client.query_in(query, self.id).await
    }

    /// Starts a query in the transaction and returns its items as they
    /// arrive: see [`QueryStream`](crate::QueryStream). A cancelled step
    /// changes nothing, and the transaction stays open.
    pub async fn query_stream(
        &mut self,
        query: &Query,
    ) -> Result<crate::QueryStream<'_>, ClientError> {
        self.client.query_stream_in(query, self.id).await
    }

    /// Stores a document in the transaction; returns its new version.
    pub async fn store_document(
        &mut self,
        path: &str,
        mode: v1::StoreMode,
        data: &[u8],
    ) -> Result<String, ClientError> {
        self.store_document_if(path, mode, data, None).await
    }

    /// Like [`store_document`](Self::store_document), only if the
    /// document is at `expected` as the transaction sees it.
    pub async fn store_document_if(
        &mut self,
        path: &str,
        mode: v1::StoreMode,
        data: &[u8],
        expected: Option<&str>,
    ) -> Result<String, ClientError> {
        let database = self.database.clone();
        let kind = v1::ResourceKind::Xml;
        self.client
            .store_in(&database, path, mode, data, expected, kind, self.id)
            .await
    }

    /// Stores a binary resource in the transaction, as
    /// [`Client::store_binary_if`](crate::Client::store_binary_if).
    pub async fn store_binary_if(
        &mut self,
        path: &str,
        mode: v1::StoreMode,
        data: &[u8],
        expected: Option<&str>,
    ) -> Result<String, ClientError> {
        let database = self.database.clone();
        let kind = v1::ResourceKind::Binary;
        self.client
            .store_in(&database, path, mode, data, expected, kind, self.id)
            .await
    }

    /// A document as the transaction sees it.
    pub async fn retrieve_document(&mut self, path: &str) -> Result<Vec<u8>, ClientError> {
        Ok(self.retrieve_document_versioned(path).await?.0)
    }

    /// A document as the transaction sees it, with its version.
    pub async fn retrieve_document_versioned(
        &mut self,
        path: &str,
    ) -> Result<(Vec<u8>, String), ClientError> {
        let database = self.database.clone();
        let r = self.client.retrieve_in(&database, path, self.id).await?;
        Ok((r.data, r.version))
    }

    /// An XML document or a binary resource as the transaction sees it,
    /// as [`Client::retrieve`](crate::Client::retrieve).
    pub async fn retrieve(&mut self, path: &str) -> Result<Retrieved, ClientError> {
        let database = self.database.clone();
        self.client.retrieve_in(&database, path, self.id).await
    }

    /// What is directly in collection `path` as the transaction sees it,
    /// or the database's top-level collections for an empty `path`, as
    /// [`Client::list_collection`](crate::Client::list_collection)
    /// (protocol 1.18). With [`retrieve`](Self::retrieve) it reads the
    /// whole database as it was when the transaction began, as an export
    /// does (decision `xml-export`).
    ///
    /// # Errors
    /// As for `Client::list_collection`; [`ClientError::Config`] if the
    /// server speaks a protocol older than 1.18, which would list what is
    /// committed now instead.
    pub async fn list_collection(&mut self, path: &str) -> Result<Listing, ClientError> {
        let database = self.database.clone();
        self.client
            .list_collection_in(&database, path, self.id)
            .await
    }

    /// Deletes a document in the transaction.
    pub async fn delete_document(&mut self, path: &str) -> Result<(), ClientError> {
        self.delete_document_if(path, None).await
    }

    /// Like [`delete_document`](Self::delete_document), only if the
    /// document is at `expected` as the transaction sees it.
    pub async fn delete_document_if(
        &mut self,
        path: &str,
        expected: Option<&str>,
    ) -> Result<(), ClientError> {
        let database = self.database.clone();
        self.client
            .delete_in(&database, path, expected, self.id)
            .await
    }

    /// Saves every step at once; when this returns, the changes are
    /// durable. Either way the transaction is over.
    ///
    /// # Errors
    /// `urdr:TXN0003` if it was over already: a step that failed while
    /// writing (such as a write conflict, `urdr:TXN0001`) or the idle
    /// timeout rolled it back.
    pub async fn commit(self) -> Result<(), ClientError> {
        let id = self.id;
        self.client
            .resource(Message::Commit(v1::Commit { transaction: id }))
            .await
    }

    /// Throws every step away. Succeeds also when the transaction is over
    /// already.
    pub async fn rollback(self) -> Result<(), ClientError> {
        let id = self.id;
        self.client
            .resource(Message::Rollback(v1::Rollback { transaction: id }))
            .await
    }
}
