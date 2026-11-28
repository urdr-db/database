//! The server's copies of schemas fetched from the web (package SA-08,
//! decision `schema-sources`).
//!
//! One store serves every database and user: a schema is downloaded the
//! first time anyone needs it and then read from here, so validation does
//! not depend on the site being up and results do not change behind the
//! user's back. Only an administrator's refresh downloads it again.
//!
//! The copies live in the folder [`STORE_DIR`] under the engine's root,
//! next to the databases, as one file per copy and an index,
//! `index.json`, mapping each address to its file. Every file is written
//! under a temporary name and renamed into place, so a crash leaves the
//! old copy or the new one, never half of one. The folder's name is not
//! one a database directory can have, so it is never taken for one.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::error::{EngineError, ErrorCode};
use crate::fetch::Fetcher;
use crate::resources::{io_error, storage_error};

/// The store's folder under the engine's root. `#` is escaped in database
/// directory names, so no database has this directory.
pub(crate) const STORE_DIR: &str = "#schemas";
const INDEX: &str = "index.json";
/// The sites administrators added while the server runs.
const SITES: &str = "sites.json";
const TEMP: &str = ".tmp";

/// The sites schemas may be downloaded from (package SA-08).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchemaSiteList {
    /// From the server's configuration (`[schemas] hosts`,
    /// `--allow-schema-host`); only it can change them.
    pub fixed: Vec<String>,
    /// Added by administrators while the server runs, kept by the server.
    pub added: Vec<String>,
}

/// A schema the server keeps a copy of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedSchema {
    /// The address documents name it by.
    pub url: String,
    /// Where it was downloaded from, after redirects.
    pub source: String,
    /// Its size in bytes.
    pub bytes: u64,
    /// When it was downloaded.
    pub fetched: SystemTime,
    /// Downloaded over plain `http:`, which a user agreed to: the copy
    /// may have been changed on the way.
    pub plain_http: bool,
}

#[derive(Clone, Debug)]
struct Entry {
    file: String,
    source: String,
    bytes: u64,
    fetched: u64,
    plain_http: bool,
}

#[derive(Debug, Default)]
struct Index {
    entries: BTreeMap<String, Entry>,
    next: u64,
}

impl Index {
    fn total(&self) -> u64 {
        self.entries.values().map(|e| e.bytes).sum()
    }

    fn to_json(&self) -> Value {
        let entries: Vec<Value> = self
            .entries
            .iter()
            .map(|(url, e)| {
                json!({
                    "url": url,
                    "file": e.file,
                    "source": e.source,
                    "bytes": e.bytes,
                    "fetched": e.fetched,
                    "plain_http": e.plain_http,
                })
            })
            .collect();
        json!({ "version": 1, "next": self.next, "schemas": entries })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let mut index = Index {
            next: v.get("next")?.as_u64()?,
            ..Index::default()
        };
        for e in v.get("schemas")?.as_array()? {
            let file = e.get("file")?.as_str()?.to_owned();
            // Only names this store makes, so a damaged index cannot point
            // outside the folder.
            if !file.starts_with('s') || !file[1..].bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            index.entries.insert(
                e.get("url")?.as_str()?.to_owned(),
                Entry {
                    file,
                    source: e.get("source")?.as_str()?.to_owned(),
                    bytes: e.get("bytes")?.as_u64()?,
                    fetched: e.get("fetched")?.as_u64()?,
                    // Kept before plain http: was possible: https.
                    plain_http: e
                        .get("plain_http")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                },
            );
        }
        Some(index)
    }
}

/// The store. Downloads run one at a time, so two users who need the same
/// schema at once cause one download.
#[derive(Debug)]
pub(crate) struct SchemaStore {
    dir: PathBuf,
    index: Mutex<Option<Index>>,
    downloads: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Writes `data` to `path` through a temporary file and a rename, and
/// syncs the folder, so that after a power cut `path` holds the old
/// bytes or the new ones, and the new ones once this returns.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> Result<(), EngineError> {
    let temp = path.with_extension(TEMP.trim_start_matches('.'));
    let mut f = fs::File::create(&temp).map_err(|e| io_error("create", &temp, &e))?;
    f.write_all(data)
        .and_then(|()| f.sync_all())
        .map_err(|e| io_error("write", &temp, &e))?;
    drop(f);
    fs::rename(&temp, path).map_err(|e| io_error("rename", &temp, &e))?;
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => crate::backup::sync_dir(dir),
        _ => crate::backup::sync_dir(Path::new(".")),
    }
}

