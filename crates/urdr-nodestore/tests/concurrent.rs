//! Many readers and writers of the node store at once, in the
//! deterministic simulator.
//!
//! The tasks share a small set of named documents. A table in the same
//! database gives each name's document ID, as the catalog does, and every
//! change writes both in one transaction. Writers store new documents, edit
//! stored ones as new versions, delete them, and commit or roll back, while
//! another task collects garbage and writes checkpoints. A reader takes a
//! snapshot and must find, for as long as it holds it, exactly the
//! documents the table names in it, each with the content its ID was
//! stored with, whichever way it reads them. A crash at the end must leave
//! the same, with every change whose commit was answered.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, NodeStoreError, OrdPath, StoredDocument};
use urdr_sim::{FaultConfig, Runner, SimFs, SimHandle};
use urdr_txn::{Database, DbConfig, Snapshot, TxnError, VTree};
use urdr_wal::WalConfig;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-conc!!";

/// Names the tasks share: few, so that they meet.
const NAMES: u64 = 6;
const WRITERS: usize = 3;
const READERS: usize = 3;
/// Changes each writer tries, and snapshots each reader takes.
const TURNS: usize = 12;

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            // Fewer pages than the documents take, so pages are evicted
            // and read back while others use them.
            capacity: 48,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 1024 * 1024,
        },
    }
}

type Result<T> = std::result::Result<T, String>;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// What every task works with.
#[derive(Clone)]
struct World {
    h: SimHandle,
    db: Database<SimFs>,
    store: Rc<NodeStore<SimFs>>,
    /// Name to document ID.
    table: VTree,
    /// The last document ID given out.
    last: Rc<Cell<u64>>,
    /// The paragraphs of every document ever stored, by its ID, whether
    /// or not its transaction committed.
    stored: Rc<RefCell<BTreeMap<u64, Vec<String>>>>,
    /// Documents whose commit was answered, by name: the newest ID, or
    /// `None` for a deletion. With the transaction's commit order given by
    /// write conflicts on the name, the last answer is the newest.
    answered: Rc<RefCell<BTreeMap<u64, Option<u64>>>>,
}

fn xml(paragraphs: &[String]) -> String {
    let mut out = format!("<d count=\"{}\">", paragraphs.len());
    for p in paragraphs {
        out.push_str("<p>");
        out.push_str(p);
        out.push_str("</p>");
    }
    out.push_str("</d>");
    out
}

impl World {
    async fn open(h: &SimHandle, db: Database<SimFs>) -> Self {
        let store = Rc::new(NodeStore::open(&db).await.unwrap());
        let table = VTree::named(&db, "names").await.unwrap();
        Self {
            h: h.clone(),
            db,
            store,
            table,
            last: Rc::default(),
            stored: Rc::default(),
            answered: Rc::default(),
        }
    }

    /// Words that hardly repeat, so chunks do not shrink to nothing.
    fn paragraph(&self) -> String {
        (0..1 + self.h.random_below(40))
            .map(|_| format!("{:x} ", self.h.random_u64()))
            .collect()
    }

    async fn id_of(&self, snapshot: &Snapshot, name: u64) -> Result<Option<u64>> {
        let id = self
            .table
            .get(&self.db, snapshot, &name.to_be_bytes())
            .await
            .map_err(text)?;
        Ok(id.map(|v| u64::from_be_bytes(v.try_into().unwrap())))
    }

    /// One change of one name. `Ok(false)` if it met a
    /// write conflict, which rolls the change back.
    async fn change(&self) -> Result<bool> {
        let name = self.h.random_below(NAMES);
        let txn = self.db.begin().await.map_err(text)?;
        let old = self.id_of(txn.snapshot(), name).await?;
        // The name is taken first, so two writers meet on it and nowhere
        // else.
        let id = self.last.get() + 1;
        self.last.set(id);
        let delete = old.is_some() && self.h.random_chance(0.2);
        let claimed = if delete {
            self.table
                .delete(&txn, &name.to_be_bytes())
                .await
                .map(|_| ())
        } else {
            self.table
                .put(&txn, &name.to_be_bytes(), &id.to_be_bytes())
                .await
        };
        match claimed {
            Ok(()) => {}
            Err(TxnError::WriteConflict) => {
                txn.abort().await.map_err(text)?;
                return Ok(false);
            }
            Err(e) => return Err(text(e)),
        }
        let written = self.write(&txn, old, id, delete).await;
        match written {
            Ok(()) => {}
            // The garbage collector locks a record while it tidies it, and a
            // writer that meets the lock gets a conflict
            // (`docs/storage/mvcc.md`).
            Err(NodeStoreError::Txn(TxnError::WriteConflict)) => {
                txn.abort().await.map_err(text)?;
                return Ok(false);
            }
            Err(e) => return Err(format!("writing document {id} after {old:?}: {e}")),
        }
        if self.h.random_chance(0.2) {
            txn.abort().await.map_err(text)?;
            return Ok(true);
        }
        txn.commit().await.map_err(text)?;
        self.answered
            .borrow_mut()
            .insert(name, (!delete).then_some(id));
        Ok(true)
    }

