//! Backups (decision `database-backup`): packed copies of a database,
//! kept in the backups folder, and databases restored from them.
//!
//! Each backup is a directory `<backups>/<database directory>/<id>/`
//! holding `backup.json` (what [`BackupInfo`] reports that the files do
//! not show) and `database/`, an ordinary database directory. A backup is
//! made under a temporary name starting with `~` and renamed once it is
//! durable, so a crash never leaves a half-made backup under a real id;
//! [`Engine::with_backups`](crate::Engine::with_backups) removes what such
//! a crash left.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;
use urdr_txn::DbConfig;

use crate::resources::{
    Resources, TEMP_PREFIX, exists, io_error, not_found, storage_error, txn_error,
};
use crate::{EngineError, ErrorCode, Session, names};

/// What the backup's own file records.
const MANIFEST: &str = "backup.json";
/// The database directory inside a backup.
const DATABASE: &str = "database";

/// What [`Engine::scheduled_backup`](crate::Engine::scheduled_backup) did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledBackup {
    /// The backup made.
    pub backup: BackupInfo,
    /// The ids of the older scheduled backups of the database deleted to
    /// keep the number asked for, oldest first.
    pub removed: Vec<String>,
}

/// One backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupInfo {
    /// The database that was backed up.
    pub database: String,
    /// Unique among the database's backups; sorts in the order they were
    /// made.
    pub id: String,
    /// When the copy was taken, in milliseconds since the Unix epoch.
    pub created_unix_millis: i64,
    /// Records copied, over all trees.
    pub records: u64,
    /// Size of the backup's files, in bytes.
    pub bytes: u64,
}

fn no_backups() -> EngineError {
    EngineError::new(
        ErrorCode::NIMP0001,
        "this server keeps no backups: it has no backups folder",
    )
}

fn unknown_backup(database: &str, id: &str) -> EngineError {
    not_found("backup", &format!("{database}/{id}"))
}

/// An id is what [`backup_id`] makes: digits, `T`, `Z` and `-`.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'T' | b'Z' | b'-'))
}

/// `YYYYMMDDTHHMMSSZ` for `time`, in UTC.
fn backup_id(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// The proleptic Gregorian date of a day count since 1970-01-01
/// (Howard Hinnant's `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// Total size of the files under `dir`.
fn size_of(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => size_of(&e.path()),
            Ok(_) => e.metadata().map_or(0, |m| m.len()),
            Err(_) => 0,
        })
        .sum()
}

