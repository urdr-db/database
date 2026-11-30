//! The query sandbox (P1-21, architecture invariant 15).
//!
//! A query works on the database only. Reaching outside it (reading or
//! writing a file, opening a network connection, running a program) needs
//! two things:
//!
//! 1. a grant: the server privilege `files`, `network` or `processes`, held
//!    by one of the user's roles or by the user ([`crate::access`]); and
//! 2. the server's allow-list: the folders, hosts and programs the
//!    administrator opened for queries at all ([`SandboxConfig`]).
//!
//! Both are empty by default, so everything is off. The server's own
//! folders (the data directory with its databases, keys and security file)
//! are never reachable, even when an allowed folder contains them: a query
//! that could read the raw files would bypass every permission.
//!
//! Any feature that leaves the database, such as `fn:doc` on a `file:`
//! URI, `fn:unparsed-text` or an HTTP client, must ask [`Sandbox`] first
//! and use only the path it returns. Paths are resolved (`..` and symbolic
//! links) before they are compared, so a link inside an allowed folder
//! cannot point out of it. A link put in place between the check and the
//! use could still lead elsewhere, so a feature that reads a file opens it
//! with [`Sandbox::open_file`], which walks down from the allowed folder
//! without following any link.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::access::{AccessControl, AccessError, Action, ServerPrivilege};

/// What the administrator opens to queries. Empty lists allow nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxConfig {
    /// Folders whose files and sub-folders queries may read. Each must
    /// exist.
    pub folders: Vec<PathBuf>,
    /// Folders queries may also write in: create, change, move and delete
    /// files and sub-folders (decision: folders are read-only unless
    /// opened for writing). Each must exist; queries may read them too.
    pub write_folders: Vec<PathBuf>,
    /// Hosts queries may connect to: `example.org`, `*.example.org` (any
    /// subdomain, not the domain itself), or either with `:PORT`. Names are
    /// compared without regard to case. Queries fetch over `https:` only,
    /// and only from public addresses, except from a host named exactly
    /// (not with `*.`): it may also lie inside the server's own network,
    /// such as `localhost`, `10.0.0.5` or an intranet name, and written as
    /// `http://name` or `http://name:PORT` it may be fetched over plain
    /// `http:` too ([`Sandbox::url`]).
    pub hosts: Vec<String>,
    /// Programs queries may run, by path. Each must exist.
    pub programs: Vec<PathBuf>,
    /// Folders under which administrators may open more folders while the
    /// server runs ([`Sandbox::with_added`]); they open nothing themselves.
    /// Each must exist.
    pub folder_roots: Vec<PathBuf>,
}

/// What administrators opened to queries while the server runs, on top of
/// the server's configuration. Hosts may be any pattern; folders must lie
/// under one of the configuration's [`SandboxConfig::folder_roots`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddedOpenings {
    /// Folders queries may read.
    pub folders: Vec<PathBuf>,
    /// Folders queries may read and write.
    pub write_folders: Vec<PathBuf>,
    /// Host patterns, as in [`SandboxConfig::hosts`].
    pub hosts: Vec<String>,
}

/// One allowed host pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostPattern {
    /// Lowercase name, without a leading `*.`.
    name: String,
    /// True for `*.name`: subdomains of `name`.
    subdomains: bool,
    port: Option<u16>,
}

impl HostPattern {
    pub(crate) fn parse(text: &str) -> Result<Self, AccessError> {
        let invalid = || AccessError::Invalid(format!("invalid host pattern {text:?}"));
        let (host, port) = match text.rsplit_once(':') {
            // An IPv6 literal is written in brackets: `[::1]:8080`.
            Some((h, p)) if !h.contains(':') || h.ends_with(']') => {
                (h, Some(p.parse::<u16>().map_err(|_| invalid())?))
            }
            _ => (text, None),
        };
        let (name, subdomains) = match host.strip_prefix("*.") {
            Some(rest) => (rest, true),
            None => (host, false),
        };
        if name.is_empty() || name.contains(['*', '/', ' ']) {
            return Err(invalid());
        }
        Ok(HostPattern {
            name: name.to_ascii_lowercase(),
            subdomains,
            port,
        })
    }

    pub(crate) fn matches(&self, host: &str, port: u16) -> bool {
        if self.port.is_some_and(|p| p != port) {
            return false;
        }
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if self.subdomains {
            host.strip_suffix(&self.name)
                .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.'))
        } else {
            host == self.name
        }
    }
}

/// One host the server opens to queries.
#[derive(Clone, Debug, PartialEq, Eq)]
struct OpenHost {
    pattern: HostPattern,
    /// Written `http://…`: plain `http:` is allowed too.
    plain_http: bool,
}

impl OpenHost {
    fn parse(text: &str) -> Result<Self, AccessError> {
        let lower = text.to_ascii_lowercase();
        let (rest, plain_http) = if lower.starts_with("http://") {
            (&text[7..], true)
        } else if lower.starts_with("https://") {
            (&text[8..], false)
        } else {
            (text, false)
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let pattern = HostPattern::parse(rest)?;
        if plain_http && pattern.subdomains {
            return Err(AccessError::Invalid(format!(
                "invalid host pattern {text:?}: plain http: is allowed only for a host \
                 named exactly, not for *.name"
            )));
        }
        Ok(OpenHost {
            pattern,
            plain_http,
        })
    }
}

/// An address a query may fetch, as [`Sandbox::url`] checked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryUrl {
    /// The address split into its parts.
    pub url: crate::schema_sites::SchemaUrl,
    /// Whether the host may resolve to an address inside the server's own
    /// network: it is named exactly in the server's list.
    pub internal: bool,
}

