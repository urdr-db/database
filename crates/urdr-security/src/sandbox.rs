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
//! cannot point out of it. A link that changes between the check and the
//! use is the caller's to guard against, by opening the returned path
//! without following links where the platform allows.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::access::{AccessControl, AccessError, Action, ServerPrivilege};

/// What the administrator opens to queries. Empty lists allow nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SandboxConfig {
    /// Folders whose files and sub-folders queries may use. Each must
    /// exist.
    pub folders: Vec<PathBuf>,
    /// Hosts queries may connect to: `example.org`, `*.example.org` (any
    /// subdomain, not the domain itself), or either with `:PORT`. Names are
    /// compared without regard to case.
    pub hosts: Vec<String>,
    /// Programs queries may run, by path. Each must exist.
    pub programs: Vec<PathBuf>,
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

/// The allow-lists, resolved, and the folders that stay closed.
#[derive(Clone, Debug, Default)]
pub struct Sandbox {
    folders: Vec<PathBuf>,
    hosts: Vec<HostPattern>,
    programs: Vec<PathBuf>,
    protected: Vec<PathBuf>,
}

impl fmt::Display for Sandbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} folder(s), {} host pattern(s) and {} program(s) open to queries",
            self.folders.len(),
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
        let folders = config
            .folders
            .iter()
            .map(|p| resolve("allowed folder", p))
            .collect::<Result<Vec<_>, _>>()?;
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
            .map(|h| HostPattern::parse(h))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Sandbox {
            folders,
            hosts,
            programs,
            protected,
        })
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
        if self.hosts.iter().any(|h| h.matches(host, port)) {
            Ok(())
        } else {
            Err(AccessError::Denied(format!(
                "host {host} port {port} is not open to queries"
            )))
        }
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
}