/// Makes the directory entry for `path` durable where the platform can.
fn sync_dir(path: &Path) -> Result<(), EngineError> {
    #[cfg(unix)]
    {
        fs::File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(|e| io_error("sync", path, &e))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Reads a backup's manifest and sizes its files.
fn read_backup(database: &str, id: &str, dir: &Path) -> Result<BackupInfo, EngineError> {
    let path = dir.join(MANIFEST);
    let text = fs::read(&path).map_err(|e| io_error("read", &path, &e))?;
    let json: serde_json::Value = serde_json::from_slice(&text)
        .map_err(|e| storage_error(format!("{}: {e}", path.display())))?;
    Ok(BackupInfo {
        database: database.to_owned(),
        id: id.to_owned(),
        created_unix_millis: json["created_unix_millis"].as_i64().unwrap_or(0),
        records: json["records"].as_u64().unwrap_or(0),
        bytes: size_of(dir),
    })
}

/// Removes what interrupted backups left in `dir`, the backups folder.
pub(crate) fn clean(dir: &Path) -> Result<(), EngineError> {
    fs::create_dir_all(dir).map_err(|e| io_error("create", dir, &e))?;
    for database in fs::read_dir(dir).map_err(|e| io_error("read", dir, &e))? {
        let database = database.map_err(|e| io_error("read", dir, &e))?;
        if !database.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = database.path();
        for backup in fs::read_dir(&path).map_err(|e| io_error("read", &path, &e))? {
            let backup = backup.map_err(|e| io_error("read", &path, &e))?;
            if backup
                .file_name()
                .to_string_lossy()
                .starts_with(TEMP_PREFIX)
            {
                let p = backup.path();
                fs::remove_dir_all(&p).map_err(|e| io_error("remove", &p, &e))?;
            }
        }
    }
    Ok(())
}

/// Makes a backup of database `name` in `parent`, its folder in the
/// backups folder: `copy` writes the database into the directory it is
/// given and returns the records it copied. `scheduled` marks a backup the
/// server's schedule made, which only the schedule deletes. The backup gets its id only
/// once it is durable; if anything fails, nothing is left behind.
pub(crate) fn store_backup(
    parent: &Path,
    name: &str,
    scheduled: bool,
    copy: impl FnOnce(&Path) -> Result<u64, EngineError>,
) -> Result<BackupInfo, EngineError> {
    fs::create_dir_all(parent).map_err(|e| io_error("create", parent, &e))?;
    let now = SystemTime::now();
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|e| storage_error(format!("no random name: {e}")))?;
    let temp = parent.join(format!(
        "{TEMP_PREFIX}backup-{}",
        u64::from_le_bytes(random)
    ));
    let target = temp.join(DATABASE);
    let made = fs::create_dir_all(&target)
        .map_err(|e| io_error("create", &target, &e))
        .and_then(|()| copy(&target))
        .and_then(|records| write_manifest(&temp, now, records, scheduled).map(|()| records));
    let finished = made.and_then(|records| {
        // The first free id of this second; ids sort by time.
        let base = backup_id(now);
        let mut id = base.clone();
        let mut n = 1;
        while parent.join(&id).exists() {
            n += 1;
            id = format!("{base}-{n}");
        }
        let dir = parent.join(&id);
        fs::rename(&temp, &dir).map_err(|e| io_error("rename", &temp, &e))?;
        sync_dir(parent)?;
        Ok(BackupInfo {
            database: name.to_owned(),
            id,
            created_unix_millis: i64::try_from(
                now.duration_since(UNIX_EPOCH)
                    .unwrap_or(Duration::ZERO)
                    .as_millis(),
            )
            .unwrap_or(i64::MAX),
            records,
            bytes: size_of(&dir),
        })
    });
    if finished.is_err() {
        let _ = fs::remove_dir_all(&temp);
    }
    finished
}

/// Writes the manifest of a backup made at `now` into `temp`.
fn write_manifest(
    temp: &Path,
    now: SystemTime,
    records: u64,
    scheduled: bool,
) -> Result<(), EngineError> {
    let millis = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis();
    let mut manifest = json!({
        "created_unix_millis": u64::try_from(millis).unwrap_or(u64::MAX),
        "records": records,
    });
    if scheduled {
        manifest["scheduled"] = json!(true);
    }
    let path = temp.join(MANIFEST);
    fs::write(&path, manifest.to_string().as_bytes())
        // Windows flushes only a handle opened for writing.
        .and_then(|()| fs::OpenOptions::new().write(true).open(&path)?.sync_all())
        .map_err(|e| io_error("write", &path, &e))?;
    sync_dir(temp)
}

impl Resources {
    fn backups_dir(&self) -> Result<&Path, EngineError> {
        self.backups
            .get()
            .map(PathBuf::as_path)
            .ok_or_else(no_backups)
    }

    /// The directory of backup `id` of `database`, which must exist.
    fn backup_dir(&self, database: &str, id: &str) -> Result<PathBuf, EngineError> {
        let dir_name = names::directory(database)?;
        if !valid_id(id) {
            return Err(EngineError::new(
                ErrorCode::RES0003,
                format!("{id:?} is not a backup id"),
            ));
        }
        let dir = self.backups_dir()?.join(dir_name).join(id);
        if !dir.join(MANIFEST).is_file() {
            return Err(unknown_backup(database, id));
        }
        Ok(dir)
    }

    pub(crate) fn backup_database(
        &self,
        user: &str,
        name: &str,
    ) -> Result<BackupInfo, EngineError> {
        names::database(name)?;
        if !self.may_compact(user, name) {
            return Err(EngineError::new(
                ErrorCode::PERM0001,
                format!("user {user} may not back up database {name}: that needs manage on it"),
            ));
        }
        self.make_backup(name, false)
    }

    /// Backs up `name`, marked as `scheduled` or not, for whoever may.
    fn make_backup(&self, name: &str, scheduled: bool) -> Result<BackupInfo, EngineError> {
        let worker = self.worker(name)?;
        let parent = self.backups_dir()?.join(names::directory(name)?);
        let fs_handle = self.fs.clone();
        store_backup(&parent, name, scheduled, move |into| {
            let into = into.to_path_buf();
            let stats = worker.call(move |ctx| {
                Box::pin(async move {
                    ctx.db
                        .backup_into(&fs_handle, &into, DbConfig::default())
                        .await
                        .map_err(txn_error)
                })
            })?;
            Ok(stats.records)
        })
    }

    /// A scheduled backup of `name`, then the deletion of its oldest
    /// scheduled backups beyond the newest `keep` (0: none deleted).
    /// Backups made by hand are never deleted, nor counted.
    pub(crate) fn scheduled_backup(
        &self,
        name: &str,
        keep: usize,
    ) -> Result<ScheduledBackup, EngineError> {
        names::database(name)?;
        let backup = self.make_backup(name, true)?;
        let mut removed = Vec::new();
        if keep > 0 {
            let parent = self.backups_dir()?.join(names::directory(name)?);
            let mut scheduled = Vec::new();
            for entry in fs::read_dir(&parent).map_err(|e| io_error("read", &parent, &e))? {
                let entry = entry.map_err(|e| io_error("read", &parent, &e))?;
                let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !valid_id(&id) {
                    continue;
                }
                let Ok(text) = fs::read(entry.path().join(MANIFEST)) else {
                    continue;
                };
                let json: serde_json::Value = serde_json::from_slice(&text).unwrap_or_default();
                if json["scheduled"] == true {
                    let made = json["created_unix_millis"].as_i64().unwrap_or(0);
                    scheduled.push((made, id));
                }
            }
            scheduled.sort();
            let extra = scheduled.len().saturating_sub(keep);
            for (_, id) in scheduled.into_iter().take(extra) {
                remove_backup(&parent.join(&id))?;
                removed.push(id);
            }
        }
        Ok(ScheduledBackup { backup, removed })
    }

    pub(crate) fn list_backups(
        &self,
        user: &str,
        database: Option<&str>,
    ) -> Result<Vec<BackupInfo>, EngineError> {
        if let Some(d) = database {
            names::database(d)?;
        }
        let root = self.backups_dir()?;
        let all = self.access().is_admin(user);
        let mut out = Vec::new();
        for entry in fs::read_dir(root).map_err(|e| io_error("read", root, &e))? {
            let entry = entry.map_err(|e| io_error("read", root, &e))?;
            let Some(name) = entry.file_name().to_str().and_then(names::from_directory) else {
                continue;
            };
            if database.is_some_and(|d| d != name) || !(all || self.may_compact(user, &name)) {
                continue;
            }
            let dir = entry.path();
            for backup in fs::read_dir(&dir).map_err(|e| io_error("read", &dir, &e))? {
                let backup = backup.map_err(|e| io_error("read", &dir, &e))?;
                let Some(id) = backup.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !valid_id(&id) || !backup.path().join(MANIFEST).is_file() {
                    continue;
                }
                out.push(read_backup(&name, &id, &backup.path())?);
            }
        }
        out.sort_by(|a, b| (&a.database, &a.id).cmp(&(&b.database, &b.id)));
        Ok(out)
    }

    /// `Ok` for an administrator, else `urdr:PERM0001`. Restoring and
    /// deleting backups are theirs alone: a restore hands the backup's
    /// data to whoever runs it, and `manage-users` must not reach data its
    /// holder was never granted (decision 76).
    fn check_admin(&self, user: &str, what: &str) -> Result<(), EngineError> {
        if self.access().is_admin(user) {
            return Ok(());
        }
        Err(EngineError::new(
            ErrorCode::PERM0001,
            format!("user {user} may not {what}: that needs the admin role"),
        ))
    }

    pub(crate) fn restore_database(
        &self,
        user: &str,
        database: &str,
        id: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        names::database(name)?;
        self.check_admin(user, "restore backups")?;
        let dir = self.backup_dir(database, id)?;
        if self.worker(name).is_ok() {
            return Err(exists("database", name));
        }
        self.create_database_from(user, name, Some(&dir.join(DATABASE)))
    }

    pub(crate) fn delete_backup(
        &self,
        user: &str,
        database: &str,
        id: &str,
    ) -> Result<(), EngineError> {
        self.check_admin(user, "delete backups")?;
        remove_backup(&self.backup_dir(database, id)?)
    }
}

/// Deletes the backup in `dir`. It is renamed first, so a crash mid-way
/// leaves only a temporary directory, which the next start removes.
fn remove_backup(dir: &Path) -> Result<(), EngineError> {
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|e| storage_error(format!("no random name: {e}")))?;
    let parent = dir.parent().unwrap_or(dir).to_path_buf();
    let temp = parent.join(format!(
        "{TEMP_PREFIX}deleting-{}",
        u64::from_le_bytes(random)
    ));
    fs::rename(dir, &temp).map_err(|e| io_error("rename", dir, &e))?;
    fs::remove_dir_all(&temp).map_err(|e| io_error("remove", &temp, &e))
}

