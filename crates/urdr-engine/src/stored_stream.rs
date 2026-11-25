//! Reading a stored document a few chunks at a time for a streamed
//! transformation (X-05, decision `xslt-streaming-executor`).
//!
//! A snapshot lives on its database's thread, so each read stays there
//! between jobs ([`OpenReads`]), with its chunk cursor; the transforming
//! thread asks for the next chunks with one job per batch
//! ([`StoredReader::next`]) and turns their records into parser events
//! itself. Only the chunk directory and one batch of chunks are in memory
//! at a time.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use urdr_nodestore::{ChunkCursor, NameTable, RecordEvents};
use urdr_xml_parse::{Event, QName};

use crate::error::EngineError;
use crate::resources::{Resources, catalog_error, split_document, storage_error};
use crate::txns::Scope;

/// Chunks read per job: about 256 KiB of records.
const BATCH: usize = 64;

/// A read left open this long without a job is dropped, in case the
/// thread reading it went away without closing it.
const READ_IDLE: Duration = Duration::from_secs(600);

/// The streamed reads open on a database thread.
#[derive(Default)]
pub(crate) struct OpenReads {
    reads: RefCell<HashMap<u64, OpenRead>>,
    next: Cell<u64>,
}

struct OpenRead {
    snapshot: urdr_txn::Snapshot,
    /// `None` while a batch of chunks loads.
    cursor: Option<ChunkCursor>,
    used: Instant,
}

impl OpenReads {
    /// Whether no read is open.
    pub(crate) fn is_empty(&self) -> bool {
        self.reads.borrow().is_empty()
    }

    fn open(&self, snapshot: urdr_txn::Snapshot, cursor: ChunkCursor) -> u64 {
        let now = Instant::now();
        let mut reads = self.reads.borrow_mut();
        reads.retain(|_, r| now.duration_since(r.used) < READ_IDLE);
        let id = self.next.get() + 1;
        self.next.set(id);
        reads.insert(
            id,
            OpenRead {
                snapshot,
                cursor: Some(cursor),
                used: now,
            },
        );
        id
    }

    fn close(&self, id: u64) {
        self.reads.borrow_mut().remove(&id);
    }
}

/// A stored XML document read for a streamed transformation, from the
/// transforming thread.
pub(crate) struct StoredReader<'r> {
    resources: &'r Resources,
    database: String,
    id: u64,
    names: NameTable,
    events: RecordEvents,
    done: bool,
}

impl<'r> StoredReader<'r> {
    /// Opens document `path` of `database` as `user` may read it.
    ///
    /// # Errors
    /// `urdr:PERM0001` without read access, `urdr:RES0001` when there is
    /// no such XML document, and storage errors.
    pub(crate) fn open(
        resources: &'r Resources,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<Self, EngineError> {
        let (collection, name) = split_document(path)?;
        crate::names::database(database)?;
        resources.check(
            user,
            &urdr_security::access::Action::Read {
                database,
                collection: &collection,
            },
        )?;
        let user = user.to_owned();
        let path = path.to_owned();
        let (id, names) = resources.call(database, move |ctx| {
            Box::pin(async move {
                let snapshot = crate::txns::snapshot(ctx, Scope::Auto, &user)?;
                let cursor = match ctx
                    .catalog
                    .open_xml_cursor(&snapshot, &collection, &name)
                    .await
                {
                    Ok(Some(c)) => c,
                    Ok(None) => {
                        return Err(crate::resources::not_xml(
                            ctx,
                            &snapshot,
                            &collection,
                            &name,
                            &path,
                        )
                        .await);
                    }
                    Err(e) => return Err(catalog_error(e)),
                };
                let names = ctx
                    .catalog
                    .nodes()
                    .name_table()
                    .await
                    .map_err(|e| storage_error(e.to_string()))?;
                Ok((ctx.reads.open(snapshot, cursor), names))
            })
        })?;
        Ok(Self {
            resources,
            database: database.to_owned(),
            id,
            names,
            events: RecordEvents::default(),
            done: false,
        })
    }

    /// Adds the events of the next chunks to `out`; `false` once the
    /// document has ended (its last events are then in `out`).
    ///
    /// # Errors
    /// Storage errors, and a damaged document.
    pub(crate) fn next(&mut self, out: &mut Vec<Event>) -> Result<bool, EngineError> {
        if self.done {
            return Ok(false);
        }
        let id = self.id;
        let chunks = self.resources.call(&self.database, move |ctx| {
            Box::pin(async move {
                // The cursor is taken out while the chunks load, so that
                // no borrow is held across an await; the read stays open.
                let (mut cursor, snapshot) = {
                    let mut reads = ctx.reads.reads.borrow_mut();
                    let read = reads.get_mut(&id).ok_or_else(|| {
                        storage_error("the streamed read of the document was closed")
                    })?;
                    read.used = Instant::now();
                    let cursor = read.cursor.take().ok_or_else(|| {
                        storage_error("the streamed read of the document is busy")
                    })?;
                    (cursor, read.snapshot.clone())
                };
                if cursor.is_done() {
                    if let Some(read) = ctx.reads.reads.borrow_mut().get_mut(&id) {
                        read.cursor = Some(cursor);
                    }
                    return Ok(None);
                }
                let chunks = ctx
                    .catalog
                    .nodes()
                    .read_next(&snapshot, &mut cursor, BATCH)
                    .await
                    .map_err(|e| storage_error(e.to_string()));
                if let Some(read) = ctx.reads.reads.borrow_mut().get_mut(&id) {
                    read.cursor = Some(cursor);
                }
                let chunks = chunks?;
                Ok(Some(chunks))
            })
        })?;
        let names = &self.names;
        let name = |id: u32| match names.get(id) {
            Some(n) => QName {
                prefix: n.prefix.clone(),
                local: n.local.clone(),
                uri: n.uri.clone(),
            },
            None => QName {
                prefix: None,
                local: String::new(),
                uri: None,
            },
        };
        match chunks {
            Some(chunks) => {
                let records = chunks
                    .into_records()
                    .map_err(|e| storage_error(e.to_string()))?;
                for r in &records {
                    self.events.push(r, &name, out);
                }
                Ok(true)
            }
            None => {
                self.events.finish(&name, out);
                self.done = true;
                Ok(false)
            }
        }
    }
}

impl Drop for StoredReader<'_> {
    fn drop(&mut self) {
        let id = self.id;
        let _ = self.resources.call(&self.database, move |ctx| {
            Box::pin(async move {
                ctx.reads.close(id);
                Ok(())
            })
        });
    }
}
