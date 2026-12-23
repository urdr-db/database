//! Checksums of backups (decision `backup-checksums`).
//!
//! A backup lies untouched for months, often on a cheap disk or a network
//! share, and is read only on the day the database is lost. Its manifest
//! therefore holds the SHA-256 of every file, taken by reading the files
//! back once they are written. A restore compares them before the new
//! database gets its name, an upload before it becomes a backup, and
//! `urdr verify-backups` whenever somebody asks.
//!
//! Backups made before this have no checksums. They are restored as
//! before and reported as [`BackupState::NoChecksums`].

use std::fs;
use std::io::Read as _;
use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::backup::{DATABASE, MANIFEST, files_under, valid_id};
use crate::resources::{io_error, storage_error};
use crate::{Engine, EngineError, names};

/// The manifest's entry for the checksums: an object from each file's name
/// in the `database` folder to its SHA-256 in hexadecimal.
const CHECKSUMS: &str = "sha256";

/// What [`Engine::verify_backups`] found out about one backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupCheck {
    /// The database it is a backup of.
    pub database: String,
    /// Its id.
    pub id: String,
    /// Whether it is as it was made.
    pub state: BackupState,
}

/// Whether a backup is as it was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupState {
    /// Every file is as it was written.
    Whole,
    /// It was made by a version of Urdr that kept no checksums, so there is
    /// nothing to compare it with.
    NoChecksums,
    /// It cannot be restored, for this reason.
    Damaged(String),
}

/// The SHA-256 of `file`, in hexadecimal.
fn checksum(file: &Path) -> Result<String, EngineError> {
    let mut from = fs::File::open(file).map_err(|e| io_error("open", file, &e))?;
    let mut sha = Sha256::new();
    let mut piece = vec![0; 1 << 20];
    loop {
        match from.read(&mut piece) {
            Ok(0) => break,
            Ok(n) => sha.update(&piece[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(io_error("read", file, &e)),
        }
    }
    Ok(sha.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Reads the files in `database`, the folder of a new backup's copy, and
/// adds their checksums to its manifest.
pub(crate) fn add_checksums(manifest: &mut Value, database: &Path) -> Result<(), EngineError> {
    let mut sums = json!({});
    for file in files_under(database)? {
        sums[&file.path] = json!(checksum(&database.join(&file.path))?);
    }
    manifest[CHECKSUMS] = sums;
    Ok(())
}

/// Compares the files in `database`, a backup's copy or a copy of that,
/// with the backup's manifest. `Ok(false)` if the manifest has no
/// checksums.
///
/// # Errors
/// `urdr:STOR0001`, saying which file is missing, extra or changed.
pub(crate) fn compare(manifest: &Value, database: &Path) -> Result<bool, EngineError> {
    let sums = match manifest.get(CHECKSUMS) {
        None => return Ok(false),
        Some(Value::Object(sums)) => sums,
        Some(_) => return Err(storage_error(format!("its {MANIFEST} is damaged"))),
    };
    let files = files_under(database)?;
    if let Some(missing) = sums
        .keys()
        .find(|name| !files.iter().any(|f| f.path == **name))
    {
        return Err(storage_error(format!("its file {missing} is missing")));
    }
    for file in &files {
        let Some(sum) = sums.get(&file.path) else {
            return Err(storage_error(format!(
                "it holds the file {}, which was not part of it",
                file.path
            )));
        };
        if *sum != checksum(&database.join(&file.path))? {
            return Err(storage_error(format!(
                "its file {} is not as it was written",
                file.path
            )));
        }
    }
    Ok(true)
}

/// The manifest of the backup in `dir`.
pub(crate) fn read_manifest(dir: &Path) -> Result<Value, EngineError> {
    let path = dir.join(MANIFEST);
    let text = fs::read(&path).map_err(|e| io_error("read", &path, &e))?;
    serde_json::from_slice(&text).map_err(|e| storage_error(format!("{}: {e}", path.display())))
}

fn state_of(dir: &Path) -> BackupState {
    match read_manifest(dir).and_then(|m| compare(&m, &dir.join(DATABASE))) {
        Ok(true) => BackupState::Whole,
        Ok(false) => BackupState::NoChecksums,
        Err(e) => BackupState::Damaged(e.message),
    }
}

impl Engine {
    /// Compares every backup in the backups folder `backups`, or those of
    /// `database`, with the checksums taken when it was made, and gives
    /// each result to `found` as it comes, oldest backup first. Reads
    /// every byte of them. The folder may be in use by a running server.
    ///
    /// # Errors
    /// `urdr:RES0003` for a malformed name, `urdr:STOR0001` if the folder
    /// cannot be read. A damaged backup is a result, not an error.
    pub fn verify_backups(
        backups: &Path,
        database: Option<&str>,
        mut found: impl FnMut(BackupCheck),
    ) -> Result<(), EngineError> {
        if let Some(d) = database {
            names::database(d)?;
        }
        let entries = |dir: &Path| -> Result<Vec<String>, EngineError> {
            let mut out = Vec::new();
            for entry in fs::read_dir(dir).map_err(|e| io_error("read", dir, &e))? {
                let entry = entry.map_err(|e| io_error("read", dir, &e))?;
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    out.extend(entry.file_name().into_string());
                }
            }
            out.sort();
            Ok(out)
        };
        for folder in entries(backups)? {
            let Some(name) = names::from_directory(&folder) else {
                continue;
            };
            if database.is_some_and(|d| d != name) {
                continue;
            }
            let dir = backups.join(&folder);
            for id in entries(&dir)? {
                if !valid_id(&id) {
                    continue;
                }
                let state = state_of(&dir.join(&id));
                // The server may have deleted it meanwhile.
                if matches!(state, BackupState::Damaged(_)) && !dir.join(&id).exists() {
                    continue;
                }
                found(BackupCheck {
                    database: name.clone(),
                    id,
                    state,
                });
            }
        }
        Ok(())
    }
}
