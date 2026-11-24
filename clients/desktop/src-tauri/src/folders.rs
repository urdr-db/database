//! Folders on disk that hold projects.
//!
//! The page may read and write only inside folders the user picked in the
//! system's folder dialog: a page cannot name a folder itself. The picked
//! folders are kept in a file in the app's settings folder, so a project in
//! a folder opens again after a restart. Every path the page gives is
//! resolved, links included, and refused unless it lies inside one of them.

use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use serde::Serialize;

/// An error the page turns into a `DOMException` of this `name`, as the
/// File System Access API throws.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FolderError {
    pub name: &'static str,
    pub message: String,
}

impl FolderError {
    fn not_allowed(path: &Path) -> Self {
        FolderError {
            name: "NotAllowedError",
            message: format!("{} is not in a folder you opened in Studio", path.display()),
        }
    }
}

impl From<std::io::Error> for FolderError {
    fn from(e: std::io::Error) -> Self {
        let name = match e.kind() {
            std::io::ErrorKind::NotFound => "NotFoundError",
            std::io::ErrorKind::PermissionDenied => "NotAllowedError",
            std::io::ErrorKind::AlreadyExists => "InvalidModificationError",
            std::io::ErrorKind::DirectoryNotEmpty => "InvalidModificationError",
            _ => "UnknownError",
        };
        FolderError {
            name,
            message: e.to_string(),
        }
    }
}

/// One entry of a folder.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// `file` or `directory`, as the File System Access API names them.
    pub kind: &'static str,
}

/// A file's size and when it last changed, in milliseconds since 1970.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Stat {
    pub kind: &'static str,
    pub size: u64,
    pub modified: u64,
}

/// The folders the user picked.
pub struct Folders {
    file: Option<PathBuf>,
    roots: Mutex<Vec<PathBuf>>,
}

impl Folders {
    /// Reads the picked folders from `file`.
    pub fn load(file: Option<PathBuf>) -> Self {
        let roots: Vec<PathBuf> = file
            .as_ref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Folders {
            file,
            roots: Mutex::new(roots),
        }
    }

    /// Adds a folder the user picked; returns it resolved.
    ///
    /// # Errors
    /// The folder does not exist, or the list cannot be saved.
    pub fn add(&self, picked: &Path) -> Result<PathBuf, FolderError> {
        let root = picked.canonicalize()?;
        let mut roots = self.lock();
        if !roots.contains(&root) {
            roots.push(root.clone());
            if let Some(file) = &self.file {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                let text = serde_json::to_vec_pretty(&*roots).map_err(|e| FolderError {
                    name: "UnknownError",
                    message: e.to_string(),
                })?;
                std::fs::write(file, text)?;
            }
        }
        Ok(root)
    }

