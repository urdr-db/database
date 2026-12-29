//! Compiled XML Schemas, kept by content (package SA-08, decision
//! `query-schema-import`).
//!
//! Compiling a schema is slow for large ones, and every compile takes
//! places in the process-wide list of schema-defined atomic types, which
//! are freed only when the schema and every value using its types are
//! dropped (decision `user-type-values`). So the server compiles each
//! distinct schema once and keeps it here, one cache for every database
//! and user.
//!
//! An entry is found by what the caller asked for (the namespace and the
//! schema documents named) and holds the fingerprint of every document the
//! schema was read from, includes and imports too, and of every one looked
//! for and not found. Before an entry is used, each of those documents is
//! looked up again as the caller may see it and its fingerprint compared,
//! so:
//!
//! - an edited schema document takes effect at once: its fingerprint
//!   differs, and the schema is compiled again;
//! - permissions still hold: a document the caller may not read has no
//!   fingerprint, which differs, and the schema is compiled again with the
//!   caller's own rights, which then report the refusal.
//!
//! A stored document's fingerprint is its stamp, the database's
//! incarnation and the document's version ([`print_stamp`]), so the
//! check reads only the catalog, not the document: storing it again, even
//! unchanged, gives it a new version. A web copy's fingerprint is a hash of its
//! bytes, read from the server's store. Fingerprints are 64-bit SipHash
//! values with keys chosen at random when the process starts, so nobody
//! can make two collide on purpose. The cache holds at most [`CAPACITY`]
//! schemas and forgets the one used least recently.

use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::schemas::{Print, Sources};

/// The most compiled schemas kept.
pub(crate) const CAPACITY: usize = 32;

fn keys() -> &'static std::collections::hash_map::RandomState {
    static KEYS: OnceLock<std::collections::hash_map::RandomState> = OnceLock::new();
    KEYS.get_or_init(std::collections::hash_map::RandomState::new)
}

/// The fingerprint of a document's bytes.
pub(crate) fn print_bytes(bytes: &[u8]) -> u64 {
    let mut h = keys().build_hasher();
    h.write(bytes);
    h.finish()
}

/// The fingerprint of a stored document, from its stamp: the database's
/// incarnation and the document's version, which the catalog never
/// gives to other content in that database. Checking it reads nothing.
pub(crate) fn print_stamp(incarnation: u64, version: u64) -> u64 {
    let mut h = keys().build_hasher();
    h.write_u8(b's');
    h.write_u64(incarnation);
    h.write_u64(version);
    h.finish()
}

#[derive(Debug)]
struct Entry<T> {
    key: String,
    prints: Vec<Print>,
    /// The schema documents it was read from, as validation reports list
    /// them.
    used: Vec<String>,
    schema: Arc<T>,
}

/// Compiled schemas of one kind: XML Schemas, or RELAX NG grammars.
#[derive(Debug)]
pub(crate) struct SchemaCache<T> {
    /// Most recently used first.
    entries: Mutex<VecDeque<Entry<T>>>,
}

impl<T> Default for SchemaCache<T> {
    fn default() -> Self {
        Self {
            entries: Mutex::default(),
        }
    }
}

impl<T> SchemaCache<T> {
    /// The schema kept for `key`, and the documents it was read from, if
    /// every one of them still has the same fingerprint as `sources` sees
    /// it now.
    pub(crate) fn get(&self, key: &str, sources: &Sources<'_>) -> Option<(Arc<T>, Vec<String>)> {
        let (prints, used, schema) = {
            let entries = self.lock();
            let e = entries.iter().find(|e| e.key == key)?;
            (e.prints.clone(), e.used.clone(), Arc::clone(&e.schema))
        };
        // Looked up outside the lock: that may wait on storage.
        if prints
            .iter()
            .any(|p| sources.print_now(&p.source) != p.print)
        {
            return None;
        }
        let mut entries = self.lock();
        if let Some(i) = entries
            .iter()
            .position(|e| e.key == key && Arc::ptr_eq(&e.schema, &schema))
            && let Some(e) = entries.remove(i)
        {
            entries.push_front(e);
        }
        Some((schema, used))
    }

    /// Keeps `schema`, read from documents `used` with fingerprints
    /// `prints`, for `key`, in place of what was kept for it before.
    pub(crate) fn put(&self, key: &str, prints: Vec<Print>, used: Vec<String>, schema: &Arc<T>) {
        let mut entries = self.lock();
        entries.retain(|e| e.key != key);
        entries.push_front(Entry {
            key: key.to_owned(),
            prints,
            used,
            schema: Arc::clone(schema),
        });
        entries.truncate(CAPACITY);
    }

    /// How many schemas are kept.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Entry<T>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_tell_content_apart() {
        assert_eq!(print_bytes(b"<a/>"), print_bytes(b"<a/>"));
        assert_ne!(print_bytes(b"<a/>"), print_bytes(b"<b/>"));
        assert_eq!(print_stamp(1, 2), print_stamp(1, 2));
        assert_ne!(print_stamp(1, 2), print_stamp(2, 2));
        assert_ne!(print_stamp(1, 2), print_stamp(1, 3));
    }
}
