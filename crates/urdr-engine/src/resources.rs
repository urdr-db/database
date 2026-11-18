//! Databases, collections and documents, kept in memory until the catalog
//! and node store land (P1-12, P1-13).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use urdr_xml_parse::Tree;

use crate::error::{EngineError, ErrorCode};
use crate::names;

/// What [`crate::Session::store_document`] does when the document exists
/// or not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoreMode {
    /// Fail with `urdr:RES0002` if the document exists.
    Create,
    /// Fail with `urdr:RES0001` if the document does not exist.
    Replace,
    /// Create the document, or replace it.
    #[default]
    Upsert,
}

/// A stored document: its bytes exactly as stored, and the parsed tree
/// queries navigate.
#[derive(Debug, Clone)]
struct StoredDocument {
    bytes: Arc<[u8]>,
    tree: Arc<Tree>,
}

#[derive(Debug, Default)]
struct Database {
    collections: BTreeSet<String>,
    documents: BTreeMap<String, StoredDocument>,
}

#[derive(Debug, Default)]
pub(crate) struct Resources {
    databases: RwLock<BTreeMap<String, Database>>,
}

fn not_found(what: &str, name: &str) -> EngineError {
    EngineError::new(ErrorCode::RES0001, format!("{what} {name:?} not found"))
}

fn exists(what: &str, name: &str) -> EngineError {
    EngineError::new(
        ErrorCode::RES0002,
        format!("{what} {name:?} already exists"),
    )
}

/// The parent collection of a path, if it has one.
fn parent<'a>(segments: &[&'a str], path: &'a str) -> Option<&'a str> {
    match segments.len() {
        0 | 1 => None,
        _ => {
            let last = segments.last().map_or(0, |s| s.len());
            Some(&path[..path.len() - last - 1])
        }
    }
}

