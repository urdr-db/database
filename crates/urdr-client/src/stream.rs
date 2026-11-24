//! Queries whose items are handed out as the server sends them, and that
//! can be stopped while they run (`Cancel`, spec/protocol §4).

use std::collections::VecDeque;

use urdr_protocol::{Message, v1};

use crate::{Client, ClientError, Item, Query, ServerError, unexpected};

/// The error code the server ends a cancelled request with.
pub const CANCELLED: &str = "urdr:CANC0001";

/// A running query. [`next`](Self::next) hands out its items one at a
/// time, as they arrive, so a large result is never held whole;
/// [`cancel`](Self::cancel) stops it on the server.
///
/// The stream borrows the client until it is dropped. Dropping it before
/// the query ends cancels the query: the client sends `Cancel` with its
/// next request and skips what the server still sends for it.
#[derive(Debug)]
pub struct QueryStream<'a> {
    client: &'a mut Client,
    id: u32,
    ready: VecDeque<Item>,
    /// The item whose pieces are still arriving.
    partial: Option<Item>,
    /// `ResultEnd`'s figures, once it came.
    end: Option<v1::ResultEnd>,
    /// Set once the request ended, with `ResultEnd` or an error.
    finished: bool,
}

impl Client {
    /// Starts a query and returns its items as they arrive: see
    /// [`QueryStream`]. An update query's changes are saved before the
    /// last item is handed out.
    pub async fn query_stream(&mut self, query: &Query) -> Result<QueryStream<'_>, ClientError> {
        self.query_stream_in(query, 0).await
    }

    /// Starts a query in transaction `txn`, or on its own for 0.
    pub(crate) async fn query_stream_in(
        &mut self,
        query: &Query,
        txn: u64,
    ) -> Result<QueryStream<'_>, ClientError> {
        let id = self.allocate_id();
        let execute = v1::Execute {
            transaction: txn,
            ..query.execute.clone()
        };
        self.send(id, Message::Execute(execute)).await?;
        Ok(QueryStream {
            client: self,
            id,
            ready: VecDeque::new(),
            partial: None,
            end: None,
            finished: false,
        })
    }
}

impl QueryStream<'_> {
    /// The next item, or `None` once the query has ended. Waiting for it
    /// can be given up, as in `tokio::select!`, without losing anything.
    pub async fn next(&mut self) -> Result<Option<Item>, ClientError> {
        loop {
            if let Some(item) = self.ready.pop_front() {
                return Ok(Some(item));
            }
            if self.finished {
                return Ok(None);
            }
            self.receive().await?;
        }
    }

    /// Server-side time in microseconds, once the query has ended.
    pub fn elapsed_micros(&self) -> Option<u64> {
        self.end.as_ref().map(|e| e.elapsed_micros)
    }

    /// How many stored documents the query changed, once it has ended.
    pub fn documents_changed(&self) -> Option<u64> {
        self.end.as_ref().map(|e| e.documents_changed)
    }

    /// Stops the query on the server and waits until it has stopped.
    /// Answers `true` if it was stopped, and `false` if it had already
    /// ended; items that had not been handed out are dropped. A cancelled
    /// step of a transaction changes nothing and leaves the transaction
    /// open.
    pub async fn cancel(&mut self) -> Result<bool, ClientError> {
        self.ready.clear();
        if self.finished {
            return Ok(false);
        }
        self.client
            .send(self.id, Message::Cancel(v1::Cancel {}))
            .await?;
        loop {
            match self.receive().await {
                Ok(()) if self.finished => return Ok(false),
                Ok(()) => self.ready.clear(),
                Err(ClientError::Server(e)) if e.code == CANCELLED => return Ok(true),
                Err(e) => return Err(e),
            }
        }
    }

    /// Reads the next frame of this request.
    async fn receive(&mut self) -> Result<(), ClientError> {
        let frame = self.client.recv().await?;
        if frame.request_id != self.id {
            // As in `Client::finish`: an error for another request (such
            // as request 0) is about the connection.
            if let Message::Error(e) = frame.message {
                self.finished = true;
                return Err(ClientError::Server(ServerError::from(e)));
            }
            return Ok(());
        }
        match frame.message {
            Message::ResultChunk(chunk) => {
                for piece in chunk.items {
                    let item = match self.partial.take() {
                        Some(mut item) => {
                            item.data.extend_from_slice(&piece.data);
                            item
                        }
                        None => Item {
                            kind: piece.kind(),
                            type_name: piece.type_name,
                            data: piece.data,
                        },
                    };
                    if piece.continued {
                        self.partial = Some(item);
                    } else {
                        self.ready.push_back(item);
                    }
                }
                Ok(())
            }
            Message::ResultEnd(end) => {
                self.end = Some(end);
                self.finished = true;
                Ok(())
            }
            Message::Error(e) => {
                self.finished = true;
                Err(ClientError::Server(ServerError::from(e)))
            }
            m => {
                self.finished = true;
                Err(unexpected("ResultChunk", &m))
            }
        }
    }
}

impl Drop for QueryStream<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.client.abandoned.push((self.id, false));
        }
    }
}
