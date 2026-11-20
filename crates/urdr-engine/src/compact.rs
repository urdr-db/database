//! Compaction on request and after big imports (decisions 77 and `compaction-schedule`).

use urdr_security::access::Action;
use urdr_txn::DATA_FILE;

use crate::resources::{Resources, storage_error};
use crate::{EngineError, ErrorCode, Session};

/// What a compaction did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompactReport {
    /// Records copied, over all trees.
    pub records: u64,
    /// Size of the data file before, in bytes.
    pub bytes_before: u64,
    /// Size of the data file after, in bytes.
    pub bytes_after: u64,
}

impl Resources {
    /// Compacts database `name`; the user needs `manage` on it, as for
    /// dropping it.
    pub(crate) fn compact_database(
        &self,
        user: &str,
        name: &str,
    ) -> Result<CompactReport, EngineError> {
        crate::names::database(name)?;
        if !self.may_compact(user, name) {
            return Err(EngineError::new(
                ErrorCode::PERM0001,
                format!("user {user} may not compact database {name}: that needs manage on it"),
            ));
        }
        let worker = self.worker(name)?;
        let file = worker.dir().join(DATA_FILE);
        let size = || std::fs::metadata(&file).map_or(0, |m| m.len());
        // Full-text postings move into shared records first, so the copy
        // holds them packed (decision `fulltext-shared-records`). Pages
        // reach the data file at a checkpoint; until then they live in the
        // log, so the size before is taken after one.
        worker.call(|ctx| {
            Box::pin(async move {
                ctx.catalog
                    .pack_fulltext()
                    .await
                    .map_err(|e| storage_error(e.to_string()))?;
                ctx.db
                    .checkpoint()
                    .await
                    .map_err(|e| storage_error(e.to_string()))
            })
        })?;
        let bytes_before = size();
        let stats = worker.compact()?;
        Ok(CompactReport {
            records: stats.records,
            bytes_before,
            bytes_after: size(),
        })
    }

    /// Whether `user` may compact database `name`.
    pub(crate) fn may_compact(&self, user: &str, name: &str) -> bool {
        self.access().allowed(user, &Action::DropDatabase(name))
    }
}

impl Session {
    /// Compacts a database: copies the newest version of every record,
    /// packed, into fresh files that replace the old ones, so the files
    /// shrink to what the data needs (decision 77). Writes to this
    /// database wait meanwhile; reads keep working until the swap. Needs
    /// `manage` on the database, and free disk space for the copy.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `manage`, `urdr:RES0001` if the database
    /// does not exist, `urdr:STOR0001` if the storage failed; the
    /// database is then as it was.
    pub fn compact_database(&self, name: &str) -> Result<CompactReport, EngineError> {
        self.engine.resources.compact_database(&self.user, name)
    }
}
