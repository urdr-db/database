//! Copying backups between a server and a folder (protocol 1.19, decision
//! `backup-transfer`): [`Client::download_backup`] writes a backup's
//! files into a folder, and [`Client::upload_backup`] brings such a folder
//! back to a server, as a backup of its own that is restored like any
//! other. Both are for administrators.
//!
//! The files go a piece at a time, a few pieces in flight at once, so a
//! slow network does not leave the connection idle between them.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use urdr_protocol::BACKUP_TRANSFER_MINOR;

use crate::{Client, ClientError, Message, ServerError, unexpected, v1};

/// The largest piece asked for or sent in one request: 1 MiB.
pub const BACKUP_PIECE: u32 = 1 << 20;
/// How many pieces are in flight at once.
const IN_FLIGHT: usize = 8;

/// What [`Client::download_backup`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadedBackup {
    /// The folder written.
    pub folder: PathBuf,
    /// The files written.
    pub files: usize,
    /// Their size, in bytes.
    pub bytes: u64,
}

fn disk(path: &Path, e: &std::io::Error) -> ClientError {
    ClientError::Config(format!("{}: {e}", path.display()))
}

/// `path`, a file of a backup, under `folder`: `backup.json` or a path
/// under `database/` of plain parts, so that it stays inside the folder on
/// every system, whatever a server sends.
fn file_in(folder: &Path, path: &str) -> Result<PathBuf, ClientError> {
    let parts: Vec<&str> = path.split('/').collect();
    let top = match parts.as_slice() {
        [only] => *only == "backup.json",
        [first, _, ..] => *first == "database",
        [] => false,
    };
    let plain = |p: &&str| {
        !p.is_empty()
            && *p != "."
            && *p != ".."
            && p.chars().all(|c| {
                !c.is_control() && !matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            })
    };
    if !top || !parts.iter().all(plain) {
        return Err(ClientError::Protocol(format!(
            "{path:?} is not a file of a backup"
        )));
    }
    Ok(parts.iter().fold(folder.to_path_buf(), |d, p| d.join(p)))
}

