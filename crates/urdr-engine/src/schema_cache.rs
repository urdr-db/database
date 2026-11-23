//! Compiled XML Schemas, kept by content (package SA-08, decision
//! `query-schema-import`).
//!
//! Compiling a schema is slow for large ones, and every compile lists its
//! simple types in a process-wide table that never shrinks (decision
//! `user-type-values`). So the server compiles each distinct schema once
//! and keeps it here, one cache for every database and user.
//!
//! An entry is found by what the caller asked for (the namespace and the
//! schema documents named) and holds the fingerprint of every document the
//! schema was read from, includes and imports too, and of every one looked
//! for and not found. Before an entry is used, each of those documents is
//! read again as the caller may read it and its fingerprint compared, so:
//!
//! - an edited schema document takes effect at once: its fingerprint
//!   differs, and the schema is compiled again;
//! - permissions still hold: a document the caller may not read has no
//!   fingerprint, which differs, and the schema is compiled again with the
//!   caller's own rights, which then report the refusal.
//!
//! Fingerprints are 64-bit SipHash values with keys chosen at random when
//! the process starts, so nobody can make two documents collide on
//! purpose. The cache holds at most [`CAPACITY`] schemas and forgets the
//! one used least recently.

use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use urdr_xml_parse::Event;
use urdr_xml_validate::xsd::Schema;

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

/// The fingerprint of a stored document, from the events it was stored
/// from, which give back its exact markup (invariant 21).
pub(crate) fn print_events(events: &[Event]) -> u64 {
    struct Feed<H>(H);
    impl<H: Hasher> fmt::Write for Feed<H> {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.write(s.as_bytes());
            Ok(())
        }
    }
    let mut feed = Feed(keys().build_hasher());
    for e in events {
        // Writing to a hasher cannot fail.
        let _ = write!(feed, "{e:?}\u{0}");
    }
    feed.0.finish()
}

#[derive(Debug)]
struct Entry {
    key: String,
    prints: Vec<Print>,
    schema: Arc<Schema>,
}

/// The server's compiled schemas.
#[derive(Debug, Default)]
pub(crate) struct SchemaCache {
    /// Most recently used first.
    entries: Mutex<VecDeque<Entry>>,
}

impl SchemaCache {
    /// The schema kept for `key`, if every document it was read from still
    /// has the same fingerprint as `sources` reads it now.
    pub(crate) fn get(&self, key: &str, sources: &Sources<'_>) -> Option<Arc<Schema>> {
        let (prints, schema) = {
            let entries = self.lock();
            let e = entries.iter().find(|e| e.key == key)?;
            (e.prints.clone(), Arc::clone(&e.schema))
        };
        // Read outside the lock: reading may wait on storage or the web.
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
        Some(schema)
    }

    /// Keeps `schema`, read from documents with fingerprints `prints`, for
    /// `key`, in place of what was kept for it before.
    pub(crate) fn put(&self, key: &str, prints: Vec<Print>, schema: &Arc<Schema>) {
        let mut entries = self.lock();
        entries.retain(|e| e.key != key);
        entries.push_front(Entry {
            key: key.to_owned(),
            prints,
            schema: Arc::clone(schema),
        });
        entries.truncate(CAPACITY);
    }

    /// How many schemas are kept.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Entry>> {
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
        let a = [Event::Text("x".into())];
        let b = [Event::Text("y".into())];
        assert_eq!(print_events(&a), print_events(&a));
        assert_ne!(print_events(&a), print_events(&b));
    }
}