impl SchemaStore {
    /// The store in `root`'s [`STORE_DIR`]; nothing is read or created
    /// until it is used.
    pub(crate) fn new(root: &Path) -> Self {
        Self {
            dir: root.join(STORE_DIR),
            index: Mutex::new(None),
            downloads: Mutex::new(()),
        }
    }

    /// The index, read from disk on first use.
    fn index(&self) -> Result<MutexGuard<'_, Option<Index>>, EngineError> {
        let mut guard = lock(&self.index);
        if guard.is_none() {
            let path = self.dir.join(INDEX);
            let index = match fs::read(&path) {
                Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .as_ref()
                    .and_then(Index::from_json)
                    .ok_or_else(|| storage_error(format!("{} is damaged", path.display())))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Index::default(),
                Err(e) => return Err(io_error("read", &path, &e)),
            };
            *guard = Some(index);
        }
        Ok(guard)
    }

    fn save(&self, index: &Index) -> Result<(), EngineError> {
        fs::create_dir_all(&self.dir).map_err(|e| io_error("create", &self.dir, &e))?;
        let text = serde_json::to_vec_pretty(&index.to_json())
            .map_err(|e| storage_error(e.to_string()))?;
        write_atomic(&self.dir.join(INDEX), &text)
    }

    /// The sites administrators added, as last saved. A file that cannot
    /// be read adds none, so a damaged file never opens more.
    pub(crate) fn added_sites(&self) -> Vec<String> {
        fs::read(self.dir.join(SITES))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| {
                v.get("added")?
                    .as_array()?
                    .iter()
                    .map(|h| h.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .unwrap_or_default()
    }

    /// Saves the sites administrators added.
    pub(crate) fn save_added_sites(&self, added: &[String]) -> Result<(), EngineError> {
        fs::create_dir_all(&self.dir).map_err(|e| io_error("create", &self.dir, &e))?;
        let text = serde_json::to_vec_pretty(&json!({ "version": 1, "added": added }))
            .map_err(|e| storage_error(e.to_string()))?;
        write_atomic(&self.dir.join(SITES), &text)
    }

    /// The kept copy of `url` and the address it came from, if there is
    /// one.
    fn read(&self, url: &str) -> Result<Option<(Vec<u8>, String)>, EngineError> {
        let guard = self.index()?;
        let Some(entry) = guard.as_ref().and_then(|i| i.entries.get(url)) else {
            return Ok(None);
        };
        let path = self.dir.join(&entry.file);
        fs::read(&path)
            .map(|bytes| Some((bytes, entry.source.clone())))
            .map_err(|e| io_error("read", &path, &e))
    }

    /// The copy of `url`, downloaded first if the store has none, and the
    /// address it came from after redirects, which is its base URI.
    ///
    /// # Errors
    /// What [`Fetcher::get`] fails with; `urdr:SCHM0001` if keeping the
    /// copy would pass the store's limits on files or bytes.
    ///
    /// A plain `http:` address is downloaded only with `plain_http`, when
    /// the user who asks agreed to it; a copy kept before is used by
    /// everyone (decision `schema-sources`). Without a copy or agreement,
    /// the answer is [`needs_agreement`].
    pub(crate) fn get(
        &self,
        fetcher: &Fetcher,
        url: &str,
        plain_http: bool,
    ) -> Result<(Vec<u8>, String), EngineError> {
        // Allowed at all? Checked first, so an unlisted site is refused
        // even when a copy was kept before the administrator removed it.
        // Kept under the address as checked, so spellings that differ in
        // the host's case or a `#fragment` share one copy.
        let checked = fetcher.check(url, true)?;
        let url = checked.url;
        if let Some(found) = self.read(&url)? {
            return Ok(found);
        }
        if !checked.secure && !plain_http {
            return Err(needs_agreement(&url));
        }
        let _one_at_a_time = lock(&self.downloads);
        // Someone else may have downloaded it while this call waited.
        if let Some(found) = self.read(&url)? {
            return Ok(found);
        }
        self.download(fetcher, &url, false)
    }

    /// The copy kept of `url`, an address on a listed site, `https:` or
    /// plain `http:`, without downloading anything; and the address as
    /// checked, which copies are kept under.
    pub(crate) fn kept(
        &self,
        fetcher: &Fetcher,
        url: &str,
    ) -> Result<(Option<Copy>, String), EngineError> {
        let url = fetcher.check(url, true)?.url;
        Ok((self.read(&url)?, url))
    }

    /// Downloads `url` and keeps the copy, replacing any older one with
    /// `replace`. Holds the downloads lock.
    fn download(
        &self,
        fetcher: &Fetcher,
        url: &str,
        replace: bool,
    ) -> Result<(Vec<u8>, String), EngineError> {
        let sites = fetcher.sites();
        let limits = sites.limits();
        {
            let guard = self.index()?;
            let index = guard.as_ref().ok_or_else(|| storage_error("no index"))?;
            if !replace && index.entries.len() >= limits.max_files {
                return Err(full(format!(
                    "the server keeps at most {} downloaded schemas",
                    limits.max_files
                )));
            }
        }
        let plain_http = urdr_security::schema_sites::is_plain_http(url);
        let fetched = fetcher.get(url, plain_http)?;
        let mut guard = self.index()?;
        let index = guard.as_mut().ok_or_else(|| storage_error("no index"))?;
        let old = index.entries.get(url).map_or(0, |e| e.bytes);
        let bytes = fetched.bytes.len() as u64;
        if index.total() - old + bytes > limits.max_total_bytes {
            return Err(full(format!(
                "the downloaded schemas would take more than {} bytes",
                limits.max_total_bytes
            )));
        }
        fs::create_dir_all(&self.dir).map_err(|e| io_error("create", &self.dir, &e))?;
        let file = format!("s{}", index.next);
        write_atomic(&self.dir.join(&file), &fetched.bytes)?;
        let previous = index.entries.insert(
            url.to_owned(),
            Entry {
                file,
                source: fetched.url.clone(),
                bytes,
                fetched: now(),
                plain_http,
            },
        );
        index.next += 1;
        self.save(index)?;
        if let Some(p) = previous {
            let _ = fs::remove_file(self.dir.join(p.file));
        }
        Ok((fetched.bytes, fetched.url))
    }

    /// Every kept copy, by address.
    pub(crate) fn list(&self) -> Result<Vec<CachedSchema>, EngineError> {
        let guard = self.index()?;
        Ok(guard
            .iter()
            .flat_map(|i| i.entries.iter())
            .map(|(url, e)| CachedSchema {
                url: url.clone(),
                source: e.source.clone(),
                bytes: e.bytes,
                fetched: UNIX_EPOCH + Duration::from_secs(e.fetched),
                plain_http: e.plain_http,
            })
            .collect())
    }

    /// Downloads every copy in `urls`, or every kept one when `urls` is
    /// empty, again. A copy whose download fails stays as it was.
    /// Returns the refreshed copies; the first failure stops the refresh.
    pub(crate) fn refresh(
        &self,
        fetcher: &Fetcher,
        urls: &[String],
    ) -> Result<Vec<CachedSchema>, EngineError> {
        let _one_at_a_time = lock(&self.downloads);
        let urls: Vec<String> = if urls.is_empty() {
            self.list()?.into_iter().map(|c| c.url).collect()
        } else {
            urls.iter()
                // An administrator refreshing a copy agrees to how it
                // was downloaded.
                .map(|u| fetcher.check(u, true).map(|c| c.url))
                .collect::<Result<_, _>>()?
        };
        for url in &urls {
            self.download(fetcher, url, true)?;
        }
        Ok(self
            .list()?
            .into_iter()
            .filter(|c| urls.contains(&c.url))
            .collect())
    }

    /// Forgets the copy of `url`. `urdr:RES0001` if there is none.
    pub(crate) fn remove(&self, url: &str) -> Result<(), EngineError> {
        let _one_at_a_time = lock(&self.downloads);
        let mut guard = self.index()?;
        let index = guard.as_mut().ok_or_else(|| storage_error("no index"))?;
        let Some(entry) = index.entries.remove(url) else {
            return Err(EngineError::new(
                ErrorCode::RES0001,
                format!("the server keeps no copy of {url}"),
            ));
        };
        self.save(index)?;
        let _ = fs::remove_file(self.dir.join(entry.file));
        Ok(())
    }
}

/// A kept copy's bytes and the address it came from.
pub(crate) type Copy = (Vec<u8>, String);

/// The answer for a plain `http:` schema nobody downloaded yet, when the
/// user has not agreed to plain downloads. The message is the one the
/// report's note carries.
pub(crate) fn needs_agreement(url: &str) -> EngineError {
    EngineError::new(
        ErrorCode::PERM0001,
        format!(
            "the schema {url} is on plain http:, which anyone on the way can read and change; \
             it is downloaded only when you agree to plain http"
        ),
    )
}

fn full(why: String) -> EngineError {
    EngineError::new(
        ErrorCode::SCHM0001,
        format!("{why}; an administrator can remove copies no longer needed"),
    )
}