impl QueryUrl {
    /// Checks that a fetch of this address may connect to `address`, one
    /// of the addresses its host resolved to: a public address, or any
    /// address for a host the server names exactly.
    ///
    /// # Errors
    /// [`AccessError::Denied`] for an internal address of a host opened
    /// only through a `*.name` pattern.
    pub fn check_address(&self, address: std::net::IpAddr) -> Result<(), AccessError> {
        if self.internal || crate::schema_sites::is_public(address) {
            Ok(())
        } else {
            Err(AccessError::Denied(format!(
                "{} resolves to {address}, an address inside the server's own network; \
                 queries reach such addresses only on a host the server names exactly",
                self.url.host
            )))
        }
    }
}

/// The allow-lists, resolved, and the folders that stay closed.
#[derive(Clone, Debug, Default)]
pub struct Sandbox {
    /// The server's configuration, as given.
    config: SandboxConfig,
    /// What administrators added, resolved.
    added: AddedOpenings,
    /// [`SandboxConfig::folder_roots`], resolved.
    roots: Vec<PathBuf>,
    folders: Vec<PathBuf>,
    /// The folders opened for writing; also in `folders`.
    writable: Vec<PathBuf>,
    hosts: Vec<OpenHost>,
    programs: Vec<PathBuf>,
    protected: Vec<PathBuf>,
}

impl fmt::Display for Sandbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} folder(s) ({} writable), {} host pattern(s) and {} program(s) open to queries",
            self.folders.len(),
            self.writable.len(),
            self.hosts.len(),
            self.programs.len()
        )
    }
}

impl Sandbox {
    /// A sandbox that allows nothing, whatever the grants.
    #[must_use]
    pub fn deny_all() -> Self {
        Sandbox::default()
    }

    /// Resolves `config`. `protected` lists the server's own folders, such
    /// as the data directory, which queries may never reach. Fails if an
    /// allowed folder or program does not exist, a host pattern is
    /// malformed, or an allowed folder lies inside a protected one.
    pub fn new(config: &SandboxConfig, protected: &[&Path]) -> Result<Self, AccessError> {
        let resolve = |what: &str, p: &Path| {
            p.canonicalize()
                .map_err(|e| AccessError::Invalid(format!("{what} {}: {e}", p.display())))
        };
        let protected = protected
            .iter()
            .map(|p| resolve("protected folder", p))
            .collect::<Result<Vec<_>, _>>()?;
        let writable = config
            .write_folders
            .iter()
            .map(|p| resolve("writable folder", p))
            .collect::<Result<Vec<_>, _>>()?;
        let mut folders = config
            .folders
            .iter()
            .map(|p| resolve("allowed folder", p))
            .collect::<Result<Vec<_>, _>>()?;
        folders.extend(writable.iter().cloned());
        for folder in &folders {
            if protected.iter().any(|p| folder.starts_with(p)) {
                return Err(AccessError::Invalid(format!(
                    "allowed folder {} is inside the server's own files",
                    folder.display()
                )));
            }
        }
        let programs = config
            .programs
            .iter()
            .map(|p| resolve("allowed program", p))
            .collect::<Result<Vec<_>, _>>()?;
        let hosts = config
            .hosts
            .iter()
            .map(|h| OpenHost::parse(h))
            .collect::<Result<Vec<_>, _>>()?;
        let roots = config
            .folder_roots
            .iter()
            .map(|p| resolve("folder root", p))
            .collect::<Result<Vec<_>, _>>()?;
        for root in &roots {
            if protected.iter().any(|p| root.starts_with(p)) {
                return Err(AccessError::Invalid(format!(
                    "folder root {} is inside the server's own files",
                    root.display()
                )));
            }
        }
        Ok(Sandbox {
            config: config.clone(),
            added: AddedOpenings::default(),
            roots,
            folders,
            writable,
            hosts,
            programs,
            protected,
        })
    }

    /// This sandbox with `added` opened on top of the server's
    /// configuration, replacing what was added before.
    ///
    /// # Errors
    /// [`AccessError::Invalid`] if a folder does not exist or lies outside
    /// every folder root, or a host pattern is malformed.
    pub fn with_added(&self, added: &AddedOpenings) -> Result<Sandbox, AccessError> {
        let folders = added
            .folders
            .iter()
            .map(|f| self.addable_folder(f))
            .collect::<Result<Vec<_>, _>>()?;
        let write_folders = added
            .write_folders
            .iter()
            .map(|f| self.addable_folder(f))
            .collect::<Result<Vec<_>, _>>()?;
        let hosts = added
            .hosts
            .iter()
            .map(|h| Sandbox::host_pattern(h))
            .collect::<Result<Vec<_>, _>>()?;
        let mut merged = self.config.clone();
        merged.folders.extend(folders.iter().cloned());
        merged.write_folders.extend(write_folders.iter().cloned());
        merged.hosts.extend(hosts.iter().cloned());
        let protected: Vec<&Path> = self.protected.iter().map(PathBuf::as_path).collect();
        let mut next = Sandbox::new(&merged, &protected)?;
        next.config = self.config.clone();
        next.added = AddedOpenings {
            folders,
            write_folders,
            hosts,
        };
        Ok(next)
    }