impl Session {
    /// Backs up a database into the backups folder (decision
    /// `database-backup`): a packed copy of its newest committed data,
    /// taken at one moment. Writes to the database wait meanwhile; reads go
    /// on. Needs `manage` on the database.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `manage`, `urdr:RES0001` if the database
    /// does not exist, `urdr:NIMP0001` if the engine has no backups folder,
    /// `urdr:STOR0001` if the storage failed; nothing is left behind then.
    pub fn backup_database(&self, name: &str) -> Result<BackupInfo, EngineError> {
        self.engine.resources.backup_database(&self.user, name)
    }

    /// The backups this user may see, of `database` or of every database,
    /// by database name, then id. An administrator sees all; anyone else
    /// the backups of the databases they may manage.
    ///
    /// # Errors
    /// `urdr:NIMP0001` without a backups folder, `urdr:STOR0001` if it
    /// cannot be read.
    pub fn list_backups(&self, database: Option<&str>) -> Result<Vec<BackupInfo>, EngineError> {
        self.engine.resources.list_backups(&self.user, database)
    }

    /// Creates database `name` from backup `id` of `database`. `name` must
    /// not exist: a restore never replaces a database. The user gets
    /// `manage` on it; grants of the backed-up database are not restored.
    /// Needs the `admin` role: the user gets the backup's data, whatever
    /// they were granted.
    ///
    /// # Errors
    /// `urdr:PERM0001` without the `admin` role, `urdr:RES0001` for an
    /// unknown backup, `urdr:RES0002` if `name` exists, `urdr:RES0003` for
    /// a malformed name or id, `urdr:STOR0001` if the storage failed.
    pub fn restore_database(
        &self,
        database: &str,
        id: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        self.engine
            .resources
            .restore_database(&self.user, database, id, name)
    }

    /// Deletes backup `id` of `database`. Needs the `admin` role.
    ///
    /// # Errors
    /// `urdr:PERM0001` without the `admin` role, `urdr:RES0001` for an
    /// unknown backup, `urdr:STOR0001` if the storage failed.
    pub fn delete_backup(&self, database: &str, id: &str) -> Result<(), EngineError> {
        self.engine
            .resources
            .delete_backup(&self.user, database, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_utc_timestamps() {
        assert_eq!(backup_id(UNIX_EPOCH), "19700101T000000Z");
        let t = UNIX_EPOCH + Duration::from_secs(1_795_198_740);
        assert_eq!(backup_id(t), "20261120T181900Z");
        let leap = UNIX_EPOCH + Duration::from_secs(951_782_400); // 2000-02-29
        assert_eq!(backup_id(leap), "20000229T000000Z");
        assert!(valid_id("20261120T181900Z-2"));
        assert!(!valid_id("../x") && !valid_id("") && !valid_id("~backup-1"));
    }
}
