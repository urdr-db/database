//! Bulk import mode (decision `bulk-import`): a big import defers the value
//! index of each collection it fills, which stores the documents several
//! times faster, and builds the index in one step at its end.
//!
//! Until then each document is visible as soon as it is stored, and
//! queries in a deferred collection give the same answers without the
//! value index. A database thread also builds deferred indexes once it has
//! been idle for [`BUILD_IDLE`](crate::worker::BUILD_IDLE), and opening a
//! database builds them, so an import cut short leaves no index off for
//! long.

use std::path::Path;

use urdr_security::access::Action;

use crate::resources::{Resources, catalog_error};
use crate::{EngineError, ErrorCode, Session};

/// An import in [`Bulk::Auto`] mode defers the value index once the XML
/// files it is given hold at least this much. Below it, keeping the index
/// entry by entry costs less than building it again from all the
/// collection's documents.
pub const BULK_IMPORT_BYTES: u64 = 16 * 1024 * 1024;

/// Whether an import defers the value index of the collections it fills.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Bulk {
    /// When the files to import hold at least [`BULK_IMPORT_BYTES`] of XML.
    #[default]
    Auto,
    /// Always.
    Always,
    /// Never: every document's value entries are written as it is stored.
    Never,
}

impl Bulk {
    /// Whether an import of `source` defers the value index.
    pub(crate) fn applies(self, source: &Path) -> bool {
        match self {
            Bulk::Auto => xml_bytes(source) >= BULK_IMPORT_BYTES,
            Bulk::Always => true,
            Bulk::Never => false,
        }
    }
}

/// Bytes of the `.xml` files an import of `source` reads: the file itself,
/// or those in the folder and its sub-folders. Symbolic links and files
/// that cannot be read count nothing, as the import skips them.
pub(crate) fn xml_bytes(source: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(source) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    let mut total = 0;
    let mut pending = vec![source.to_owned()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => pending.push(path),
                Ok(t)
                    if t.is_file()
                        && crate::import::import_kind(&path) == crate::import::ImportKind::Xml =>
                {
                    total += entry.metadata().map_or(0, |m| m.len());
                }
                _ => {}
            }
        }
    }
    total
}

impl Resources {
    pub(crate) fn defer_value_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<bool, EngineError> {
        crate::names::path("collection", collection)?;
        crate::names::database(database)?;
        self.check(
            user,
            &Action::Write {
                database,
                collection,
            },
        )?;
        let collection = collection.to_owned();
        self.worker(database)?.call(move |ctx| {
            Box::pin(async move {
                ctx.catalog
                    .defer_value_index(&collection)
                    .await
                    .map_err(catalog_error)
            })
        })
    }

    pub(crate) fn build_value_indexes(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<(), EngineError> {
        crate::names::path("collection", collection)?;
        crate::names::database(database)?;
        // The build rewrites the whole database's value index while every
        // write to the database waits, however small `collection` is, so
        // it needs `manage` on the database, as compaction does.
        if !self.may_build_value_indexes(user, database) {
            return Err(EngineError::new(
                ErrorCode::PERM0001,
                format!(
                    "user {user} may not build the value indexes of database {database}: \
                     that needs manage on it"
                ),
            ));
        }
        let worker = self.worker(database)?;
        let dir = worker.dir().to_path_buf();
        let disk = std::sync::Arc::clone(&self.disk);
        // A build changes what a running backup still has to read, so it
        // waits for the backup to end (decision `copy-in-pieces`).
        crate::copies::when_not_copied(&worker, move |ctx| {
            let (disk, dir) = (std::sync::Arc::clone(&disk), dir.clone());
            Box::pin(async move { crate::worker::build_indexes(ctx, &disk, &dir).await })
        })
    }

    pub(crate) fn set_value_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        on: Option<bool>,
    ) -> Result<bool, EngineError> {
        crate::names::path("collection", collection)?;
        crate::names::database(database)?;
        self.check(
            user,
            &Action::ManageCollection {
                database,
                path: collection,
            },
        )?;
        if on == Some(true) {
            self.disk.check(self.root(), 0)?;
        }
        let path = collection.to_owned();
        let changed = self.call(database, move |ctx| {
            Box::pin(crate::resources::in_txn(ctx, async move |txn| match on {
                Some(on) => ctx
                    .catalog
                    .set_value_index(txn, &path, on)
                    .await
                    .map_err(catalog_error),
                // Nothing to change, but a missing collection still fails.
                None => match ctx.catalog.collection(txn.snapshot(), &path).await {
                    Ok(Some(_)) => Ok(false),
                    Ok(None) => Err(crate::resources::not_found("collection", &path)),
                    Err(e) => Err(catalog_error(e)),
                },
            }))
        })?;
        // The build pauses writes to the whole database, so it runs now
        // only for a user who may cause that pause; otherwise, or if it
        // cannot run now, the database builds it once idle.
        if changed && on == Some(true) && self.may_build_value_indexes(user, database) {
            let _ = self.build_value_indexes(user, database, collection);
        }
        Ok(changed)
    }