    /// `path` resolved, if administrators may open it: an existing folder
    /// under one of the folder roots, outside the server's own files.
    ///
    /// # Errors
    /// [`AccessError::Invalid`] otherwise.
    pub fn addable_folder(&self, path: &Path) -> Result<PathBuf, AccessError> {
        let resolved = path
            .canonicalize()
            .map_err(|e| AccessError::Invalid(format!("folder {}: {e}", path.display())))?;
        if !resolved.is_dir() {
            return Err(AccessError::Invalid(format!(
                "{} is not a folder",
                path.display()
            )));
        }
        if self.protected.iter().any(|p| resolved.starts_with(p)) {
            return Err(AccessError::Invalid(format!(
                "{} is inside the server's own files",
                path.display()
            )));
        }
        if !self.roots.iter().any(|r| resolved.starts_with(r)) {
            return Err(AccessError::Invalid(if self.roots.is_empty() {
                format!(
                    "{} cannot be opened: the server sets no folder roots \
                     (--allow-folder-root), so folders are opened only in its configuration",
                    path.display()
                )
            } else {
                format!(
                    "{} is not under a folder root of the server (--allow-folder-root)",
                    path.display()
                )
            }));
        }
        Ok(resolved)
    }

    /// `pattern` as a host entry is kept: checked, trimmed and in lower
    /// case.
    ///
    /// # Errors
    /// [`AccessError::Invalid`] for a malformed pattern.
    pub fn host_pattern(pattern: &str) -> Result<String, AccessError> {
        let text = pattern.trim().to_ascii_lowercase();
        OpenHost::parse(&text)?;
        Ok(text)
    }

    /// The server's configuration, as given.
    #[must_use]
    pub fn config(&self) -> &SandboxConfig {
        &self.config
    }

    /// What administrators added, resolved.
    #[must_use]
    pub fn added(&self) -> &AddedOpenings {
        &self.added
    }

