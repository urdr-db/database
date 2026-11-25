//! The name dictionary: element and attribute names (prefix, local name,
//! namespace URI) stored once per database and referred to by a 32-bit ID.
//!
//! Names are never removed and are not versioned: an ID allocated by a
//! transaction that aborts is simply unused. A name's dictionary entry is
//! logged before any record that uses it can commit (see
//! [`Names::intern`]), so a committed record never refers to a lost name.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_bufmgr::btree::BTree;
use urdr_io::Fs;
use urdr_txn::Database;

use crate::error::{Result, corrupt};
use crate::record::{Reader, put_varint};

/// An expanded name with the prefix it was written with.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Name {
    /// The prefix as written.
    pub prefix: Option<String>,
    /// The local part.
    pub local: String,
    /// The namespace URI.
    pub uri: Option<String>,
}

impl Name {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for s in [
            self.prefix.as_deref(),
            Some(self.local.as_str()),
            self.uri.as_deref(),
        ] {
            match s {
                None => put_varint(&mut out, 0),
                Some(s) => {
                    put_varint(&mut out, s.len() as u64 + 1);
                    out.extend_from_slice(s.as_bytes());
                }
            }
        }
        out
    }

    fn decode(b: &[u8]) -> Result<Self> {
        let mut r = Reader::new(b);
        let prefix = r.opt_string_pub()?;
        let local = r
            .opt_string_pub()?
            .ok_or_else(|| corrupt("name without a local part"))?;
        let uri = r.opt_string_pub()?;
        Ok(Self { prefix, local, uri })
    }
}

/// Names by dictionary ID, shared.
pub(crate) type ById = Arc<HashMap<u32, Arc<Name>>>;

const BY_NAME: u8 = b'q';
const BY_ID: u8 = b'i';

/// The dictionary of one database.
pub(crate) struct Names<F: Fs + Clone> {
    db: Database<F>,
    tree: BTree,
    ids: RefCell<HashMap<Name, u32>>,
    names: RefCell<HashMap<u32, Arc<Name>>>,
    next: Cell<u32>,
    /// IDs whose entries are not logged yet.
    pending: RefCell<HashSet<u32>>,
    /// Every name by ID, as [`Names::all`] last read them, with the next
    /// free ID at that time: the dictionary only grows, so the copy is
    /// whole for as long as no ID was handed out since.
    table: RefCell<Option<(u32, ById)>>,
}

impl<F: Fs + Clone> Names<F> {
    pub(crate) async fn open(db: &Database<F>) -> Result<Self> {
        let tree = db.named_tree("nodes.names").await?;
        let mut next = 1u32;
        tree.scan(db.trees(), &[BY_ID], |k, _| {
            if k.first() != Some(&BY_ID) || k.len() != 5 {
                return false;
            }
            let id = u32::from_be_bytes([k[1], k[2], k[3], k[4]]);
            next = next.max(id.saturating_add(1));
            true
        })
        .await?;
        Ok(Self {
            db: db.clone(),
            tree,
            ids: RefCell::default(),
            names: RefCell::default(),
            next: Cell::new(next),
            pending: RefCell::default(),
            table: RefCell::default(),
        })
    }

    /// The ID of `name`, allocating one if needed. Returns only once the
    /// name's entry is logged, so a commit after this call makes it durable.
    pub(crate) async fn intern(&self, name: &Name) -> Result<u32> {
        let key = {
            let mut k = vec![BY_NAME];
            k.extend_from_slice(&name.encode());
            k
        };
        loop {
            let cached = self.ids.borrow().get(name).copied();
            if let Some(id) = cached {
                if self.pending.borrow().contains(&id) {
                    urdr_txn::yield_now().await;
                    continue;
                }
                return Ok(id);
            }
            if let Some(v) = self.tree.get(self.db.trees(), &key).await? {
                let id = u32::from_le_bytes(
                    v.try_into()
                        .map_err(|_| corrupt("name ID is not 4 bytes"))?,
                );
                self.ids.borrow_mut().insert(name.clone(), id);
                return Ok(id);
            }
            if self.ids.borrow().contains_key(name) {
                continue;
            }
            let id = self.next.get();
            if id == u32::MAX {
                return Err(corrupt("name dictionary is full"));
            }
            self.next.set(id + 1);
            self.ids.borrow_mut().insert(name.clone(), id);
            self.pending.borrow_mut().insert(id);
            let mut by_id = vec![BY_ID];
            by_id.extend_from_slice(&id.to_be_bytes());
            let r1 = self.tree.put(self.db.trees(), &by_id, &name.encode()).await;
            let r2 = match r1 {
                Ok(()) => {
                    self.tree
                        .put(self.db.trees(), &key, &id.to_le_bytes())
                        .await
                }
                Err(e) => Err(e),
            };
            self.pending.borrow_mut().remove(&id);
            if let Err(e) = r2 {
                self.ids.borrow_mut().remove(name);
                return Err(e.into());
            }
            return Ok(id);
        }
    }

    /// Every name in the dictionary, by ID. The names are read from the
    /// tree once and kept until a name is added, so asking again costs
    /// nothing while the dictionary stays as it is, which a query asks
    /// for every time it reads documents.
    pub(crate) async fn all(&self) -> Result<ById> {
        if let Some((next, table)) = &*self.table.borrow()
            && *next == self.next.get()
        {
            return Ok(Arc::clone(table));
        }
        // An ID is handed out before its entry is written: a scan made
        // meanwhile is not kept, as it may miss that entry.
        let next = self.next.get();
        let settled = self.pending.borrow().is_empty();
        let mut out = HashMap::new();
        let mut bad = None;
        self.tree
            .scan(self.db.trees(), &[BY_ID], |k, v| {
                if k.first() != Some(&BY_ID) {
                    return false;
                }
                let parsed = <[u8; 4]>::try_from(&k[1..])
                    .map_err(|_| corrupt("name ID is not 4 bytes"))
                    .and_then(|id| Ok((u32::from_be_bytes(id), Name::decode(v)?)));
                match parsed {
                    Ok((id, name)) => {
                        out.insert(id, Arc::new(name));
                        true
                    }
                    Err(e) => {
                        bad = Some(e);
                        false
                    }
                }
            })
            .await?;
        if let Some(e) = bad {
            return Err(e);
        }
        let out = Arc::new(out);
        if settled && self.pending.borrow().is_empty() && next == self.next.get() {
            *self.table.borrow_mut() = Some((next, Arc::clone(&out)));
        }
        Ok(out)
    }

    /// The name with ID `id`.
    pub(crate) async fn get(&self, id: u32) -> Result<Arc<Name>> {
        if let Some(n) = self.names.borrow().get(&id) {
            return Ok(Arc::clone(n));
        }
        let mut key = vec![BY_ID];
        key.extend_from_slice(&id.to_be_bytes());
        let v = self
            .tree
            .get(self.db.trees(), &key)
            .await?
            .ok_or_else(|| corrupt(format!("name {id} is not in the dictionary")))?;
        let n = Arc::new(Name::decode(&v)?);
        self.names.borrow_mut().insert(id, Arc::clone(&n));
        Ok(n)
    }
}
