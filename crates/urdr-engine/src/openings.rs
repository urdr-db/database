//! Folders and hosts administrators open to queries while the server runs
//! (P1-21), on top of the server's configuration: hosts freely, folders
//! only under the configuration's folder roots (`--allow-folder-root`).
//!
//! The additions are kept in `#sandbox/openings.json` under the engine's
//! root, written under a temporary name and renamed into place, and read
//! again when the engine starts. An entry that no longer works, such as a
//! folder that was deleted or a root the configuration dropped, is left
//! out then, and saved away with the next change.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};
use urdr_security::sandbox::{AddedOpenings, Sandbox};

use crate::error::{EngineError, ErrorCode};
use crate::resources::{Resources, access_error, io_error, storage_error};
use crate::schema_store::write_atomic;

/// The folder under the engine's root. `#` is escaped in database
/// directory names, so no database has it.
const DIR: &str = "#sandbox";
const FILE: &str = "openings.json";

/// What is open to queries, as [`crate::Session::sandbox`] shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxList {
    /// Folders under which administrators may open more; shown to
    /// administrators only.
    pub folder_roots: Vec<PathBuf>,
    /// Folders of the server's configuration, which only it can change.
    pub fixed_folders: Vec<OpenFolder>,
    /// Folders administrators opened; the server keeps them.
    pub added_folders: Vec<OpenFolder>,
    /// Host patterns of the server's configuration.
    pub fixed_hosts: Vec<String>,
    /// Host patterns administrators added.
    pub added_hosts: Vec<String>,
}

/// A folder open to queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenFolder {
    /// Its path on the server.
    pub path: PathBuf,
    /// Queries may write in it too (`--allow-folder-write`).
    pub writable: bool,
}

/// Keeps the additions, one change at a time.
#[derive(Debug, Default)]
pub(crate) struct Openings {
    editing: Mutex<()>,
}

impl Openings {
    /// `sandbox` with the additions kept under `root` that still work.
    pub(crate) fn load(root: &Path, sandbox: Sandbox) -> Sandbox {
        let kept = read(root);
        let mut added = AddedOpenings::default();
        let mut keep = |add: &dyn Fn(&mut AddedOpenings)| {
            let mut next = added.clone();
            add(&mut next);
            if sandbox.with_added(&next).is_ok() {
                added = next;
            }
        };
        for f in &kept.folders {
            keep(&|a| a.folders.push(f.clone()));
        }
        for f in &kept.write_folders {
            keep(&|a| a.write_folders.push(f.clone()));
        }
        for h in &kept.hosts {
            keep(&|a| a.hosts.push(h.clone()));
        }
        sandbox.with_added(&added).unwrap_or(sandbox)
    }

    /// Changes the additions with `change`, saves them and applies them at
    /// once.
    pub(crate) fn change(
        &self,
        resources: &Resources,
        change: impl FnOnce(&Sandbox, &mut AddedOpenings) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let _one_at_a_time = self.editing.lock().unwrap_or_else(|e| e.into_inner());
        let sandbox = resources.sandbox();
        let mut added = sandbox.added().clone();
        change(&sandbox, &mut added)?;
        let next = sandbox.with_added(&added).map_err(access_error)?;
        save(resources.root(), next.added())?;
        resources.set_sandbox(next);
        Ok(())
    }
}

/// The list as `sandbox` has it, all of it.
pub(crate) fn list(sandbox: &Sandbox) -> SandboxList {
    let config = sandbox.config();
    let added = sandbox.added();
    let folders = |read: &[PathBuf], write: &[PathBuf]| {
        read.iter()
            .map(|p| OpenFolder {
                path: p.clone(),
                writable: false,
            })
            .chain(write.iter().map(|p| OpenFolder {
                path: p.clone(),
                writable: true,
            }))
            .collect()
    };
    SandboxList {
        folder_roots: sandbox.folder_roots().to_vec(),
        fixed_folders: folders(&config.folders, &config.write_folders),
        added_folders: folders(&added.folders, &added.write_folders),
        fixed_hosts: config.hosts.clone(),
        added_hosts: added.hosts.clone(),
    }
}