    /// The folder roots, resolved.
    #[must_use]
    pub fn folder_roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// True if nothing at all is open to queries.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.folders.is_empty() && self.hosts.is_empty() && self.programs.is_empty()
    }

    /// Checks that `user` may use the file `path` and returns it resolved:
    /// the user needs the `files` grant, and the resolved path must lie in
    /// an allowed folder and outside the server's own. `path` must be
    /// absolute; a file that does not exist yet (for writing) is resolved
    /// through its folder.
    pub fn file(
        &self,
        access: &AccessControl,
        user: &str,
        path: &Path,
    ) -> Result<PathBuf, AccessError> {
        access.check(user, &Action::Capability(ServerPrivilege::Files))?;
        let denied = || AccessError::Denied(format!("{} is not open to queries", path.display()));
        if !path.is_absolute() {
            return Err(denied());
        }
        let resolved = match path.canonicalize() {
            Ok(p) => p,
            Err(_) => {
                // A new file: its folder must exist, and its name be a
                // plain name.
                let (Some(parent), Some(Component::Normal(name))) =
                    (path.parent(), path.components().next_back())
                else {
                    return Err(denied());
                };
                parent.canonicalize().map_err(|_| denied())?.join(name)
            }
        };
        let inside = self.folders.iter().any(|f| resolved.starts_with(f));
        let protected = self.protected.iter().any(|p| resolved.starts_with(p));
        if inside && !protected {
            Ok(resolved)
        } else {
            Err(denied())
        }
    }

    /// Opens the file `path` for reading, as [`Sandbox::file`] allows it,
    /// and gives it with its resolved path. The file is opened from the
    /// allowed folder down, one name at a time, following no symbolic
    /// link on the way: the path [`Sandbox::file`] resolved has none, so a
    /// link found now was put there since the check, and the open fails
    /// rather than leave the folder. Only a plain file opens; a pipe is
    /// opened without waiting for a writer (Unix), and refused.
    ///
    /// # Errors
    /// As [`Sandbox::file`]; [`AccessError::Denied`] also if the file is
    /// missing, not a plain file, or changed since the check.
    pub fn open_file(
        &self,
        access: &AccessControl,
        user: &str,
        path: &Path,
    ) -> Result<(std::fs::File, PathBuf), AccessError> {
        let resolved = self.file(access, user, path)?;
        let denied =
            |why: &dyn fmt::Display| AccessError::Denied(format!("{}: {why}", path.display()));
        // The outermost allowed folder holding it (a folder can be allowed
        // both on its own and inside another), so the walk without links
        // covers as much of the path as it can.
        let (root, inside) = self
            .folders
            .iter()
            .filter_map(|f| resolved.strip_prefix(f).ok().map(|rest| (f, rest)))
            .min_by_key(|(f, _)| f.as_os_str().len())
            .ok_or_else(|| denied(&"it is not open to queries"))?;
        let file = open_beneath(root, inside).map_err(|e| denied(&e))?;
        Ok((file, resolved))
    }

    /// What is at `path`, for the EXPath File functions (`file:exists`,
    /// `file:size` and the like): `None` if nothing is there. The user
    /// needs the `files` grant, and the path, resolved, must lie in an
    /// allowed folder, as for [`Sandbox::file`]; a missing path must lie
    /// below an existing folder that is allowed, so the answer says
    /// nothing about what lies outside. The entry is read from the
    /// allowed folder down without following links.
    ///
    /// # Errors
    /// [`AccessError::Denied`] if the user or the path is not allowed, or
    /// the entry cannot be read.
    pub fn entry(
        &self,
        access: &AccessControl,
        user: &str,
        path: &Path,
    ) -> Result<Option<Entry>, AccessError> {
        access.check(user, &Action::Capability(ServerPrivilege::Files))?;
        let Some(resolved) = self.resolve_existing(path)? else {
            return Ok(None);
        };
        let denied =
            |why: &dyn fmt::Display| AccessError::Denied(format!("{}: {why}", path.display()));
        let (root, inside) = self.beneath(&resolved).ok_or_else(|| self.closed(path))?;
        let names = plain_names(inside).map_err(|e| denied(&e))?;
        let metadata = match names.split_last() {
            None => cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())
                .and_then(|d| d.dir_metadata()),
            Some((name, folders)) => {
                dir_beneath(root, folders).and_then(|d| d.symlink_metadata(name))
            }
        }
        .map_err(|e| denied(&e))?;
        if metadata.file_type().is_symlink() {
            // The resolved path had none: one was put there since.
            return Err(denied(&"it changed while it was read"));
        }
        let name = resolved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Some(Entry::new(name, &metadata, false)))
    }

    /// The entries of the folder `path`, sorted by name, as
    /// [`Sandbox::entry`] allows it. A symbolic link in it is listed as
    /// what it points to, with [`Entry::link`] set, if that lies in an
    /// allowed folder too; other links are left out.
    ///
    /// # Errors
    /// As [`Sandbox::entry`]; [`AccessError::NotFound`] if there is no such
    /// folder, or `path` is not one.
    pub fn list(
        &self,
        access: &AccessControl,
        user: &str,
        path: &Path,
    ) -> Result<Vec<Entry>, AccessError> {
        access.check(user, &Action::Capability(ServerPrivilege::Files))?;
        let not_found = || AccessError::NotFound(format!("{} is not a folder", path.display()));
        let resolved = self.resolve_existing(path)?.ok_or_else(not_found)?;
        let denied =
            |why: &dyn fmt::Display| AccessError::Denied(format!("{}: {why}", path.display()));
        let (root, inside) = self.beneath(&resolved).ok_or_else(|| self.closed(path))?;
        let names = plain_names(inside).map_err(|e| denied(&e))?;
        let dir = match dir_beneath(root, &names) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => return Err(not_found()),
            Err(e) => return Err(denied(&e)),
        };
        let mut entries = Vec::new();
        for entry in dir.entries().map_err(|e| denied(&e))? {
            let entry = entry.map_err(|e| denied(&e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let metadata = entry.metadata().map_err(|e| denied(&e))?;
            if !metadata.file_type().is_symlink() {
                entries.push(Entry::new(name, &metadata, false));
                continue;
            }
            // Followed only to where queries may go anyway.
            let target = resolved.join(entry.file_name());
            if let Ok(t) = target.canonicalize()
                && self.beneath(&t).is_some()
                && let Ok(m) = std::fs::metadata(&t)
            {
                entries.push(Entry::from_std(name, &m, true));
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    /// `path` with its `..` and links resolved, if it exists. A path that
    /// does not exist must lie below an existing folder queries may reach.
    fn resolve_existing(&self, path: &Path) -> Result<Option<PathBuf>, AccessError> {
        if !path.is_absolute() {
            return Err(self.closed(path));
        }
        match path.canonicalize() {
            Ok(resolved) => {
                if self.beneath(&resolved).is_some() {
                    Ok(Some(resolved))
                } else {
                    Err(self.closed(path))
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                let folder = path
                    .ancestors()
                    .skip(1)
                    .find_map(|a| a.canonicalize().ok())
                    .ok_or_else(|| self.closed(path))?;
                if self.beneath(&folder).is_some() {
                    Ok(None)
                } else {
                    Err(self.closed(path))
                }
            }
            Err(e) => Err(AccessError::Denied(format!("{}: {e}", path.display()))),
        }
    }

    /// The outermost allowed folder holding the resolved path `resolved`
    /// (a folder can be allowed both on its own and inside another), and
    /// the rest of the path below it, unless it lies in the server's own
    /// folders.
    fn beneath<'a>(&'a self, resolved: &'a Path) -> Option<(&'a Path, &'a Path)> {
        if self.protected.iter().any(|p| resolved.starts_with(p)) {
            return None;
        }
        self.folders
            .iter()
            .filter_map(|f| {
                resolved
                    .strip_prefix(f)
                    .ok()
                    .map(|rest| (f.as_path(), rest))
            })
            .min_by_key(|(f, _)| f.as_os_str().len())
    }

    /// Writes `data` to the file `path`, replacing what it held, or after
    /// it with `append`; a missing file is created. The user needs the
    /// `files` grant, and the file's folder, resolved, must lie in a
    /// folder opened for writing. The file is opened from that folder
    /// down without following any link, so a link at the file's own
    /// name fails the write rather than lead elsewhere.
    ///
    /// # Errors
    /// [`FileError::NoDir`] if the folder does not exist,
    /// [`FileError::IsDir`] if `path` is a folder, [`FileError::Denied`]
    /// if it is not open for writing, [`FileError::Io`] if writing fails.
    pub fn write_file(
        &self,
        access: &AccessControl,
        user: &str,
        path: &Path,
        data: &[u8],
        append: bool,
    ) -> Result<(), FileError> {
        use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
        use std::io::Write;
        let (dir, name) = self.writable_parent(access, user, path)?;
        if dir.symlink_metadata(&name).is_ok_and(|m| m.is_dir()) {
            return Err(FileError::IsDir(format!("{} is a folder", path.display())));
        }
        let mut options = cap_std::fs::OpenOptions::new();
        options
            .write(true)
            .create(true)
            .append(append)
            .truncate(!append)
            .follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed());
        }
        let io = |e: std::io::Error| FileError::Io(format!("{}: {e}", path.display()));
        let mut file = dir.open_with(&name, &options).map_err(io)?;
        if !file.metadata().map_err(io)?.is_file() {
            return Err(FileError::Io(format!(
                "{} is not a plain file",
                path.display()
            )));
        }
        file.write_all(data).map_err(io)?;
        file.flush().map_err(io)
    }

    /// Creates the folder `path` and any missing folders above it, in a
    /// folder opened for writing. An existing folder is fine.
    ///
    /// # Errors
    /// [`FileError::Exists`] if a file is in the way, [`FileError::Denied`]
    /// if the path is not open for writing, [`FileError::Io`] if creating
    /// fails.
    pub fn create_dir(
        &self,
        access: &AccessControl,
        user: &str,
        path: &Path,
    ) -> Result<(), FileError> {
        use cap_fs_ext::DirExt;
        access
            .check(user, &Action::Capability(ServerPrivilege::Files))
            .map_err(|e| FileError::Denied(e.to_string()))?;
        if !path.is_absolute() {
            return Err(self.not_writable(path));
        }
        // The nearest folder that exists, and the names still to create.
        let mut missing = Vec::new();
        let mut existing = path;
        let resolved = loop {
            match existing.canonicalize() {
                Ok(r) => break r,
                Err(_) => {
                    let (Some(parent), Some(Component::Normal(name))) =
                        (existing.parent(), existing.components().next_back())
                    else {
                        return Err(self.not_writable(path));
                    };
                    missing.push(name);
                    existing = parent;
                }
            }
        };
        let (root, inside) = self
            .writable_beneath(&resolved)
            .ok_or_else(|| self.not_writable(path))?;
        let io = |e: std::io::Error| FileError::Io(format!("{}: {e}", path.display()));
        let names = plain_names(inside).map_err(io)?;
        let mut dir = match dir_beneath(root, &names) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => {
                return Err(FileError::Exists(format!(
                    "{} is a file, not a folder",
                    existing.display()
                )));
            }
            Err(e) => return Err(io(e)),
        };
        for name in missing.into_iter().rev() {
            match dir.create_dir(name) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(io(e)),
            }
            dir = dir.open_dir_nofollow(name).map_err(io)?;
        }
        Ok(())
    }

    /// Deletes the file or folder `path` in a folder opened for writing; a
    /// folder that is not empty only with `recursive`. A symbolic link is
    /// deleted itself, never what it points to. A folder opened for
    /// writing cannot be deleted itself.
    ///
    /// # Errors
    /// [`FileError::NotFound`] if nothing is there, [`FileError::IsDir`]
    /// for a folder that is not empty without `recursive`,
    /// [`FileError::Denied`] if it is not open for writing,
    /// [`FileError::Io`] if deleting fails.
    pub fn delete(
        &self,
        access: &AccessControl,
        user: &str,
        path: &Path,
        recursive: bool,
    ) -> Result<(), FileError> {
        let (dir, name) = match self.writable_parent(access, user, path) {
            Err(FileError::NoDir(m)) => return Err(FileError::NotFound(m)),
            other => other?,
        };
        let io = |e: std::io::Error| FileError::Io(format!("{}: {e}", path.display()));
        let metadata = match dir.symlink_metadata(&name) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(FileError::NotFound(format!(
                    "{} does not exist",
                    path.display()
                )));
            }
            Err(e) => return Err(io(e)),
        };
        if !metadata.is_dir() {
            return dir.remove_file(&name).map_err(io);
        }
        if recursive {
            dir.remove_dir_all(&name).map_err(io)
        } else {
            dir.remove_dir(&name).map_err(|e| {
                if dir
                    .read_dir(&name)
                    .is_ok_and(|mut entries| entries.next().is_some())
                {
                    FileError::IsDir(format!("{} is a folder that is not empty", path.display()))
                } else {
                    io(e)
                }
            })
        }
    }

    /// Moves the file or folder `from` to `to`, both in folders opened for
    /// writing. A file already at `to` is replaced; if `to` is a folder,
    /// `from` moves into it.
    ///
    /// # Errors
    /// [`FileError::NotFound`] if `from` does not exist, [`FileError::NoDir`]
    /// if `to`'s folder does not, [`FileError::Denied`] if either is not
    /// open for writing, [`FileError::Io`] if the move fails (also across
    /// file systems).
    pub fn rename(
        &self,
        access: &AccessControl,
        user: &str,
        from: &Path,
        to: &Path,
    ) -> Result<(), FileError> {
        let (from_dir, from_name) = match self.writable_parent(access, user, from) {
            Err(FileError::NoDir(m)) => return Err(FileError::NotFound(m)),
            other => other?,
        };
        if from_dir.symlink_metadata(&from_name).is_err() {
            return Err(FileError::NotFound(format!(
                "{} does not exist",
                from.display()
            )));
        }
        let target = if to.is_dir() {
            to.join(&from_name)
        } else {
            to.to_path_buf()
        };
        let (to_dir, to_name) = self.writable_parent(access, user, &target)?;
        from_dir
            .rename(&from_name, &to_dir, &to_name)
            .map_err(|e| FileError::Io(format!("{} to {}: {e}", from.display(), to.display())))
    }

    /// The folder of `path`, opened without following links from a folder
    /// opened for writing, and `path`'s own name in it.
    fn writable_parent(
        &self,
        access: &AccessControl,
        user: &str,
        path: &Path,
    ) -> Result<(cap_std::fs::Dir, std::ffi::OsString), FileError> {
        access
            .check(user, &Action::Capability(ServerPrivilege::Files))
            .map_err(|e| FileError::Denied(e.to_string()))?;
        let (Some(parent), Some(Component::Normal(name))) = (
            path.parent().filter(|_| path.is_absolute()),
            path.components().next_back(),
        ) else {
            return Err(self.not_writable(path));
        };
        let resolved = match parent.canonicalize() {
            Ok(r) => r,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                // Said only of a folder that would be writable.
                let known = parent
                    .ancestors()
                    .find_map(|a| a.canonicalize().ok())
                    .is_some_and(|a| self.writable_beneath(&a).is_some());
                return Err(if known {
                    FileError::NoDir(format!("the folder of {} does not exist", path.display()))
                } else {
                    self.not_writable(path)
                });
            }
            Err(e) => return Err(FileError::Io(format!("{}: {e}", path.display()))),
        };
        let (root, inside) = self
            .writable_beneath(&resolved)
            .ok_or_else(|| self.not_writable(path))?;
        // A folder opened for writing may hold the server's own files
        // further down: they are not writable, and neither is any entry
        // holding them, so a query cannot delete, move or replace the
        // databases by naming a folder above them.
        let target = resolved.join(name);
        if self.protected.iter().any(|p| p.starts_with(&target)) {
            return Err(self.not_writable(path));
        }
        let io = |e: std::io::Error| FileError::Io(format!("{}: {e}", path.display()));
        let names = plain_names(inside).map_err(io)?;
        let dir = dir_beneath(root, &names).map_err(io)?;
        Ok((dir, name.to_owned()))
    }

    /// As [`Sandbox::beneath`], over the folders opened for writing.
    fn writable_beneath<'a>(&'a self, resolved: &'a Path) -> Option<(&'a Path, &'a Path)> {
        if self.protected.iter().any(|p| resolved.starts_with(p)) {
            return None;
        }
        self.writable
            .iter()
            .filter_map(|f| {
                resolved
                    .strip_prefix(f)
                    .ok()
                    .map(|rest| (f.as_path(), rest))
            })
            .min_by_key(|(f, _)| f.as_os_str().len())
    }

    fn not_writable(&self, path: &Path) -> FileError {
        FileError::Denied(format!(
            "{} is not open to queries for writing",
            path.display()
        ))
    }

    fn closed(&self, path: &Path) -> AccessError {
        AccessError::Denied(format!("{} is not open to queries", path.display()))
    }

    /// Checks that `user` may connect to `host` on `port`: the user needs
    /// the `network` grant, and a host pattern must match.
    pub fn host(
        &self,
        access: &AccessControl,
        user: &str,
        host: &str,
        port: u16,
    ) -> Result<(), AccessError> {
        access.check(user, &Action::Capability(ServerPrivilege::Network))?;
        if self.hosts.iter().any(|h| h.pattern.matches(host, port)) {
            Ok(())
        } else {
            Err(AccessError::Denied(format!(
                "host {host} port {port} is not open to queries"
            )))
        }
    }

    /// Checks that `user`'s queries may fetch `url`, an `https:` or `http:`
    /// address: the user needs the `network` grant, and the host and port
    /// must match a host the server opens. Plain `http:` needs a host
    /// opened as `http://name`. Every redirect is a new address to check,
    /// and every address a host name resolves to must pass
    /// [`QueryUrl::check_address`].
    ///
    /// # Errors
    /// [`AccessError::Denied`] naming what is wrong.
    pub fn url(
        &self,
        access: &AccessControl,
        user: &str,
        url: &str,
    ) -> Result<QueryUrl, AccessError> {
        access.check(user, &Action::Capability(ServerPrivilege::Network))?;
        let parsed = crate::schema_sites::parse_url(url, true, "address")?;
        // Patterns write IPv6 addresses in brackets.
        let name = if parsed.host.contains(':') {
            format!("[{}]", parsed.host)
        } else {
            parsed.host.clone()
        };
        let matching: Vec<&OpenHost> = self
            .hosts
            .iter()
            .filter(|h| h.pattern.matches(&name, parsed.port))
            .collect();
        if matching.is_empty() {
            return Err(AccessError::Denied(format!(
                "host {name} port {} is not open to queries",
                parsed.port
            )));
        }
        if !parsed.secure && !matching.iter().any(|h| h.plain_http) {
            let listed = if parsed.port == 80 {
                name
            } else {
                format!("{name}:{}", parsed.port)
            };
            return Err(AccessError::Denied(format!(
                "{} is fetched over https: only; the server opens plain http: to a host \
                 listed as http://{listed}",
                parsed.url
            )));
        }
        let internal = matching.iter().any(|h| !h.pattern.subdomains);
        Ok(QueryUrl {
            url: parsed,
            internal,
        })
    }

    /// Checks that `user` may run `program` and returns its resolved path:
    /// the user needs the `processes` grant, and the program must be one
    /// the server allows.
    pub fn program(
        &self,
        access: &AccessControl,
        user: &str,
        program: &Path,
    ) -> Result<PathBuf, AccessError> {
        access.check(user, &Action::Capability(ServerPrivilege::Processes))?;
        let denied = || {
            AccessError::Denied(format!(
                "program {} is not open to queries",
                program.display()
            ))
        };
        let resolved = program.canonicalize().map_err(|_| denied())?;
        if self.programs.contains(&resolved) {
            Ok(resolved)
        } else {
            Err(denied())
        }
    }
}

