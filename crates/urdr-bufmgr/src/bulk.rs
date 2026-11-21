//! Building a B+tree from keys that arrive in order, page by page and
//! without logging, for a copy that no recovery will ever need to rebuild.
//!
//! A put finds its leaf, logs a note and inserts; when the leaf is full it
//! splits, which logs the new page. That is the right price for a tree in
//! use, but a compaction or a backup fills an empty tree of a fresh copy
//! with keys in order, and nothing reads the copy until it is complete,
//! checkpointed and synced: a crash before that discards it. [`BulkLoad`]
//! fills each page to [`FILL_PERCENT`] (as full as in-order puts leave
//! them, see `split_point`), writes it once and logs nothing, then builds
//! the levels above in the same way.
//!
//! The caller must not let the copy be used before a checkpoint has
//! written its pages back and synced the data file
//! ([`Trees::checkpoint`]); until then, the copy's log does not describe
//! these pages.

use urdr_io::Fs;
use urdr_storage_api::{PAGE_SIZE, PageId, Result, StorageBackend};
use urdr_storage_page::node::{Node, NodeError, NodeRef, SLOT_SIZE, leaf_separator};

use crate::btree::{BTree, Trees, corrupt, node_error};

/// How full a page is packed, in percent of the space for entries and
/// fences. Keys put in order leave pages about as full: a split at the end
/// of a page keeps nine tenths of its entries on the left.
pub const FILL_PERCENT: usize = 90;

fn zero_page() -> Box<[u8; PAGE_SIZE]> {
    Box::new([0u8; PAGE_SIZE])
}

fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// The page under construction at one level.
#[derive(Debug, Default)]
struct Level {
    /// The lower fence of the page: the upper fence of the page before it.
    lower: Vec<u8>,
    /// In a leaf, the entries. In an inner page, `(upper fence of the
    /// child, child page ID)` for each child.
    entries: Vec<(Vec<u8>, Vec<u8>)>,
    /// Sum of key and value lengths of `entries`.
    bytes: usize,
    /// Pages written at this level so far.
    written: usize,
    /// The last leaf written, which still needs its right sibling's ID.
    prev: Option<PageId>,
}

impl Level {
    fn add(&mut self, key: Vec<u8>, value: Vec<u8>) {
        self.bytes += key.len() + value.len();
        self.entries.push((key, value));
    }

    /// The space the entries and fences would take with `key` and `value`
    /// added, counting `key` as the upper fence. Estimates the shared
    /// prefix from the lower fence and `key`, which may be longer than the
    /// prefix the page gets: then building it fails and the page ends
    /// earlier.
    fn need_with(&self, key: &[u8], value: &[u8]) -> usize {
        let n = self.entries.len() + 1;
        let prefix = if self.lower.is_empty() {
            0
        } else {
            common_prefix(&self.lower, key)
        };
        (self.bytes + key.len() + value.len()).saturating_sub(n * prefix)
            + n * SLOT_SIZE
            + self.lower.len()
            + key.len()
    }
}

/// Fills an empty [`BTree`] with entries in strictly increasing key order,
/// without logging. See the module documentation for when that is safe.
#[derive(Debug)]
pub struct BulkLoad {
    tree: BTree,
    /// Level 0 holds leaves.
    levels: Vec<Level>,
    /// Bytes a page may fill.
    target: usize,
    last: Option<Vec<u8>>,
}

impl BulkLoad {
    /// Starts filling `tree`, which must be empty.
    pub async fn new<B: StorageBackend, F: Fs>(t: &Trees<B, F>, tree: BTree) -> Result<Self> {
        let page = t.buffers().fix_shared(tree.root()).await?;
        let n = NodeRef::from_bytes(page.bytes()).map_err(node_error)?;
        if n.level() != 0 || !n.is_empty() {
            return Err(corrupt("a bulk load needs an empty tree"));
        }
        let capacity = n.free_space() + n.lower().len() + n.upper().len();
        drop(page);
        Ok(Self {
            tree,
            levels: vec![Level::default()],
            target: capacity * FILL_PERCENT / 100,
            last: None,
        })
    }

    /// Adds `key` with `value`. Keys must arrive in strictly increasing
    /// order.
    pub async fn push<B: StorageBackend, F: Fs>(
        &mut self,
        t: &Trees<B, F>,
        key: &[u8],
        value: &[u8],
    ) -> Result<()> {
        if self.last.as_deref().is_some_and(|l| l >= key) {
            return Err(corrupt("bulk load keys out of order"));
        }
        self.last = Some(key.to_vec());
        if !self.levels[0].entries.is_empty() && self.levels[0].need_with(key, value) > self.target
        {
            self.close(t, 0, Some(key)).await?;
        }
        self.levels[0].add(key.to_vec(), value.to_vec());
        Ok(())
    }

    /// Writes the pages still open, level by level, and makes the top one
    /// the tree's root.
    pub async fn finish<B: StorageBackend, F: Fs>(mut self, t: &Trees<B, F>) -> Result<()> {
        if self.last.is_none() {
            return Ok(());
        }
        let mut at = 0;
        loop {
            let top = at + 1 == self.levels.len();
            if top && self.levels[at].written == 0 {
                // The only page of the highest level is the root, if it
                // fits in one page.
                let level = &self.levels[at];
                if let Some(page) = build(at as u8, &level.lower, &[], &level.entries)? {
                    let mut root = t.buffers().fix_exclusive(self.tree.root()).await?;
                    install(root.bytes_mut(), &page);
                    return Ok(());
                }
            }
            self.close(t, at, None).await?;
            at += 1;
        }
    }