    async fn write(
        &self,
        txn: &urdr_txn::Txn<SimFs>,
        old: Option<u64>,
        id: u64,
        delete: bool,
    ) -> std::result::Result<(), NodeStoreError> {
        if !delete {
            match old {
                Some(old) if self.h.random_chance(0.7) => self.edit(txn, old, id).await?,
                _ => {
                    let paragraphs: Vec<String> = (0..1 + self.h.random_below(40))
                        .map(|_| self.paragraph())
                        .collect();
                    self.stored.borrow_mut().insert(id, paragraphs.clone());
                    self.store
                        .store_xml(txn, id, xml(&paragraphs).as_bytes())
                        .await?;
                }
            }
        }
        if let Some(old) = old {
            self.store.delete(txn, old).await?;
        }
        Ok(())
    }

    /// Stores `old` with a few paragraphs changed, added and removed as
    /// its new version `id`, keeping the labels of the others.
    async fn edit(
        &self,
        txn: &urdr_txn::Txn<SimFs>,
        old: u64,
        id: u64,
    ) -> std::result::Result<(), NodeStoreError> {
        let doc = self.store.read(txn.snapshot(), old).await?.unwrap();
        let labels = labels(&doc);
        // The element, its attribute, then each paragraph and its text.
        let mut kept: Vec<Option<OrdPath>> = labels[..2].iter().cloned().map(Some).collect();
        let mut paragraphs = Vec::new();
        let before = self.stored.borrow()[&old].clone();
        for (p, l) in before.into_iter().zip(labels[2..].chunks(2)) {
            match self.h.random_below(20) {
                0 => continue,
                1 => paragraphs.push(self.paragraph()),
                2 => {
                    paragraphs.push(self.paragraph());
                    kept.extend([None, None]);
                    paragraphs.push(p);
                }
                _ => paragraphs.push(p),
            }
            kept.extend(l.iter().cloned().map(Some));
        }
        if paragraphs.is_empty() {
            paragraphs.push(self.paragraph());
            kept.extend([None, None]);
        }
        self.stored.borrow_mut().insert(id, paragraphs.clone());
        let events =
            urdr_xml_parse::parse_to_events(xml(&paragraphs).as_bytes(), Default::default())
                .unwrap();
        self.store
            .store_version(txn, &doc, id, id, &events, &kept)
            .await?;
        Ok(())
    }

    /// Reads document `id` in one of the ways there are and holds it to
    /// what was stored.
    async fn read(&self, snapshot: &Snapshot, id: u64) -> Result<()> {
        let want = self.stored.borrow()[&id].clone();
        let gone = || format!("document {id} is named but not there");
        let doc = match self.h.random_below(3) {
            0 => self
                .store
                .read(snapshot, id)
                .await
                .map_err(text)?
                .ok_or_else(gone)?,
            1 => {
                // A few chunks at a time, with others in between.
                let mut cursor = self
                    .store
                    .open_cursor(snapshot, id)
                    .await
                    .map_err(text)?
                    .ok_or_else(gone)?;
                let mut all = self
                    .store
                    .read_next(snapshot, &mut cursor, 2)
                    .await
                    .map_err(text)?;
                while !cursor.is_done() {
                    self.pause().await;
                    let next = self
                        .store
                        .read_next(snapshot, &mut cursor, 2)
                        .await
                        .map_err(text)?;
                    all.append(next).map_err(text)?;
                }
                let names = self.store.name_table().await.map_err(text)?;
                all.decode(&names).map_err(text)?
            }
            _ => return self.read_part(snapshot, id, &want).await,
        };
        if doc.to_xml() != xml(&want) {
            return Err(format!("document {id} is not what was stored"));
        }
        Ok(())
    }