    /// Resolves `path` and checks that it lies inside a picked folder. A
    /// path that does not exist yet is checked through its folder.
    ///
    /// # Errors
    /// The path is relative, climbs with `..`, or lies outside.
    pub fn check(&self, path: &str) -> Result<PathBuf, FolderError> {
        let path = Path::new(path);
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(FolderError::not_allowed(path));
        }
        let resolved = match path.canonicalize() {
            Ok(p) => p,
            Err(_) => {
                let parent = path
                    .parent()
                    .ok_or_else(|| FolderError::not_allowed(path))?;
                let name = path
                    .file_name()
                    .ok_or_else(|| FolderError::not_allowed(path))?;
                parent.canonicalize()?.join(name)
            }
        };
        if self.lock().iter().any(|root| resolved.starts_with(root)) {
            Ok(resolved)
        } else {
            Err(FolderError::not_allowed(path))
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<PathBuf>> {
        self.roots.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn list(&self, path: &str) -> Result<Vec<Entry>, FolderError> {
        let dir = self.check(path)?;
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            // Follows links, as a file manager shows them.
            let Ok(meta) = std::fs::metadata(entry.path()) else {
                continue;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            out.push(Entry {
                name,
                kind: if meta.is_dir() { "directory" } else { "file" },
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn stat(&self, path: &str) -> Result<Stat, FolderError> {
        let meta = std::fs::metadata(self.check(path)?)?;
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        Ok(Stat {
            kind: if meta.is_dir() { "directory" } else { "file" },
            size: meta.len(),
            modified,
        })
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>, FolderError> {
        Ok(std::fs::read(self.check(path)?)?)
    }

    /// Writes a file whole, through a temporary file beside it, so a crash
    /// never leaves half a file.
    pub fn write(&self, path: &str, bytes: &[u8]) -> Result<(), FolderError> {
        let target = self.check(path)?;
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| FolderError::not_allowed(&target))?;
        let temp = target.with_file_name(format!(".{name}.urdr-saving"));
        std::fs::write(&temp, bytes)?;
        if let Err(e) = std::fs::rename(&temp, &target) {
            let _ = std::fs::remove_file(&temp);
            return Err(e.into());
        }
        Ok(())
    }

    pub fn make_dir(&self, path: &str) -> Result<(), FolderError> {
        match std::fs::create_dir(self.check(path)?) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            other => Ok(other?),
        }
    }

    pub fn remove(&self, path: &str, recursive: bool) -> Result<(), FolderError> {
        let target = self.check(path)?;
        if self.lock().contains(&target) {
            // Never the picked folder itself.
            return Err(FolderError::not_allowed(&target));
        }
        if std::fs::metadata(&target)?.is_dir() {
            if recursive {
                std::fs::remove_dir_all(target)?;
            } else {
                std::fs::remove_dir(target)?;
            }
        } else {
            std::fs::remove_file(target)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Folders, String) {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let folders = Folders::load(Some(dir.path().join("folders.json")));
        let root = folders.add(&project).unwrap();
        (dir, folders, root.to_str().unwrap().to_string())
    }

    #[test]
    fn reads_and_writes_inside_a_picked_folder() {
        let (_dir, folders, root) = setup();
        folders.make_dir(&format!("{root}/q")).unwrap();
        folders.write(&format!("{root}/q/a.xq"), b"1 + 1").unwrap();
        assert_eq!(folders.read(&format!("{root}/q/a.xq")).unwrap(), b"1 + 1");
        assert_eq!(
            folders.list(&root).unwrap(),
            vec![Entry {
                name: "q".into(),
                kind: "directory"
            }]
        );
        let stat = folders.stat(&format!("{root}/q/a.xq")).unwrap();
        assert_eq!((stat.kind, stat.size), ("file", 5));
        assert_eq!(
            folders.stat(&format!("{root}/nope")).unwrap_err().name,
            "NotFoundError"
        );
        folders.remove(&format!("{root}/q"), true).unwrap();
        assert!(folders.list(&root).unwrap().is_empty());
    }

    #[test]
    fn refuses_paths_outside() {
        let (dir, folders, root) = setup();
        std::fs::write(dir.path().join("secret.txt"), "x").unwrap();
        let outside = dir.path().join("secret.txt");
        for path in [
            outside.to_str().unwrap().to_string(),
            format!("{root}/../secret.txt"),
            "secret.txt".to_string(),
        ] {
            assert_eq!(
                folders.read(&path).unwrap_err().name,
                "NotAllowedError",
                "{path}"
            );
        }
        // Nor the picked folder itself.
        assert_eq!(
            folders.remove(&root, true).unwrap_err().name,
            "NotAllowedError"
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_that_lead_outside() {
        let (dir, folders, root) = setup();
        std::fs::write(dir.path().join("secret.txt"), "x").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), format!("{root}/link.xml"))
            .unwrap();
        assert_eq!(
            folders.read(&format!("{root}/link.xml")).unwrap_err().name,
            "NotAllowedError"
        );
    }

    #[test]
    fn picked_folders_persist() {
        let (dir, _folders, root) = setup();
        let again = Folders::load(Some(dir.path().join("folders.json")));
        assert!(again.check(&format!("{root}/new.xq")).is_ok());
    }
}