    /// Writes the entries of level `at` as one page, or more if they do not
    /// fit in one, and passes each page up to the level above. `next` is
    /// the key that will follow in a leaf, or `None` if nothing follows.
    async fn close<B: StorageBackend, F: Fs>(
        &mut self,
        t: &Trees<B, F>,
        at: usize,
        next: Option<&[u8]>,
    ) -> Result<()> {
        let mut rest: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        loop {
            let level = &mut self.levels[at];
            if level.entries.is_empty() {
                return Err(corrupt("bulk load entry larger than a page"));
            }
            let following = rest.first().map(|(k, _)| k.as_slice()).or(next);
            let upper = match (at, following) {
                (0, Some(f)) => leaf_separator(&level.entries[level.entries.len() - 1].0, f),
                (0, None) => Vec::new(),
                // An inner page ends where its last child ends.
                _ => level.entries[level.entries.len() - 1].0.clone(),
            };
            let Some(page) = build(at as u8, &level.lower, &upper, &level.entries)? else {
                // Prefix compression saved less than estimated: end the
                // page one entry earlier.
                if let Some(e) = level.entries.pop() {
                    level.bytes -= e.0.len() + e.1.len();
                    rest.insert(0, e);
                }
                continue;
            };
            let id = self.write(t, at, &page).await?;
            let level = &mut self.levels[at];
            level.written += 1;
            level.lower = upper.clone();
            level.entries = std::mem::take(&mut rest);
            level.bytes = level.entries.iter().map(|(k, v)| k.len() + v.len()).sum();
            self.add_child(t, at + 1, upper, id).await?;
            let level = &self.levels[at];
            if level.entries.is_empty() {
                return Ok(());
            }
            if next.is_some() {
                // More keys follow; the rest starts the next page.
                return Ok(());
            }
        }
    }

    /// Adds child `id`, which ends at `upper`, to the page open at level
    /// `at`, writing that page first if the child does not fit.
    async fn add_child<B: StorageBackend, F: Fs>(
        &mut self,
        t: &Trees<B, F>,
        at: usize,
        upper: Vec<u8>,
        id: PageId,
    ) -> Result<()> {
        if self.levels.len() == at {
            self.levels.push(Level::default());
        }
        let value = id.0.to_le_bytes();
        let level = &self.levels[at];
        if !level.entries.is_empty() && level.need_with(&upper, &value) > self.target {
            Box::pin(self.close(t, at, Some(&upper))).await?;
        }
        self.levels[at].add(upper, value.to_vec());
        Ok(())
    }

    /// Writes `page` to a new page and links the leaf before it to it.
    async fn write<B: StorageBackend, F: Fs>(
        &mut self,
        t: &Trees<B, F>,
        at: usize,
        page: &[u8; PAGE_SIZE],
    ) -> Result<PageId> {
        let bm = t.buffers();
        let mut w = bm.allocate().await?;
        let id = w.id();
        install(w.bytes_mut(), page);
        drop(w);
        if at == 0 {
            if let Some(prev) = self.levels[0].prev.replace(id) {
                let mut p = bm.fix_exclusive(prev).await?;
                Node::open_bytes(p.bytes_mut())
                    .map_err(node_error)?
                    .set_link(Some(id));
            }
        }
        Ok(id)
    }
}

/// Builds a page at `level` from `entries`, or `None` if they do not fit.
/// In an inner page each entry is a child; the last one becomes the link.
fn build(
    level: u8,
    lower: &[u8],
    upper: &[u8],
    entries: &[(Vec<u8>, Vec<u8>)],
) -> Result<Option<Box<[u8; PAGE_SIZE]>>> {
    let mut page = zero_page();
    let (slots, link) = if level == 0 {
        (entries, None)
    } else {
        let Some(((_, last), slots)) = entries.split_last() else {
            return Err(corrupt("bulk load inner page without children"));
        };
        let id = last
            .as_slice()
            .try_into()
            .map_err(|_| corrupt("inner value is not a page ID"))?;
        (slots, Some(PageId(u64::from_le_bytes(id))))
    };
    let mut node = Node::init_bytes(&mut page, level, lower, upper, link).map_err(node_error)?;
    for (k, v) in slots {
        match node.insert(k, v) {
            Ok(()) => {}
            Err(NodeError::Full) => return Ok(None),
            Err(e) => return Err(node_error(e)),
        }
    }
    Ok(Some(page))
}

/// Copies the node in `page` into `target`, keeping `target`'s LSN and the
/// rest of its header except the page type.
fn install(target: &mut [u8; PAGE_SIZE], page: &[u8; PAGE_SIZE]) {
    const TYPE_AT: usize = 6;
    let header = urdr_storage_api::PAGE_HEADER_SIZE;
    target[TYPE_AT] = page[TYPE_AT];
    target[header..].copy_from_slice(&page[header..]);
}