/// Opens `path`, replacing an earlier addition of it.
pub(crate) fn add_folder(
    sandbox: &Sandbox,
    added: &mut AddedOpenings,
    path: &Path,
    writable: bool,
) -> Result<(), EngineError> {
    let resolved = sandbox.addable_folder(path).map_err(access_error)?;
    added.folders.retain(|f| *f != resolved);
    added.write_folders.retain(|f| *f != resolved);
    if writable {
        added.write_folders.push(resolved);
    } else {
        added.folders.push(resolved);
    }
    Ok(())
}

/// Closes `path`, which administrators opened.
pub(crate) fn remove_folder(
    sandbox: &Sandbox,
    added: &mut AddedOpenings,
    path: &Path,
) -> Result<(), EngineError> {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let before = added.folders.len() + added.write_folders.len();
    added.folders.retain(|f| *f != resolved && f != path);
    added.write_folders.retain(|f| *f != resolved && f != path);
    if added.folders.len() + added.write_folders.len() < before {
        return Ok(());
    }
    let config = sandbox.config();
    if config
        .folders
        .iter()
        .chain(&config.write_folders)
        .any(|f| f == path || f.canonicalize().is_ok_and(|f| f == resolved))
    {
        return Err(EngineError::new(
            ErrorCode::PERM0001,
            format!(
                "{} is opened in the server's configuration ([sandbox] folders or \
                 --allow-folder) and can only be closed there",
                path.display()
            ),
        ));
    }
    Err(EngineError::new(
        ErrorCode::RES0001,
        format!(
            "{} is not among the folders opened to queries",
            path.display()
        ),
    ))
}

/// Opens the host `pattern`; adding one already listed changes nothing.
pub(crate) fn add_host(
    sandbox: &Sandbox,
    added: &mut AddedOpenings,
    pattern: &str,
) -> Result<(), EngineError> {
    let pattern = Sandbox::host_pattern(pattern).map_err(access_error)?;
    let listed = |h: &String| h.eq_ignore_ascii_case(&pattern);
    if !sandbox.config().hosts.iter().any(listed) && !added.hosts.iter().any(listed) {
        added.hosts.push(pattern);
    }
    Ok(())
}

/// Closes the host `pattern`, which administrators added.
pub(crate) fn remove_host(
    sandbox: &Sandbox,
    added: &mut AddedOpenings,
    pattern: &str,
) -> Result<(), EngineError> {
    let pattern = pattern.trim();
    let listed = |h: &String| h.eq_ignore_ascii_case(pattern);
    if added.hosts.iter().any(listed) {
        added.hosts.retain(|h| !listed(h));
        return Ok(());
    }
    if sandbox.config().hosts.iter().any(listed) {
        return Err(EngineError::new(
            ErrorCode::PERM0001,
            format!(
                "{pattern} is opened in the server's configuration ([sandbox] hosts or \
                 --allow-host) and can only be closed there"
            ),
        ));
    }
    Err(EngineError::new(
        ErrorCode::RES0001,
        format!("{pattern} is not among the hosts opened to queries"),
    ))
}

fn read(root: &Path) -> AddedOpenings {
    let Some(v) = fs::read(root.join(DIR).join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return AddedOpenings::default();
    };
    let strings = |key: &str| -> Vec<String> {
        v.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    AddedOpenings {
        folders: strings("folders").into_iter().map(PathBuf::from).collect(),
        write_folders: strings("write_folders")
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        hosts: strings("hosts"),
    }
}

fn save(root: &Path, added: &AddedOpenings) -> Result<(), EngineError> {
    let dir = root.join(DIR);
    fs::create_dir_all(&dir).map_err(|e| io_error("create", &dir, &e))?;
    let paths = |p: &[PathBuf]| -> Vec<String> {
        p.iter().map(|p| p.to_string_lossy().into_owned()).collect()
    };
    let text = serde_json::to_vec_pretty(&json!({
        "version": 1,
        "folders": paths(&added.folders),
        "write_folders": paths(&added.write_folders),
        "hosts": added.hosts,
    }))
    .map_err(|e| storage_error(e.to_string()))?;
    write_atomic(&dir.join(FILE), &text)
}
