//! Bulk import of files and folders (`urdr import`, P1-20).

use std::path::{Path, PathBuf};

use urdr_protocol::v1;

use crate::{Client, ClientError};

/// What an import did.
#[derive(Debug, Default)]
pub struct ImportReport {
    /// Documents stored.
    pub stored: usize,
    /// Collections created for folders (ones that existed are reused).
    pub collections: usize,
    /// Files left out because their names do not end in `.xml`, and
    /// symbolic links, which are never followed.
    pub skipped: Vec<PathBuf>,
    /// Files and folders that could not be imported, and why. The import
    /// goes on after each of these.
    pub failed: Vec<(PathBuf, ClientError)>,
}

/// An error that ends the import: the connection is unusable, rather than
/// one file or folder being refused.
fn ends_import(e: &ClientError) -> bool {
    match e {
        ClientError::Server(s) => s.fatal,
        ClientError::Config(_) => false,
        _ => true,
    }
}

fn is_xml(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
}

impl Client {
    /// Imports `source` into `collection` of `database`.
    ///
    /// A file is stored as `collection/NAME`. A folder's `.xml` files are
    /// stored the same way, and each sub-folder becomes a sub-collection
    /// of the same name, recursively; other files and symbolic links are
    /// skipped. `collection` is created if it does not exist (its parent
    /// must), and so are the sub-collections. Documents that exist are
    /// replaced, so running an import again brings the database up to date
    /// with the folder.
    ///
    /// A file the server refuses (not well-formed, a name it does not
    /// accept, no permission) is listed in [`ImportReport::failed`] and the
    /// import goes on.
    ///
    /// # Errors
    /// The connection failed, or `source` cannot be read at all.
    pub async fn import(
        &mut self,
        source: &Path,
        database: &str,
        collection: &str,
    ) -> Result<ImportReport, ClientError> {
        let collection = collection.trim_matches('/');
        let meta = std::fs::symlink_metadata(source)
            .map_err(|e| ClientError::Config(format!("{}: {e}", source.display())))?;
        let mut report = ImportReport::default();
        if !self
            .ensure_collection(database, collection, &mut report)
            .await?
        {
            return Err(report.failed.pop().map_or(ClientError::Closed, |(_, e)| e));
        }
        if meta.is_dir() {
            self.import_folder(source, database, collection, &mut report)
                .await?;
        } else if meta.is_file() {
            self.import_file(source, database, collection, &mut report)
                .await?;
        } else {
            report.skipped.push(source.to_owned());
        }
        Ok(report)
    }

    /// Creates `collection` unless it exists; false (with the error in
    /// `report`) if the server refused.
    async fn ensure_collection(
        &mut self,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<bool, ClientError> {
        match self.create_collection(database, collection).await {
            Ok(()) => {
                report.collections += 1;
                Ok(true)
            }
            Err(e) if e.code() == Some("urdr:RES0002") => Ok(true),
            Err(e) if ends_import(&e) => Err(e),
            Err(e) => {
                report
                    .failed
                    .push((PathBuf::from(format!("{database}/{collection}")), e));
                Ok(false)
            }
        }
    }

    async fn import_file(
        &mut self,
        file: &Path,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<(), ClientError> {
        let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
            report.failed.push((
                file.to_owned(),
                ClientError::Config("the file name is not valid UTF-8".into()),
            ));
            return Ok(());
        };
        let data = match std::fs::read(file) {
            Ok(d) => d,
            Err(e) => {
                report
                    .failed
                    .push((file.to_owned(), ClientError::Config(e.to_string())));
                return Ok(());
            }
        };
        let path = format!("{collection}/{name}");
        match self
            .store_document(database, &path, v1::StoreMode::Upsert, &data)
            .await
        {
            Ok(()) => report.stored += 1,
            Err(e) if ends_import(&e) => return Err(e),
            Err(e) => report.failed.push((file.to_owned(), e)),
        }
        Ok(())
    }

    async fn import_folder(
        &mut self,
        folder: &Path,
        database: &str,
        collection: &str,
        report: &mut ImportReport,
    ) -> Result<(), ClientError> {
        // Folders to visit, with their collection; files of a folder are
        // stored before its sub-folders are entered, in name order.
        let mut pending = vec![(folder.to_owned(), collection.to_owned())];
        while let Some((folder, collection)) = pending.pop() {
            let mut entries =
                match std::fs::read_dir(&folder).and_then(|it| it.collect::<Result<Vec<_>, _>>()) {
                    Ok(e) => e,
                    Err(e) => {
                        report
                            .failed
                            .push((folder, ClientError::Config(e.to_string())));
                        continue;
                    }
                };
            entries.sort_by_key(std::fs::DirEntry::file_name);
            let mut folders = Vec::new();
            for entry in entries {
                let path = entry.path();
                match entry.file_type() {
                    Ok(t) if t.is_dir() => folders.push(path),
                    Ok(t) if t.is_file() && is_xml(&path) => {
                        self.import_file(&path, database, &collection, report)
                            .await?;
                    }
                    Ok(_) => report.skipped.push(path),
                    Err(e) => report
                        .failed
                        .push((path, ClientError::Config(e.to_string()))),
                }
            }
            // Pushed in reverse, so they are visited in name order.
            for sub in folders.into_iter().rev() {
                let Some(name) = sub.file_name().and_then(|n| n.to_str()) else {
                    report.failed.push((
                        sub,
                        ClientError::Config("the folder name is not valid UTF-8".into()),
                    ));
                    continue;
                };
                let child = format!("{collection}/{name}");
                if self.ensure_collection(database, &child, report).await? {
                    pending.push((sub, child));
                }
            }
        }
        Ok(())
    }
}