    /// Whether `user` may build the deferred value indexes of database
    /// `name`: that needs `manage` on it.
    pub(crate) fn may_build_value_indexes(&self, user: &str, name: &str) -> bool {
        self.access().allowed(user, &Action::DropDatabase(name))
    }
}

impl Session {
    /// Turns off the value index of `collection` for a bulk import
    /// (decision `bulk-import`): documents stored in it from now on go in
    /// without value entries, several times faster, and each is visible
    /// as soon as it is stored. Queries in the collection give the same
    /// answers without the index, more slowly, until
    /// [`build_value_indexes`](Self::build_value_indexes). Returns whether
    /// the index was on. Needs `write` on the collection.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `write`, `urdr:RES0001` if the database or
    /// the collection does not exist, `urdr:STOR0001` if the storage
    /// failed.
    pub fn defer_value_index(&self, database: &str, collection: &str) -> Result<bool, EngineError> {
        self.engine
            .resources
            .defer_value_index(&self.user, database, collection.trim_matches('/'))
    }

    /// Turns the value index of `collection` on or off: its
    /// `path_index` setting (decision `index-admin`). Returns whether the
    /// setting changed. Needs `manage` on the collection.
    ///
    /// Turned off, lookups in the collection use the path index at once,
    /// and its entries are dropped, and their space comes back, at the
    /// next value index build. Turned on, the index is built from the
    /// documents like one a bulk import deferred: at once when this user
    /// has `manage` on the database and no other transaction is running,
    /// otherwise once the database has been idle for five minutes, at its
    /// next open, or at [`build_value_indexes`](Self::build_value_indexes).
    /// Queries give the same answers meanwhile, more slowly.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `manage` on the collection, `urdr:RES0001`
    /// if the database or the collection does not exist, `urdr:STOR0001`
    /// if the storage failed.
    pub fn set_value_index(
        &self,
        database: &str,
        collection: &str,
        on: bool,
    ) -> Result<bool, EngineError> {
        self.set_collection_settings(database, collection, Some(on))
    }

    /// Changes the settings of `collection` that are `Some`, as the
    /// protocol's `SetCollectionSettings` does: today only the value index
    /// ([`set_value_index`](Self::set_value_index)). With nothing to
    /// change it changes nothing, but still fails as a change would.
    /// Returns whether a setting changed. Needs `manage` on the
    /// collection.
    ///
    /// # Errors
    /// As [`set_value_index`](Self::set_value_index).
    pub fn set_collection_settings(
        &self,
        database: &str,
        collection: &str,
        value_index: Option<bool>,
    ) -> Result<bool, EngineError> {
        self.engine.resources.set_value_index(
            &self.user,
            database,
            collection.trim_matches('/'),
            value_index,
        )
    }

    /// Builds every value index of `database` that
    /// [`defer_value_index`](Self::defer_value_index) turned off, from the
    /// documents, in one step, and turns it on again. Writes to the
    /// whole database wait meanwhile, so this needs `manage` on the
    /// database, as [`compact_database`](Self::compact_database) does;
    /// `collection` names the collection the import filled, and `write`
    /// on it alone is not enough. Without `manage`, the database builds
    /// the indexes itself once it has been idle for five minutes, or when
    /// it next opens.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `manage` on the database, `urdr:RES0001` if the database
    /// does not exist, `urdr:STOR0001` if the storage failed; the indexes
    /// then stay deferred.
    pub fn build_value_indexes(&self, database: &str, collection: &str) -> Result<(), EngineError> {
        self.engine.resources.build_value_indexes(
            &self.user,
            database,
            collection.trim_matches('/'),
        )
    }
}