/// Opens the plain file at `inside`, a relative path, in the folder
/// `root`, one name at a time without following any symbolic link: a
/// link anywhere on the way fails the open. A pipe is opened without
/// waiting for a writer (Unix), then refused with the other files that
/// are not plain.
fn open_beneath(root: &Path, inside: &Path) -> std::io::Result<std::fs::File> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use std::io::{Error, ErrorKind};

    let names = plain_names(inside)?;
    let Some((file_name, folders)) = names.split_last() else {
        return Err(Error::new(ErrorKind::InvalidInput, "a folder, not a file"));
    };
    let dir = dir_beneath(root, folders)?;
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed());
    }
    let file = dir.open_with(file_name, &options)?.into_std();
    if !file.metadata()?.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a plain file"));
    }
    Ok(file)
}

/// The names of the relative path `inside`, which must hold nothing but
/// plain names.
fn plain_names(inside: &Path) -> std::io::Result<Vec<&std::ffi::OsStr>> {
    inside
        .components()
        .map(|c| match c {
            Component::Normal(name) => Ok(name),
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a plain path",
            )),
        })
        .collect()
}

/// Opens the folder `names` in `root`, one name at a time without
/// following any symbolic link.
fn dir_beneath(root: &Path, names: &[&std::ffi::OsStr]) -> std::io::Result<cap_std::fs::Dir> {
    use cap_fs_ext::DirExt;
    let mut dir = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    for name in names {
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(dir)
}

/// Why writing, creating, deleting or moving a file failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileError {
    /// The user, or the path, is not allowed.
    Denied(String),
    /// Nothing is there.
    NotFound(String),
    /// The folder a file would go in does not exist.
    NoDir(String),
    /// A folder is where a file was expected, or a folder is not empty.
    IsDir(String),
    /// A file is where a folder was expected.
    Exists(String),
    /// The system refused.
    Io(String),
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (FileError::Denied(m)
        | FileError::NotFound(m)
        | FileError::NoDir(m)
        | FileError::IsDir(m)
        | FileError::Exists(m)
        | FileError::Io(m)) = self;
        f.write_str(m)
    }
}