    /// Reads one paragraph of document `id` by its label.
    async fn read_part(&self, snapshot: &Snapshot, id: u64, want: &[String]) -> Result<()> {
        let whole = self
            .store
            .read(snapshot, id)
            .await
            .map_err(text)?
            .ok_or_else(|| format!("document {id} is named but not there"))?;
        self.pause().await;
        let at = self.h.random_below(want.len() as u64) as usize;
        let label = labels(&whole)[2 + 2 * at].clone();
        let part = self
            .store
            .read_partial(snapshot, id, std::slice::from_ref(&label))
            .await
            .map_err(text)?
            .ok_or_else(|| format!("document {id} lost paragraph {at}"))?;
        let node = part
            .find(&label)
            .ok_or_else(|| format!("document {id}: no node {label}"))?;
        if urdr_xdm::TreeSource::string_value(&part, node) != want[at] {
            return Err(format!("document {id}: paragraph {at} differs"));
        }
        Ok(())
    }

    /// Holds everything `snapshot` sees to the names it sees.
    async fn check(&self, snapshot: &Snapshot) -> Result<BTreeMap<u64, u64>> {
        let mut seen = BTreeMap::new();
        for name in 0..NAMES {
            if let Some(id) = self.id_of(snapshot, name).await? {
                self.read(snapshot, id).await?;
                seen.insert(name, id);
            }
            self.pause().await;
        }
        // Replaced, deleted, rolled back and unfinished documents are not
        // there.
        let last = self.last.get();
        for id in last.saturating_sub(8).max(1)..=last {
            let there = self.store.exists(snapshot, id).await.map_err(text)?;
            if there != seen.values().any(|s| *s == id) {
                return Err(format!(
                    "document {id} is {} in a snapshot that sees {seen:?}",
                    if there { "there" } else { "missing" }
                ));
            }
        }
        Ok(seen)
    }

    async fn pause(&self) {
        let wait = self.h.random_below(200_000);
        self.h.sleep(Duration::from_nanos(wait)).await;
    }
}

fn labels(doc: &StoredDocument) -> Vec<OrdPath> {
    doc.records()
        .iter()
        .filter_map(|r| r.label.clone())
        .skip(1)
        .collect()
}

#[test]
fn readers_and_writers_see_whole_documents() {
    Runner::new("readers_and_writers_see_whole_documents")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            let world = h
                .block_on(async {
                    let db = Database::create(&fs, Path::new(DIR), ID, config())
                        .await
                        .unwrap();
                    World::open(&h, db).await
                })
                .map_err(text)?;
            let mut tasks = Vec::new();
            for _ in 0..WRITERS {
                let w = world.clone();
                tasks.push(h.spawn(async move {
                    for _ in 0..TURNS {
                        w.change().await?;
                        w.pause().await;
                    }
                    Ok::<(), String>(())
                }));
            }
            for _ in 0..READERS {
                let w = world.clone();
                tasks.push(h.spawn(async move {
                    for _ in 0..TURNS {
                        let snapshot = w.db.snapshot();
                        let seen = w.check(&snapshot).await?;
                        // The same snapshot, later: nothing moved.
                        w.pause().await;
                        let again = w.check(&snapshot).await?;
                        if again != seen {
                            return Err(format!("a snapshot saw {seen:?}, then {again:?}"));
                        }
                    }
                    Ok(())
                }));
            }
            let w = world.clone();
            tasks.push(h.spawn(async move {
                for turn in 0..TURNS {
                    w.pause().await;
                    if turn % 4 == 3 {
                        w.db.checkpoint().await.map_err(text)?;
                    } else {
                        w.db.collect_garbage().await.map_err(text)?;
                    }
                }
                Ok(())
            }));
            h.block_on(async {
                for t in tasks {
                    t.await?;
                }
                Ok::<(), String>(())
            })
            .map_err(text)??;

            sim.crash();
            let (last, stored, answered) = (world.last, world.stored, world.answered);
            h.block_on(async {
                let db = Database::open(&fs, Path::new(DIR), config())
                    .await
                    .map_err(text)?;
                let mut world = World::open(&h, db).await;
                world.last = last;
                world.stored = stored;
                let seen = world.check(&world.db.snapshot()).await?;
                let want: BTreeMap<u64, u64> = answered
                    .borrow()
                    .iter()
                    .filter_map(|(name, id)| id.map(|id| (*name, id)))
                    .collect();
                if seen != want {
                    return Err(format!("after a crash {seen:?}, answered {want:?}"));
                }
                Ok(())
            })
            .map_err(text)?
        });
}
