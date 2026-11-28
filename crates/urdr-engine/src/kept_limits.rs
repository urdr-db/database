//! The limit administrators set while the server runs (decision
//! `kept-limits`): the most threads one query or transformation runs the
//! turns of its loops on ([`crate::QueryLimits::cores`], decision
//! `query-cores`).
//!
//! A number the server's configuration names holds, and only the
//! configuration can change it. Where the configuration names none, the
//! number an administrator set holds; where there is none either, the
//! evaluator's default does. The administrator's number is kept in
//! `#settings/limits.json` under the engine's root, written under a
//! temporary name and renamed into place, and read again when the engine
//! starts. A number that is out of range then is left out.
//!
//! Only this limit can be set so. It cannot raise what all queries hold
//! together: the count of threads for all queries
//! ([`crate::Engine::with_query_helper_threads`]) stays with the
//! configuration.

use std::fs;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use crate::error::{EngineError, ErrorCode};
use crate::resources::{io_error, storage_error};
use crate::schema_store::write_atomic;

/// The folder under the engine's root. `#` is escaped in database
/// directory names, so no database has it.
const DIR: &str = "#settings";
const FILE: &str = "limits.json";

/// The most threads [`crate::QueryLimits::cores`] may be set to, by the
/// configuration or by an administrator.
pub const MAX_QUERY_CORES: usize = 64;

/// The most threads one query may use, and where the number comes from,
/// as [`crate::Session::query_cores`] shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryCoresState {
    /// The threads a query that starts now may use, at least one.
    pub in_force: usize,
    /// The number of the server's configuration. While there is one it
    /// holds, and only the configuration can change it.
    pub configured: Option<NonZeroUsize>,
    /// The number an administrator set, which the server keeps. It holds
    /// where the configuration names none.
    pub kept: Option<NonZeroUsize>,
    /// What holds where neither is set: the machine's cores, at most four.
    pub default: usize,
    /// The largest number that can be set ([`MAX_QUERY_CORES`]).
    pub most: usize,
}

/// Keeps the administrator's number, one change at a time.
#[derive(Debug, Default)]
pub(crate) struct KeptLimits {
    editing: Mutex<()>,
    /// 0 for none.
    query_cores: AtomicUsize,
}

impl KeptLimits {
    /// What is kept under `root`.
    pub(crate) fn load(root: &Path) -> Self {
        Self {
            editing: Mutex::new(()),
            query_cores: AtomicUsize::new(read(root).map_or(0, NonZeroUsize::get)),
        }
    }

    /// The administrator's number, if there is one.
    pub(crate) fn query_cores(&self) -> Option<NonZeroUsize> {
        NonZeroUsize::new(self.query_cores.load(Ordering::Relaxed))
    }

    /// Keeps `cores` under `root`, or no number for `None`, and has it
    /// hold at once for the requests that start from now on.
    ///
    /// # Errors
    /// `urdr:RES0003` for more than [`MAX_QUERY_CORES`]; `urdr:STOR0001`
    /// if the number cannot be saved, and then nothing changes.
    pub(crate) fn set_query_cores(
        &self,
        root: &Path,
        cores: Option<NonZeroUsize>,
    ) -> Result<(), EngineError> {
        if let Some(cores) = cores
            && cores.get() > MAX_QUERY_CORES
        {
            return Err(EngineError::new(
                ErrorCode::RES0003,
                format!("a query may use at most {MAX_QUERY_CORES} threads, not {cores}"),
            ));
        }
        let _one_at_a_time = self.editing.lock().unwrap_or_else(|e| e.into_inner());
        save(root, cores)?;
        self.query_cores
            .store(cores.map_or(0, NonZeroUsize::get), Ordering::Relaxed);
        Ok(())
    }
}

fn read(root: &Path) -> Option<NonZeroUsize> {
    let v = fs::read(root.join(DIR).join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())?;
    let cores = usize::try_from(v.get("query_cores")?.as_u64()?).ok()?;
    NonZeroUsize::new(cores).filter(|c| c.get() <= MAX_QUERY_CORES)
}

fn save(root: &Path, cores: Option<NonZeroUsize>) -> Result<(), EngineError> {
    let dir = root.join(DIR);
    fs::create_dir_all(&dir).map_err(|e| io_error("create", &dir, &e))?;
    let text = serde_json::to_vec_pretty(&json!({
        "version": 1,
        "query_cores": cores.map(NonZeroUsize::get),
    }))
    .map_err(|e| storage_error(e.to_string()))?;
    write_atomic(&dir.join(FILE), &text)
}