impl std::error::Error for FileError {}

/// One file or folder, as [`Sandbox::entry`] and [`Sandbox::list`] give
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its name, without its folder; empty for a filesystem root.
    pub name: String,
    /// A folder.
    pub folder: bool,
    /// A plain file. An entry that is neither is a device, pipe or socket.
    pub file: bool,
    /// Reached through a symbolic link.
    pub link: bool,
    /// Its size in bytes.
    pub size: u64,
    /// When it was last changed, in nanoseconds since 1970-01-01 UTC, if
    /// the system knows.
    pub modified: Option<i128>,
}

impl Entry {
    fn new(name: String, metadata: &cap_std::fs::Metadata, link: bool) -> Self {
        let modified = metadata
            .modified()
            .ok()
            .map(cap_std::time::SystemTime::into_std);
        Entry::from_parts(
            name,
            metadata.is_dir(),
            metadata.is_file(),
            link,
            metadata.len(),
            modified,
        )
    }

    fn from_std(name: String, metadata: &std::fs::Metadata, link: bool) -> Self {
        let modified = metadata.modified().ok();
        Entry::from_parts(
            name,
            metadata.is_dir(),
            metadata.is_file(),
            link,
            metadata.len(),
            modified,
        )
    }

    fn from_parts(
        name: String,
        folder: bool,
        file: bool,
        link: bool,
        size: u64,
        modified: Option<std::time::SystemTime>,
    ) -> Self {
        let modified = modified.and_then(|t| match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => i128::try_from(d.as_nanos()).ok(),
            Err(e) => i128::try_from(e.duration().as_nanos()).ok().map(|n| -n),
        });
        Entry {
            name,
            folder,
            file,
            link,
            size,
            modified,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn host_patterns() {
        let p = |s: &str| HostPattern::parse(s).unwrap();
        assert!(p("Example.org").matches("example.ORG", 443));
        assert!(p("example.org").matches("example.org.", 80));
        assert!(!p("example.org").matches("www.example.org", 443));
        assert!(p("*.example.org").matches("www.example.org", 443));
        assert!(!p("*.example.org").matches("example.org", 443));
        assert!(!p("*.example.org").matches("badexample.org", 443));
        assert!(p("api.example.org:8443").matches("api.example.org", 8443));
        assert!(!p("api.example.org:8443").matches("api.example.org", 443));
        assert!(p("[::1]:8080").matches("[::1]", 8080));
        assert!(p("10.0.0.1").matches("10.0.0.1", 1));
        for bad in ["", "*", "*.", "a*b.org", "host:port", "host:99999", "a/b"] {
            assert!(HostPattern::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn query_urls() {
        use crate::access::{Grant, ServerPrivilege};
        let admin = crate::scram::ScramCredential::new("a long enough password", 4096).unwrap();
        let access = AccessControl::in_memory(admin);
        let cred = || crate::scram::ScramCredential::new("another long password", 4096).unwrap();
        access.create_user("u", &cred()).unwrap();
        access.create_user("v", &cred()).unwrap();
        access
            .grant_user(
                "u",
                Grant::Server {
                    privilege: ServerPrivilege::Network,
                },
            )
            .unwrap();
        let sandbox = Sandbox::new(
            &SandboxConfig {
                hosts: vec![
                    "*.example.org".into(),
                    "api.example.com".into(),
                    "http://intranet:8080".into(),
                    "HTTPS://docs.example.net/".into(),
                ],
                ..SandboxConfig::default()
            },
            &[],
        )
        .unwrap();
        let url = |u: &str| sandbox.url(&access, "u", u);
        let local: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        let public: std::net::IpAddr = "93.184.215.14".parse().unwrap();
        // A wildcard host: https, public addresses only.
        let w = url("https://www.example.org/a.xml").unwrap();
        assert!(!w.internal);
        assert!(w.check_address(public).is_ok());
        assert!(w.check_address(local).is_err());
        assert!(url("http://www.example.org/a.xml").is_err());
        // An exact host: internal addresses too, still https only.
        let e = url("https://api.example.com/x?q=1").unwrap();
        assert!(e.internal && e.check_address(local).is_ok());
        assert!(url("http://api.example.com/").is_err());
        assert!(url("https://docs.example.net/").is_ok());
        // http:// in the list opens plain http on that host and port.
        assert!(!url("http://intranet:8080/a").unwrap().url.secure);
        assert!(url("http://intranet/a").is_err());
        assert!(url("https://intranet:8080/a").is_ok());
        // Not listed, other schemes, user names, and no grant.
        for bad in [
            "https://evil.org/",
            "ftp://api.example.com/",
            "https://me@api.example.com/",
            "file:///etc/passwd",
        ] {
            assert!(url(bad).is_err(), "{bad}");
        }
        assert!(
            sandbox
                .url(&access, "v", "https://api.example.com/")
                .is_err()
        );
        // Plain http with a wildcard is refused when the server starts.
        for bad in ["http://*.example.org", "http://*.example.org:80"] {
            assert!(OpenHost::parse(bad).is_err(), "{bad}");
        }
    }

    /// Files open below the folder; links anywhere on the way, which the
    /// check resolved away and so were put there since, fail the open.
    #[test]
    fn opens_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("open");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.txt"), "a").unwrap();
        let read = |rel: &str| {
            open_beneath(&root, Path::new(rel)).map(|mut f| {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut f, &mut s).unwrap();
                s
            })
        };
        assert_eq!(read("sub/a.txt").unwrap(), "a");
        assert!(read("sub").is_err(), "a folder");
        assert!(read("sub/../sub/a.txt").is_err(), "not a plain path");
        assert!(read("missing.txt").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            std::fs::write(dir.path().join("secret.txt"), "s").unwrap();
            symlink(dir.path().join("secret.txt"), root.join("link.txt")).unwrap();
            symlink(root.join("sub/a.txt"), root.join("inner.txt")).unwrap();
            symlink(dir.path(), root.join("door")).unwrap();
            symlink(root.join("sub"), root.join("sublink")).unwrap();
            for rel in ["link.txt", "inner.txt", "door/secret.txt", "sublink/a.txt"] {
                assert!(read(rel).is_err(), "{rel}");
            }
            // A pipe is refused without waiting for a writer.
            let fifo = root.join("fifo");
            // `mkfifo` the program: rustix has no `mkfifoat` on macOS.
            let made = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap();
            assert!(made.success());
            assert!(read("fifo").is_err());
        }
    }
}