impl Resources {
    fn read(&self) -> RwLockReadGuard<'_, BTreeMap<String, Database>> {
        // A poisoned lock only means another thread panicked while holding
        // it; every write below leaves the maps consistent at each step.
        self.databases.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, BTreeMap<String, Database>> {
        self.databases.write().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn create_database(&self, name: &str) -> Result<(), EngineError> {
        names::database(name)?;
        let mut dbs = self.write();
        if dbs.contains_key(name) {
            return Err(exists("database", name));
        }
        dbs.insert(name.to_owned(), Database::default());
        Ok(())
    }

    pub(crate) fn drop_database(&self, name: &str) -> Result<(), EngineError> {
        names::database(name)?;
        self.write()
            .remove(name)
            .map(drop)
            .ok_or_else(|| not_found("database", name))
    }

    pub(crate) fn create_collection(&self, database: &str, path: &str) -> Result<(), EngineError> {
        names::database(database)?;
        let segments = names::path("collection", path)?;
        let mut dbs = self.write();
        let db = dbs
            .get_mut(database)
            .ok_or_else(|| not_found("database", database))?;
        if db.collections.contains(path) || db.documents.contains_key(path) {
            return Err(exists("collection", path));
        }
        if let Some(parent) = parent(&segments, path) {
            if !db.collections.contains(parent) {
                return Err(not_found("collection", parent));
            }
        }
        db.collections.insert(path.to_owned());
        Ok(())
    }

    pub(crate) fn drop_collection(&self, database: &str, path: &str) -> Result<(), EngineError> {
        names::database(database)?;
        names::path("collection", path)?;
        let mut dbs = self.write();
        let db = dbs
            .get_mut(database)
            .ok_or_else(|| not_found("database", database))?;
        if !db.collections.remove(path) {
            return Err(not_found("collection", path));
        }
        let prefix = format!("{path}/");
        db.collections.retain(|c| !c.starts_with(&prefix));
        db.documents.retain(|d, _| !d.starts_with(&prefix));
        Ok(())
    }

    pub(crate) fn store_document(
        &self,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<(), EngineError> {
        names::database(database)?;
        let segments = names::path("document", path)?;
        let collection = parent(&segments, path).ok_or_else(|| {
            EngineError::new(
                ErrorCode::RES0003,
                format!("document path {path:?} names no collection"),
            )
        })?;
        // Parse outside the lock: a large document must not stall others.
        let tree = parse(&data)?;
        let mut dbs = self.write();
        let db = dbs
            .get_mut(database)
            .ok_or_else(|| not_found("database", database))?;
        if !db.collections.contains(collection) {
            return Err(not_found("collection", collection));
        }
        if db.collections.contains(path) {
            return Err(exists("collection", path));
        }
        let present = db.documents.contains_key(path);
        match mode {
            StoreMode::Create if present => return Err(exists("document", path)),
            StoreMode::Replace if !present => return Err(not_found("document", path)),
            _ => {}
        }
        db.documents.insert(
            path.to_owned(),
            StoredDocument {
                bytes: data.into(),
                tree,
            },
        );
        Ok(())
    }

    pub(crate) fn retrieve_document(
        &self,
        database: &str,
        path: &str,
    ) -> Result<Arc<[u8]>, EngineError> {
        names::database(database)?;
        names::path("document", path)?;
        let dbs = self.read();
        let db = dbs
            .get(database)
            .ok_or_else(|| not_found("database", database))?;
        db.documents
            .get(path)
            .map(|d| Arc::clone(&d.bytes))
            .ok_or_else(|| not_found("document", path))
    }

    /// The parsed tree of a stored document.
    pub(crate) fn tree(&self, database: &str, path: &str) -> Result<Arc<Tree>, EngineError> {
        names::database(database)?;
        names::path("document", path)?;
        let dbs = self.read();
        let db = dbs
            .get(database)
            .ok_or_else(|| not_found("database", database))?;
        db.documents
            .get(path)
            .map(|d| Arc::clone(&d.tree))
            .ok_or_else(|| not_found("document", path))
    }

    pub(crate) fn delete_document(&self, database: &str, path: &str) -> Result<(), EngineError> {
        names::database(database)?;
        names::path("document", path)?;
        let mut dbs = self.write();
        let db = dbs
            .get_mut(database)
            .ok_or_else(|| not_found("database", database))?;
        db.documents
            .remove(path)
            .map(drop)
            .ok_or_else(|| not_found("document", path))
    }
}

fn parse(data: &[u8]) -> Result<Arc<Tree>, EngineError> {
    urdr_xml_parse::parse_tree(data, urdr_xml_parse::ParseOptions::default()).map_err(doc_error)
}

fn doc_error(e: urdr_xml_parse::XmlError) -> EngineError {
    EngineError::new(
        ErrorCode::DOC0001,
        format!("{} (at byte {})", e.message(), e.offset()),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn setup() -> Resources {
        let r = Resources::default();
        r.create_database("d").unwrap();
        r.create_collection("d", "c").unwrap();
        r
    }

    fn code(r: Result<impl std::fmt::Debug, EngineError>) -> &'static str {
        r.unwrap_err().code.local_name
    }

    #[test]
    fn databases() {
        let r = setup();
        assert_eq!(code(r.create_database("d")), "RES0002");
        assert_eq!(code(r.create_database("a/b")), "RES0003");
        r.drop_database("d").unwrap();
        assert_eq!(code(r.drop_database("d")), "RES0001");
    }

    #[test]
    fn collections_need_parents() {
        let r = setup();
        assert_eq!(code(r.create_collection("d", "x/y")), "RES0001");
        r.create_collection("d", "c/sub").unwrap();
        assert_eq!(code(r.create_collection("d", "c/sub")), "RES0002");
        assert_eq!(code(r.create_collection("nope", "c")), "RES0001");
    }

    #[test]
    fn documents_round_trip_exactly() {
        let r = setup();
        let doc = b"<?xml version=\"1.0\"?>\n<!-- c --><a>&#233;<![CDATA[x]]></a>\n".to_vec();
        r.store_document("d", "c/1.xml", StoreMode::Create, doc.clone())
            .unwrap();
        assert_eq!(&*r.retrieve_document("d", "c/1.xml").unwrap(), &doc[..]);
        assert_eq!(
            code(r.store_document("d", "c/1.xml", StoreMode::Create, doc.clone())),
            "RES0002"
        );
        assert_eq!(
            code(r.store_document("d", "c/2.xml", StoreMode::Replace, doc.clone())),
            "RES0001"
        );
        r.store_document("d", "c/1.xml", StoreMode::Replace, b"<b/>".to_vec())
            .unwrap();
        assert_eq!(&*r.retrieve_document("d", "c/1.xml").unwrap(), b"<b/>");
        r.delete_document("d", "c/1.xml").unwrap();
        assert_eq!(code(r.retrieve_document("d", "c/1.xml")), "RES0001");
    }

    #[test]
    fn bad_documents_are_refused() {
        let r = setup();
        assert_eq!(
            code(r.store_document("d", "c/1.xml", StoreMode::Upsert, b"<a>".to_vec())),
            "DOC0001"
        );
        assert_eq!(
            code(r.store_document("d", "1.xml", StoreMode::Upsert, b"<a/>".to_vec())),
            "RES0003"
        );
        assert_eq!(
            code(r.store_document("d", "x/1.xml", StoreMode::Upsert, b"<a/>".to_vec())),
            "RES0001"
        );
    }

    #[test]
    fn dropping_a_collection_drops_its_contents() {
        let r = setup();
        r.create_collection("d", "c/sub").unwrap();
        r.create_collection("d", "cc").unwrap();
        r.store_document("d", "c/sub/1.xml", StoreMode::Upsert, b"<a/>".to_vec())
            .unwrap();
        r.store_document("d", "cc/1.xml", StoreMode::Upsert, b"<a/>".to_vec())
            .unwrap();
        r.drop_collection("d", "c").unwrap();
        assert_eq!(code(r.retrieve_document("d", "c/sub/1.xml")), "RES0001");
        assert!(r.retrieve_document("d", "cc/1.xml").is_ok());
        assert_eq!(code(r.create_collection("d", "c/sub")), "RES0001");
    }
}