/// Every file under `folder`, by path inside it with `/` between parts,
/// with its size. Links and other special files are refused.
fn files_under(folder: &Path) -> Result<Vec<v1::BackupFile>, ClientError> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<v1::BackupFile>) -> Result<(), ClientError> {
        for entry in std::fs::read_dir(dir).map_err(|e| disk(dir, &e))? {
            let entry = entry.map_err(|e| disk(dir, &e))?;
            let at = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                return Err(ClientError::Config(format!(
                    "{}: a file name that is not Unicode is no part of a backup",
                    at.display()
                )));
            };
            let path = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(|e| disk(&at, &e))?;
            if kind.is_dir() {
                walk(&at, &format!("{path}/"), out)?;
            } else if kind.is_file() {
                let size = entry.metadata().map_err(|e| disk(&at, &e))?.len();
                out.push(v1::BackupFile { path, size });
            } else {
                return Err(ClientError::Config(format!(
                    "{}: not a file nor a folder, so no part of a backup",
                    at.display()
                )));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(folder, "", &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// Makes `folder` ready: created if missing, and refused unless empty.
fn prepare(folder: &Path) -> Result<(), ClientError> {
    match std::fs::read_dir(folder) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(ClientError::Config(format!(
                    "{}: the folder is not empty; download into a new or empty folder",
                    folder.display()
                )));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(folder).map_err(|e| disk(folder, &e))
        }
        Err(e) => Err(disk(folder, &e)),
    }
}

/// The pieces of a file of `size` bytes, of at most `piece` bytes each;
/// one empty piece for an empty file, so that it is written too.
fn pieces(file: usize, size: u64, piece: u32) -> impl Iterator<Item = (usize, u64, u32)> {
    let step = u64::from(piece.max(1));
    let count = size.div_ceil(step).max(1);
    (0..count).map(move |i| {
        let offset = i * step;
        let len = u32::try_from(size.saturating_sub(offset).min(step)).unwrap_or(piece);
        (file, offset, len)
    })
}

impl Client {
    fn check_backup_transfer(&self) -> Result<(), ClientError> {
        if self.minor() < BACKUP_TRANSFER_MINOR {
            return Err(ClientError::Config(format!(
                "this server cannot copy backups (it needs protocol 1.{BACKUP_TRANSFER_MINOR})"
            )));
        }
        Ok(())
    }

    /// Sends one `TransferBackup` and returns its answer.
    async fn transfer(&mut self, m: v1::TransferBackup) -> Result<v1::BackupTransfer, ClientError> {
        self.check_backup_transfer()?;
        let mut answer = None;
        self.request(Message::TransferBackup(m), |m| match m {
            Message::BackupTransfer(t) => {
                answer = Some(t);
                Ok(())
            }
            m => Err(unexpected("BackupTransfer", &m)),
        })
        .await?;
        answer.ok_or_else(|| ClientError::Protocol("the server sent no BackupTransfer".into()))
    }

    /// Sends the requests `next` gives, [`IN_FLIGHT`] at a time, and hands
    /// each answer to `each` with the tag `next` gave its request. It ends
    /// when `next` has no more and every answer is in; after a failure it
    /// sends no more, waits for the answers of what it sent, and returns
    /// the first error.
    async fn pipeline<K>(
        &mut self,
        mut next: impl FnMut() -> Result<Option<(v1::TransferBackup, K)>, ClientError>,
        mut each: impl FnMut(K, v1::BackupTransfer) -> Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        self.check_backup_transfer()?;
        let mut pending: HashMap<u32, (K, Option<v1::BackupTransfer>)> = HashMap::new();
        let mut failed: Option<ClientError> = None;
        loop {
            while failed.is_none() && pending.len() < IN_FLIGHT {
                match next() {
                    Ok(Some((m, tag))) => {
                        let id = self.allocate_id();
                        self.send(id, Message::TransferBackup(m)).await?;
                        pending.insert(id, (tag, None));
                    }
                    Ok(None) => break,
                    Err(e) => failed = Some(e),
                }
            }
            if pending.is_empty() {
                break;
            }
            let frame = self.recv().await?;
            let id = frame.request_id;
            match frame.message {
                Message::BackupTransfer(t) => {
                    if let Some(entry) = pending.get_mut(&id) {
                        entry.1 = Some(t);
                    }
                }
                Message::ResourceDone(_) => {
                    if let Some((tag, answer)) = pending.remove(&id) {
                        let done = answer
                            .ok_or_else(|| {
                                ClientError::Protocol("the server sent no BackupTransfer".into())
                            })
                            .and_then(|t| each(tag, t));
                        if let Err(e) = done {
                            failed.get_or_insert(e);
                        }
                    }
                }
                Message::Error(e) => {
                    if pending.remove(&id).is_some() {
                        failed.get_or_insert(ClientError::Server(ServerError::from(e)));
                    }
                }
                m => {
                    if pending.remove(&id).is_some() {
                        failed.get_or_insert(unexpected("BackupTransfer", &m));
                    }
                }
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// The files of backup `id` of `database`, with their sizes (protocol
    /// 1.19, decision `backup-transfer`). Administrators only.
    pub async fn backup_files(
        &mut self,
        database: &str,
        id: &str,
    ) -> Result<Vec<v1::BackupFile>, ClientError> {
        let answer = self
            .transfer(v1::TransferBackup {
                action: v1::BackupTransferAction::ListFiles as i32,
                database: database.into(),
                id: id.into(),
                ..v1::TransferBackup::default()
            })
            .await?;
        Ok(answer.files)
    }

    /// At most `length` bytes of file `path` of backup `id` of
    /// `database`, from `offset`: fewer at the end of the file or when
    /// they would not fit in one frame, none past the end.
    /// Administrators only.
    pub async fn read_backup_file(
        &mut self,
        database: &str,
        id: &str,
        path: &str,
        offset: u64,
        length: u32,
    ) -> Result<Vec<u8>, ClientError> {
        let answer = self
            .transfer(v1::TransferBackup {
                action: v1::BackupTransferAction::Read as i32,
                database: database.into(),
                id: id.into(),
                path: path.into(),
                offset,
                length,
                ..v1::TransferBackup::default()
            })
            .await?;
        Ok(answer.data)
    }

    /// Starts an upload of a backup of `database`, which need not exist
    /// on this server, and returns its token. Administrators only.
    pub async fn start_backup_upload(&mut self, database: &str) -> Result<String, ClientError> {
        let answer = self
            .transfer(v1::TransferBackup {
                action: v1::BackupTransferAction::StartUpload as i32,
                database: database.into(),
                ..v1::TransferBackup::default()
            })
            .await?;
        Ok(answer.upload)
    }

    /// Writes `data` into file `path` of upload `upload` of `database`,
    /// from `offset`. Administrators only.
    pub async fn write_backup_upload(
        &mut self,
        database: &str,
        upload: &str,
        path: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<(), ClientError> {
        self.transfer(v1::TransferBackup {
            action: v1::BackupTransferAction::Write as i32,
            database: database.into(),
            upload: upload.into(),
            path: path.into(),
            offset,
            data: data.to_vec(),
            ..v1::TransferBackup::default()
        })
        .await
        .map(drop)
    }

    /// Ends upload `upload` of `database`: its files must be exactly
    /// `files`, with their sizes, and hold a backup. Returns the backup it
    /// became, with an id from the time it was taken. Administrators only.
    pub async fn finish_backup_upload(
        &mut self,
        database: &str,
        upload: &str,
        files: &[v1::BackupFile],
    ) -> Result<v1::BackupInfo, ClientError> {
        let answer = self
            .transfer(v1::TransferBackup {
                action: v1::BackupTransferAction::FinishUpload as i32,
                database: database.into(),
                upload: upload.into(),
                files: files.to_vec(),
                ..v1::TransferBackup::default()
            })
            .await?;
        answer
            .backup
            .ok_or_else(|| ClientError::Protocol("the server sent no backup".into()))
    }

    /// Drops upload `upload` of `database` and what it wrote.
    /// Administrators only.
    pub async fn cancel_backup_upload(
        &mut self,
        database: &str,
        upload: &str,
    ) -> Result<(), ClientError> {
        self.transfer(v1::TransferBackup {
            action: v1::BackupTransferAction::CancelUpload as i32,
            database: database.into(),
            upload: upload.into(),
            ..v1::TransferBackup::default()
        })
        .await
        .map(drop)
    }

    /// Writes backup `id` of `database` into `folder`, which is created
    /// if missing and must be empty: `backup.json` and the `database`
    /// folder, exactly as the server keeps them (decision
    /// `backup-transfer`). [`upload_backup`](Self::upload_backup) brings
    /// the folder back to a server. Administrators only.
    ///
    /// # Errors
    /// The server's errors; [`ClientError::Config`] when `folder` is not
    /// empty or cannot be written; [`ClientError::Protocol`] when a file
    /// does not come whole. What was written stays in `folder` then.
    pub async fn download_backup(
        &mut self,
        database: &str,
        id: &str,
        folder: &Path,
    ) -> Result<DownloadedBackup, ClientError> {
        let files = self.backup_files(database, id).await?;
        prepare(folder)?;
        let mut handles = Vec::with_capacity(files.len());
        for f in &files {
            let path = file_in(folder, &f.path)?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| disk(parent, &e))?;
            }
            handles.push((File::create(&path).map_err(|e| disk(&path, &e))?, path));
        }
        let queue: RefCell<VecDeque<(usize, u64, u32)>> = RefCell::new(
            files
                .iter()
                .enumerate()
                .filter(|(_, f)| f.size > 0)
                .flat_map(|(i, f)| pieces(i, f.size, BACKUP_PIECE))
                .collect(),
        );
        let next = || {
            Ok(queue
                .borrow_mut()
                .pop_front()
                .map(|(file, offset, length)| {
                    let m = v1::TransferBackup {
                        action: v1::BackupTransferAction::Read as i32,
                        database: database.into(),
                        id: id.into(),
                        path: files[file].path.clone(),
                        offset,
                        length,
                        ..v1::TransferBackup::default()
                    };
                    (m, (file, offset, length))
                }))
        };
        let each = |(file, offset, length): (usize, u64, u32), t: v1::BackupTransfer| {
            let got = u32::try_from(t.data.len()).unwrap_or(u32::MAX);
            if got == 0 || got > length {
                return Err(ClientError::Protocol(format!(
                    "{}: the server sent {got} bytes at {offset}, of {length} asked for",
                    files[file].path
                )));
            }
            let (handle, path) = &mut handles[file];
            handle
                .seek(SeekFrom::Start(offset))
                .and_then(|_| handle.write_all(&t.data))
                .map_err(|e| disk(path, &e))?;
            // A frame holds less than asked: ask for the rest.
            if got < length {
                queue
                    .borrow_mut()
                    .push_back((file, offset + u64::from(got), length - got));
            }
            Ok(())
        };
        self.pipeline(next, each).await?;
        for (handle, path) in &handles {
            handle.sync_all().map_err(|e| disk(path, &e))?;
        }
        let bytes = files.iter().map(|f| f.size).sum();
        Ok(DownloadedBackup {
            folder: folder.to_path_buf(),
            files: files.len(),
            bytes,
        })
    }

    /// Uploads the backup in `folder`, as [`download_backup`](Self::download_backup)
    /// wrote it, as a backup of `database` on this server (decision
    /// `backup-transfer`). `database` need not exist; restore the backup
    /// to get one ([`restore_database`](Self::restore_database)). The
    /// backup keeps the time it was taken, and gets an id from it; it
    /// counts as made by hand, so no schedule deletes it. Administrators
    /// only.
    ///
    /// # Errors
    /// The server's errors; [`ClientError::Config`] when `folder` cannot
    /// be read or holds anything but files and folders. Nothing is kept on
    /// the server then.
    pub async fn upload_backup(
        &mut self,
        folder: &Path,
        database: &str,
    ) -> Result<v1::BackupInfo, ClientError> {
        let files = files_under(folder)?;
        let mut handles = Vec::with_capacity(files.len());
        for f in &files {
            let path = file_in(folder, &f.path).map_err(|_| {
                ClientError::Config(format!(
                    "{}: {} is no part of a backup, which holds backup.json and the \
                     database folder only",
                    folder.display(),
                    f.path
                ))
            })?;
            handles.push((File::open(&path).map_err(|e| disk(&path, &e))?, path));
        }
        let upload = self.start_backup_upload(database).await?;
        let piece = BACKUP_PIECE.min(self.server_max.saturating_sub(4096).max(4096));
        let mut queue: VecDeque<(usize, u64, u32)> = files
            .iter()
            .enumerate()
            .flat_map(|(i, f)| pieces(i, f.size, piece))
            .collect();
        let next = || {
            let Some((file, offset, length)) = queue.pop_front() else {
                return Ok(None);
            };
            let (handle, path) = &mut handles[file];
            let mut data = vec![0; usize::try_from(length).unwrap_or(0)];
            handle
                .seek(SeekFrom::Start(offset))
                .and_then(|_| handle.read_exact(&mut data))
                .map_err(|e| disk(path, &e))?;
            let m = v1::TransferBackup {
                action: v1::BackupTransferAction::Write as i32,
                database: database.into(),
                upload: upload.clone(),
                path: files[file].path.clone(),
                offset,
                data,
                ..v1::TransferBackup::default()
            };
            Ok(Some((m, ())))
        };
        let sent = self.pipeline(next, |(), _| Ok(())).await;
        let finished = match sent {
            Ok(()) => self.finish_backup_upload(database, &upload, &files).await,
            Err(e) => Err(e),
        };
        if finished.is_err() {
            let _ = self.cancel_backup_upload(database, &upload).await;
        }
        finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_cannot_send_a_file_outside_the_folder() {
        let folder = Path::new("f");
        assert!(file_in(folder, "backup.json").is_ok());
        assert!(file_in(folder, "database/a/b").is_ok());
        for bad in [
            "",
            "x",
            "database",
            "../x",
            "database/../../x",
            "/etc/passwd",
            "database/a\\..\\..\\x",
            "database/c:x",
            "database//x",
        ] {
            assert!(file_in(folder, bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn files_go_in_pieces_and_empty_files_in_one() {
        assert_eq!(pieces(0, 0, 4).collect::<Vec<_>>(), [(0, 0, 0)]);
        assert_eq!(
            pieces(1, 9, 4).collect::<Vec<_>>(),
            [(1, 0, 4), (1, 4, 4), (1, 8, 1)]
        );
        assert_eq!(pieces(2, 8, 4).count(), 2);
    }
}
