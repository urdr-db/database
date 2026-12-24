//! Users, roles and grants, and the permission check (P1-21).
//!
//! Users log in; roles carry grants; a user has the grants of all their
//! roles (decision 46), plus any grants of their own, such as `manage` on
//! a database they created (decision 49). A grant gives one privilege on
//! one scope:
//!
//! | Scope | Privileges |
//! | --- | --- |
//! | the server | `create-database`, `manage-users`, `files`, `network`, `processes` |
//! | a database | `read`, `write`, `manage` |
//! | a collection | `read`, `write`, `manage` |
//!
//! `manage` includes `write`, which includes `read`. A grant on a database
//! covers all its collections; a grant on a collection covers its
//! sub-collections and documents. The built-in `admin` user has the
//! built-in `admin` role, which allows everything; neither can be removed,
//! so the server can never lock itself out.
//!
//! [`AccessControl`] keeps the state in memory and in one file, rewritten
//! through a temporary file and a rename so a crash never leaves it half
//! written (decision 47). The engine asks [`AccessControl::check`] before
//! every read or write of data (architecture invariant 14).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard};

use serde::{Deserialize, Serialize};

use crate::scram::{LoginCredential, ScramCredential, Shape};
use crate::users::ADMIN_USER;

/// Name of the built-in role that allows everything.
pub const ADMIN_ROLE: &str = "admin";

/// Longest user or role name, in bytes.
pub const MAX_NAME: usize = 64;

/// A privilege on a database or collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Privilege {
    /// Fetch documents and query them.
    Read,
    /// Also store and delete documents.
    Write,
    /// Also create and drop collections (and, on a database, drop it).
    Manage,
}

/// A privilege on the server as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServerPrivilege {
    /// Create databases.
    CreateDatabase,
    /// Create, change and drop users and roles, and grant and revoke.
    ManageUsers,
    /// Let queries read and write files, within the folders the server
    /// allows (see [`crate::sandbox`]).
    Files,
    /// Let queries open network connections, to the hosts the server
    /// allows.
    Network,
    /// Let queries run programs, from those the server allows.
    Processes,
}

impl ServerPrivilege {
    /// The name used in grants and messages, such as `create-database`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ServerPrivilege::CreateDatabase => "create-database",
            ServerPrivilege::ManageUsers => "manage-users",
            ServerPrivilege::Files => "files",
            ServerPrivilege::Network => "network",
            ServerPrivilege::Processes => "processes",
        }
    }
}

/// What a grant gives.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "kebab-case")]
pub enum Grant {
    /// A server-wide privilege.
    Server {
        /// The privilege.
        privilege: ServerPrivilege,
    },
    /// A privilege on a whole database.
    Database {
        /// The database.
        database: String,
        /// The privilege.
        privilege: Privilege,
    },
    /// A privilege on a collection and everything under it.
    Collection {
        /// The database.
        database: String,
        /// The collection path, such as `haller` or `haller/1750`.
        collection: String,
        /// The privilege.
        privilege: Privilege,
    },
}

impl fmt::Display for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = |p: &Privilege| match p {
            Privilege::Read => "read",
            Privilege::Write => "write",
            Privilege::Manage => "manage",
        };
        match self {
            Grant::Server { privilege } => write!(f, "{} on the server", privilege.name()),
            Grant::Database {
                database,
                privilege,
            } => write!(f, "{} on database {database}", p(privilege)),
            Grant::Collection {
                database,
                collection,
                privilege,
            } => write!(f, "{} on collection {database}/{collection}", p(privilege)),
        }
    }
}

/// Something a user wants to do, as the engine asks about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action<'a> {
    /// Create a database.
    CreateDatabase,
    /// Drop a database.
    DropDatabase(&'a str),
    /// Create or drop the collection `path` in `database`.
    ManageCollection {
        /// The database.
        database: &'a str,
        /// The collection.
        path: &'a str,
    },
    /// Store or delete a document in collection `collection`.
    Write {
        /// The database.
        database: &'a str,
        /// The collection holding the document.
        collection: &'a str,
    },
    /// Fetch or query a document in collection `collection`.
    Read {
        /// The database.
        database: &'a str,
        /// The collection holding the document.
        collection: &'a str,
    },
    /// Manage users, roles and grants.
    ManageUsers,
    /// Leave the database from a query: files, network or processes
    /// (architecture invariant 15). The sandbox also checks what exactly.
    Capability(ServerPrivilege),
}

impl fmt::Display for Action<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::CreateDatabase => f.write_str("create databases"),
            Action::DropDatabase(d) => write!(f, "drop database {d}"),
            Action::ManageCollection { database, path } => {
                write!(f, "create or drop collection {database}/{path}")
            }
            Action::Write {
                database,
                collection,
            } => write!(f, "write to {database}/{collection}"),
            Action::Read {
                database,
                collection,
            } => write!(f, "read {database}/{collection}"),
            Action::ManageUsers => f.write_str("manage users and roles"),
            Action::Capability(ServerPrivilege::Files) => f.write_str("use files"),
            Action::Capability(ServerPrivilege::Network) => f.write_str("use the network"),
            Action::Capability(ServerPrivilege::Processes) => f.write_str("run programs"),
            Action::Capability(p) => write!(f, "use {}", p.name()),
        }
    }
}

/// Whether `grant` allows `action`.
fn allows(grant: &Grant, action: &Action<'_>) -> bool {
    let (database, collection, needed) = match *action {
        Action::CreateDatabase => {
            return matches!(
                grant,
                Grant::Server {
                    privilege: ServerPrivilege::CreateDatabase
                }
            );
        }
        Action::ManageUsers => {
            return matches!(
                grant,
                Grant::Server {
                    privilege: ServerPrivilege::ManageUsers
                }
            );
        }
        Action::Capability(needed) => {
            return matches!(grant, Grant::Server { privilege } if *privilege == needed);
        }
        Action::DropDatabase(d) => (d, None, Privilege::Manage),
        Action::ManageCollection { database, path } => (database, Some(path), Privilege::Manage),
        Action::Write {
            database,
            collection,
        } => (database, Some(collection), Privilege::Write),
        Action::Read {
            database,
            collection,
        } => (database, Some(collection), Privilege::Read),
    };
    match grant {
        Grant::Server { .. } => false,
        Grant::Database {
            database: d,
            privilege,
        } => d == database && *privilege >= needed,
        Grant::Collection {
            database: d,
            collection: c,
            privilege,
        } => {
            d == database && *privilege >= needed && collection.is_some_and(|path| covers(c, path))
        }
    }
}

/// Whether collection `granted` is `path` or one of its ancestors.
fn covers(granted: &str, path: &str) -> bool {
    path == granted
        || path
            .strip_prefix(granted)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether holding `held` gives at least what `wanted` gives: the same
/// server privilege, or the same or a higher privilege on the same
/// database, or on a collection that contains the wanted one.
fn implies(held: &Grant, wanted: &Grant) -> bool {
    match (held, wanted) {
        (Grant::Server { privilege: a }, Grant::Server { privilege: b }) => a == b,
        (
            Grant::Database {
                database: d,
                privilege: p,
            },
            Grant::Database {
                database: wd,
                privilege: wp,
            }
            | Grant::Collection {
                database: wd,
                privilege: wp,
                ..
            },
        ) => d == wd && p >= wp,
        (
            Grant::Collection {
                database: d,
                collection: c,
                privilege: p,
            },
            Grant::Collection {
                database: wd,
                collection: wc,
                privilege: wp,
            },
        ) => d == wd && p >= wp && covers(c, wc),
        _ => false,
    }
}

/// Whether the grants in `held` imply every grant in `wanted`.
fn covers_all<'a>(held: &[&Grant], wanted: impl IntoIterator<Item = &'a Grant>) -> bool {
    wanted
        .into_iter()
        .all(|w| held.iter().any(|h| implies(h, w)))
}

/// What a user holds: everything (the administrators), or a list of
/// grants from their roles and their own.
enum Held<'s> {
    Everything,
    Grants(Vec<&'s Grant>),
}

impl<'s> Held<'s> {
    fn of(state: &'s State, user: &str) -> Self {
        if user == ADMIN_USER {
            return Held::Everything;
        }
        let Some(entry) = state.users.get(user) else {
            return Held::Grants(Vec::new());
        };
        if entry.roles.contains(ADMIN_ROLE) {
            return Held::Everything;
        }
        let mut grants: Vec<&Grant> = entry.grants.iter().collect();
        for role in &entry.roles {
            grants.extend(state.roles.get(role).into_iter().flatten());
        }
        Held::Grants(grants)
    }
}

/// Why a security operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessError {
    /// The user may not do this.
    Denied(String),
    /// No such user or role.
    NotFound(String),
    /// A user or role of that name exists.
    Exists(String),
    /// A name that is empty, too long or holds forbidden characters, or an
    /// attempt to change the built-in administrator.
    Invalid(String),
    /// Reading or writing the security file failed.
    Storage(String),
}

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AccessError::Denied(m) | AccessError::Invalid(m) | AccessError::Storage(m) => {
                f.write_str(m)
            }
            AccessError::NotFound(what) => write!(f, "{what} not found"),
            AccessError::Exists(what) => write!(f, "{what} already exists"),
        }
    }
}

impl std::error::Error for AccessError {}

/// A user account other than the built-in administrator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct UserEntry {
    /// The SCRAM credential, in the form `ScramCredential` prints.
    credential: String,
    roles: BTreeSet<String>,
    /// Grants of this user alone: what the user got by creating a
    /// database (decision 49).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    grants: BTreeSet<Grant>,
}

/// Everything the security file holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    version: u32,
    users: BTreeMap<String, UserEntry>,
    roles: BTreeMap<String, BTreeSet<Grant>>,
    /// What the credentials of the users look like, which fake ones for
    /// unknown users copy ([`State::note_shapes`]).
    #[serde(skip)]
    shapes: BTreeSet<Shape>,
}

impl State {
    /// Sets `shapes` from the users and the administrator.
    fn note_shapes(&mut self, admin: &ScramCredential) {
        let users = self.users.values();
        self.shapes = users
            .filter_map(|u| ScramCredential::parse(&u.credential).ok())
            .map(|c| c.shape())
            .chain([admin.shape()])
            .collect();
    }
}

const FORMAT_VERSION: u32 = 1;

/// A user, as [`AccessControl::users`] lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserInfo {
    /// The user name.
    pub name: String,
    /// The user's roles.
    pub roles: Vec<String>,
    /// Grants of this user alone, outside any role.
    pub grants: Vec<Grant>,
}

/// Users, roles and grants, shared by the server's login and the engine's
/// permission checks.
#[derive(Debug)]
pub struct AccessControl {
    admin: ScramCredential,
    state: RwLock<State>,
    /// The file the state is saved to; `None` keeps it in memory only.
    file: Option<PathBuf>,
}

fn check_name(what: &str, name: &str) -> Result<(), AccessError> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '@'));
    if ok {
        Ok(())
    } else {
        Err(AccessError::Invalid(format!(
            "invalid {what} name {name:?}: use letters, digits, '_', '-', '.' and '@', at most {MAX_NAME} bytes"
        )))
    }
}

impl AccessControl {
    /// Only the administrator, kept in memory. For embedding and tests.
    pub fn in_memory(admin: ScramCredential) -> Self {
        let mut state = State {
            version: FORMAT_VERSION,
            ..State::default()
        };
        state.note_shapes(&admin);
        Self {
            admin,
            state: RwLock::new(state),
            file: None,
        }
    }

    /// Loads the state from `file`, or starts empty if it does not exist.
    /// Changes are saved to it.
    pub fn open(admin: ScramCredential, file: &Path) -> Result<Self, AccessError> {
        let mut state = match fs::read(file) {
            Ok(bytes) => {
                let state: State = serde_json::from_slice(&bytes).map_err(|e| {
                    AccessError::Storage(format!("{} is damaged: {e}", file.display()))
                })?;
                if state.version != FORMAT_VERSION {
                    return Err(AccessError::Storage(format!(
                        "{} has format version {}, this build reads {FORMAT_VERSION}",
                        file.display(),
                        state.version
                    )));
                }
                state
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State {
                version: FORMAT_VERSION,
                ..State::default()
            },
            Err(e) => {
                return Err(AccessError::Storage(format!(
                    "cannot read {}: {e}",
                    file.display()
                )));
            }
        };
        state.note_shapes(&admin);
        Ok(Self {
            admin,
            state: RwLock::new(state),
            file: Some(file.to_path_buf()),
        })
    }

    fn read(&self) -> RwLockReadGuard<'_, State> {
        // A poisoned lock only means another thread panicked holding it;
        // every change below builds a new state before swapping it in.
        self.state.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Applies `change` to a copy of the state, saves the copy, and only
    /// then makes it current, so memory and file never disagree.
    fn change(
        &self,
        change: impl FnOnce(&mut State) -> Result<(), AccessError>,
    ) -> Result<(), AccessError> {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        change(&mut next)?;
        next.note_shapes(&self.admin);
        if let Some(file) = &self.file {
            save(file, &next)?;
        }
        *guard = next;
        Ok(())
    }

    /// The credential `user` logs in with, if the user exists.
    pub fn credential(&self, user: &str) -> Option<ScramCredential> {
        if user == ADMIN_USER {
            return Some(self.admin.clone());
        }
        let state = self.read();
        let entry = state.users.get(user)?;
        ScramCredential::parse(&entry.credential).ok()
    }

    /// What a login as `user` is checked against. If there is no such user
    /// it is a fake credential that never matches and looks like those of
    /// real users, so the login does not tell which names exist. `key` is a
    /// server secret that keeps it the same for a name.
    pub fn login_credential(&self, user: &str, key: &[u8]) -> LoginCredential {
        match self.credential(user) {
            Some(c) => LoginCredential::known(c),
            None => LoginCredential::unknown(key, user, &self.read().shapes),
        }
    }

    /// Whether `user` may do `action`.
    pub fn allowed(&self, user: &str, action: &Action<'_>) -> bool {
        if user == ADMIN_USER {
            return true;
        }
        let state = self.read();
        let Some(entry) = state.users.get(user) else {
            return false;
        };
        entry.grants.iter().any(|g| allows(g, action))
            || entry.roles.iter().any(|role| {
                role == ADMIN_ROLE
                    || state
                        .roles
                        .get(role)
                        .is_some_and(|grants| grants.iter().any(|g| allows(g, action)))
            })
    }

    /// `Ok` if `user` may do `action`, else [`AccessError::Denied`].
    pub fn check(&self, user: &str, action: &Action<'_>) -> Result<(), AccessError> {
        if self.allowed(user, action) {
            Ok(())
        } else {
            Err(AccessError::Denied(format!("user {user} may not {action}")))
        }
    }

    /// Whether `user` is an administrator: the built-in `admin` user or a
    /// holder of the `admin` role. Some actions are theirs alone, because
    /// no grant can be checked for them: restoring a backup gives its data
    /// to whoever restores it (decision `database-backup`).
    pub fn is_admin(&self, user: &str) -> bool {
        let state = self.read();
        matches!(Held::of(&state, user), Held::Everything)
    }

    /// Whether `actor` holds `grant`: has it, or something that includes
    /// it, through a role or as a grant of their own. The administrators
    /// hold everything.
    ///
    /// A user who manages users may only hand out grants they hold, so
    /// `manage-users` cannot be turned into more privileges than the
    /// manager has (decision 76).
    pub fn holds(&self, actor: &str, grant: &Grant) -> bool {
        let state = self.read();
        match Held::of(&state, actor) {
            Held::Everything => true,
            Held::Grants(held) => held.iter().any(|h| implies(h, grant)),
        }
    }

    /// Whether `actor` holds every privilege `user` has, so that acting
    /// as `user` (after changing their password, say) would give `actor`
    /// nothing new. Only administrators hold an administrator's privileges.
    /// An unknown `user` has none.
    pub fn holds_all_of_user(&self, actor: &str, user: &str) -> bool {
        let state = self.read();
        match (Held::of(&state, actor), Held::of(&state, user)) {
            (Held::Everything, _) => true,
            (Held::Grants(_), Held::Everything) => false,
            (Held::Grants(mine), Held::Grants(theirs)) => covers_all(&mine, theirs.iter().copied()),
        }
    }

    /// The users who may write to collection `collection` of `database`
    /// but lack some privilege `user` has, by name. Code stored there runs
    /// with the privileges of whoever runs it, so each of them could act
    /// as `user` with more than their own privileges by changing it: a
    /// library module is loaded for `user` only if this is empty (decision
    /// `module-imports`, the rule of decision 76 applied to code). The
    /// administrators hold everything and are never listed; nor is `user`.
    pub fn writers_lacking(&self, user: &str, database: &str, collection: &str) -> Vec<String> {
        let state = self.read();
        let caller = Held::of(&state, user);
        let write = Action::Write {
            database,
            collection,
        };
        state
            .users
            .keys()
            .filter(|w| w.as_str() != user)
            .filter(|w| match Held::of(&state, w) {
                Held::Everything => false,
                Held::Grants(theirs) => {
                    theirs.iter().any(|g| allows(g, &write))
                        && match &caller {
                            Held::Everything => true,
                            Held::Grants(mine) => !covers_all(&theirs, mine.iter().copied()),
                        }
                }
            })
            .cloned()
            .collect()
    }

    /// Whether `actor` holds every grant of `role`; only administrators
    /// hold the `admin` role's. An unknown role has no grants.
    pub fn holds_all_of_role(&self, actor: &str, role: &str) -> bool {
        let state = self.read();
        match Held::of(&state, actor) {
            Held::Everything => true,
            Held::Grants(_) if role == ADMIN_ROLE => false,
            Held::Grants(mine) => state
                .roles
                .get(role)
                .is_none_or(|grants| covers_all(&mine, grants)),
        }
    }

    /// Every user, by name, the administrator included.
    pub fn users(&self) -> Vec<UserInfo> {
        let state = self.read();
        let mut out = vec![UserInfo {
            name: ADMIN_USER.into(),
            roles: vec![ADMIN_ROLE.into()],
            grants: Vec::new(),
        }];
        out.extend(state.users.iter().map(|(name, u)| UserInfo {
            name: name.clone(),
            roles: u.roles.iter().cloned().collect(),
            grants: u.grants.iter().cloned().collect(),
        }));
        out
    }

    /// Every role with its grants, the built-in `admin` role excluded.
    pub fn roles(&self) -> Vec<(String, Vec<Grant>)> {
        self.read()
            .roles
            .iter()
            .map(|(name, grants)| (name.clone(), grants.iter().cloned().collect()))
            .collect()
    }

    /// Creates a user with no roles.
    pub fn create_user(&self, name: &str, credential: &ScramCredential) -> Result<(), AccessError> {
        check_name("user", name)?;
        if name == ADMIN_USER {
            return Err(AccessError::Exists(format!("user {name}")));
        }
        self.change(|s| {
            if s.users.contains_key(name) {
                return Err(AccessError::Exists(format!("user {name}")));
            }
            s.users.insert(
                name.to_owned(),
                UserEntry {
                    credential: credential.to_string(),
                    roles: BTreeSet::new(),
                    grants: BTreeSet::new(),
                },
            );
            Ok(())
        })
    }

    /// Changes a user's password.
    pub fn set_credential(
        &self,
        name: &str,
        credential: &ScramCredential,
    ) -> Result<(), AccessError> {
        if name == ADMIN_USER {
            return Err(AccessError::Invalid(
                "the administrator's password is set with `urdr init`".into(),
            ));
        }
        self.change(|s| {
            let u = s
                .users
                .get_mut(name)
                .ok_or_else(|| AccessError::NotFound(format!("user {name}")))?;
            u.credential = credential.to_string();
            Ok(())
        })
    }

    /// Drops a user.
    pub fn drop_user(&self, name: &str) -> Result<(), AccessError> {
        if name == ADMIN_USER {
            return Err(AccessError::Invalid(
                "the built-in administrator cannot be dropped".into(),
            ));
        }
        self.change(|s| {
            s.users
                .remove(name)
                .map(drop)
                .ok_or_else(|| AccessError::NotFound(format!("user {name}")))
        })
    }

    /// Creates a role with no grants.
    pub fn create_role(&self, name: &str) -> Result<(), AccessError> {
        check_name("role", name)?;
        if name == ADMIN_ROLE {
            return Err(AccessError::Exists(format!("role {name}")));
        }
        self.change(|s| {
            if s.roles.contains_key(name) {
                return Err(AccessError::Exists(format!("role {name}")));
            }
            s.roles.insert(name.to_owned(), BTreeSet::new());
            Ok(())
        })
    }

    /// Drops a role and takes it from every user.
    pub fn drop_role(&self, name: &str) -> Result<(), AccessError> {
        if name == ADMIN_ROLE {
            return Err(AccessError::Invalid(
                "the built-in admin role cannot be dropped".into(),
            ));
        }
        self.change(|s| {
            s.roles
                .remove(name)
                .ok_or_else(|| AccessError::NotFound(format!("role {name}")))?;
            for u in s.users.values_mut() {
                u.roles.remove(name);
            }
            Ok(())
        })
    }

    /// Gives `user` the role `role`.
    pub fn add_role(&self, user: &str, role: &str) -> Result<(), AccessError> {
        if user == ADMIN_USER {
            return Err(AccessError::Invalid(
                "the built-in administrator already has every privilege".into(),
            ));
        }
        self.change(|s| {
            if role != ADMIN_ROLE && !s.roles.contains_key(role) {
                return Err(AccessError::NotFound(format!("role {role}")));
            }
            let u = s
                .users
                .get_mut(user)
                .ok_or_else(|| AccessError::NotFound(format!("user {user}")))?;
            u.roles.insert(role.to_owned());
            Ok(())
        })
    }

    /// Takes the role `role` from `user`.
    pub fn remove_role(&self, user: &str, role: &str) -> Result<(), AccessError> {
        self.change(|s| {
            let u = s
                .users
                .get_mut(user)
                .ok_or_else(|| AccessError::NotFound(format!("user {user}")))?;
            if u.roles.remove(role) {
                Ok(())
            } else {
                Err(AccessError::NotFound(format!("role {role} of user {user}")))
            }
        })
    }

    /// Adds a grant to a role. Granting what the role has is not an error.
    pub fn grant(&self, role: &str, grant: Grant) -> Result<(), AccessError> {
        if role == ADMIN_ROLE {
            return Err(AccessError::Invalid(
                "the built-in admin role already has every privilege".into(),
            ));
        }
        self.change(|s| {
            s.roles
                .get_mut(role)
                .ok_or_else(|| AccessError::NotFound(format!("role {role}")))?
                .insert(grant);
            Ok(())
        })
    }

    /// Removes a grant from a role. Revoking what the role does not have
    /// is not an error.
    pub fn revoke(&self, role: &str, grant: &Grant) -> Result<(), AccessError> {
        self.change(|s| {
            s.roles
                .get_mut(role)
                .ok_or_else(|| AccessError::NotFound(format!("role {role}")))?
                .remove(grant);
            Ok(())
        })
    }

    /// Gives `user` a grant of their own, outside any role. The engine
    /// uses this to give the creator of a database `manage` on it
    /// (decision 49). Giving what the user has is not an error.
    pub fn grant_user(&self, user: &str, grant: Grant) -> Result<(), AccessError> {
        if user == ADMIN_USER {
            return Err(AccessError::Invalid(
                "the built-in admin user already has every privilege".into(),
            ));
        }
        self.change(|s| {
            s.users
                .get_mut(user)
                .ok_or_else(|| AccessError::NotFound(format!("user {user}")))?
                .grants
                .insert(grant);
            Ok(())
        })
    }

    /// Removes a grant of `user`'s own. Revoking what the user does not
    /// have is not an error.
    pub fn revoke_user(&self, user: &str, grant: &Grant) -> Result<(), AccessError> {
        self.change(|s| {
            s.users
                .get_mut(user)
                .ok_or_else(|| AccessError::NotFound(format!("user {user}")))?
                .grants
                .remove(grant);
            Ok(())
        })
    }

    /// Removes every grant on `database`, or on collection `collection` of
    /// it and everything under it. The engine calls this before it drops
    /// them, so a name used again later does not inherit old grants, and a
    /// crash between the two steps leaves access tighter, not looser.
    pub fn forget(&self, database: &str, collection: Option<&str>) -> Result<(), AccessError> {
        let matches = |g: &Grant| match (g, collection) {
            (Grant::Server { .. }, _) => false,
            (Grant::Database { database: d, .. }, None) => d == database,
            (Grant::Database { .. }, Some(_)) => false,
            (Grant::Collection { database: d, .. }, None) => d == database,
            (
                Grant::Collection {
                    database: d,
                    collection: c,
                    ..
                },
                Some(path),
            ) => d == database && covers(path, c),
        };
        let any = {
            let s = self.read();
            s.roles.values().flatten().any(matches)
                || s.users.values().flat_map(|u| &u.grants).any(matches)
        };
        if !any {
            return Ok(());
        }
        self.change(|s| {
            for grants in s.roles.values_mut() {
                grants.retain(|g| !matches(g));
            }
            for user in s.users.values_mut() {
                user.grants.retain(|g| !matches(g));
            }
            Ok(())
        })
    }
}

/// Writes `state` to `file` through a temporary file in the same
/// directory, synced, then renamed over the old one.
fn save(file: &Path, state: &State) -> Result<(), AccessError> {
    let err = |what: &str, e: std::io::Error| {
        AccessError::Storage(format!("cannot {what} {}: {e}", file.display()))
    };
    let json = serde_json::to_vec_pretty(state)
        .map_err(|e| AccessError::Storage(format!("cannot encode the security file: {e}")))?;
    let temp = file.with_extension("tmp");
    // A leftover temporary file would keep its old mode; start afresh.
    let _ = fs::remove_file(&temp);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut f = options.open(&temp).map_err(|e| err("write", e))?;
    f.write_all(&json).map_err(|e| err("write", e))?;
    f.sync_all().map_err(|e| err("sync", e))?;
    drop(f);
    fs::rename(&temp, file).map_err(|e| err("replace", e))?;
    // On Unix the rename is durable only once the directory is synced.
    #[cfg(unix)]
    {
        let dir = match file.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        fs::File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| err("sync the directory of", e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn cred(p: &str) -> ScramCredential {
        ScramCredential::new(p, 4096).unwrap()
    }

    fn db(privilege: Privilege) -> Grant {
        Grant::Database {
            database: "dict".into(),
            privilege,
        }
    }

    fn coll(c: &str, privilege: Privilege) -> Grant {
        Grant::Collection {
            database: "dict".into(),
            collection: c.into(),
            privilege,
        }
    }

    const READ_HALLER: Action<'static> = Action::Read {
        database: "dict",
        collection: "haller",
    };

    /// Users whose credentials were made with other numbers do not stand out
    /// from names nobody has.
    #[test]
    fn unknown_users_look_like_the_users_there_are() {
        use crate::scram::{ChannelBinding, SCRAM_SHA_256, ScramServer};
        use std::collections::BTreeMap;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("access.json");
        // The iteration count and the salt's length in the first answer.
        let shown = |a: &AccessControl, user: &str| {
            let first = format!("n,,n={user},r=abc");
            let (_, answer) = ScramServer::start(
                SCRAM_SHA_256,
                first.as_bytes(),
                &ChannelBinding::None,
                false,
                |u| a.login_credential(u, b"k"),
            )
            .unwrap();
            let answer = String::from_utf8(answer).unwrap();
            let fields: BTreeMap<_, _> = answer
                .split(',')
                .filter_map(|f| f.split_once('='))
                .collect();
            (fields["i"].to_owned(), fields["s"].len())
        };
        let unknown = |a: &AccessControl| -> BTreeSet<_> {
            (0..100).map(|i| shown(a, &format!("nobody{i}"))).collect()
        };

        let a = AccessControl::open(cred("admin"), &file).unwrap();
        let usual = shown(&a, ADMIN_USER);
        assert_eq!(unknown(&a), BTreeSet::from([usual.clone()]));

        let strong = ScramCredential::from_parts(50_000, &[1; 40], &[2; 32], &[3; 32]).unwrap();
        a.create_user("eva", &strong).unwrap();
        let both = BTreeSet::from([usual.clone(), shown(&a, "eva")]);
        assert_eq!(both.len(), 2);
        assert_eq!(unknown(&a), both);
        let again = AccessControl::open(cred("admin"), &file).unwrap();
        assert_eq!(unknown(&again), both);

        a.drop_user("eva").unwrap();
        assert_eq!(unknown(&a), BTreeSet::from([usual]));
    }

    #[test]
    fn grants_cover_what_they_should() {
        let read_sub = Action::Read {
            database: "dict",
            collection: "haller/1750",
        };
        let write_haller = Action::Write {
            database: "dict",
            collection: "haller",
        };
        assert!(allows(&db(Privilege::Read), &READ_HALLER));
        assert!(!allows(&db(Privilege::Read), &write_haller));
        assert!(allows(&db(Privilege::Manage), &write_haller));
        assert!(allows(&coll("haller", Privilege::Read), &read_sub));
        assert!(!allows(&coll("haller/1750", Privilege::Read), &READ_HALLER));
        assert!(!allows(&coll("hall", Privilege::Read), &READ_HALLER));
        assert!(!allows(
            &coll("haller", Privilege::Manage),
            &Action::DropDatabase("dict")
        ));
        assert!(allows(
            &db(Privilege::Manage),
            &Action::DropDatabase("dict")
        ));
        assert!(!allows(
            &db(Privilege::Manage),
            &Action::DropDatabase("other")
        ));
        assert!(!allows(&db(Privilege::Manage), &Action::CreateDatabase));
        let create = Grant::Server {
            privilege: ServerPrivilege::CreateDatabase,
        };
        assert!(allows(&create, &Action::CreateDatabase));
        assert!(!allows(&create, &Action::ManageUsers));
    }

    #[test]
    fn users_have_their_roles_grants() {
        let ac = AccessControl::in_memory(cred("adminpass"));
        ac.create_user("ed", &cred("edpass12")).unwrap();
        assert!(!ac.allowed("ed", &READ_HALLER));
        ac.create_role("reader").unwrap();
        ac.grant("reader", db(Privilege::Read)).unwrap();
        ac.add_role("ed", "reader").unwrap();
        assert!(ac.allowed("ed", &READ_HALLER));
        assert!(ac.allowed("admin", &Action::ManageUsers));
        assert!(!ac.allowed("nobody", &READ_HALLER));
        ac.revoke("reader", &db(Privilege::Read)).unwrap();
        assert!(!ac.allowed("ed", &READ_HALLER));
        ac.add_role("ed", ADMIN_ROLE).unwrap();
        assert!(ac.allowed("ed", &Action::ManageUsers));
        ac.drop_role("reader").unwrap();
        assert_eq!(ac.users()[1].roles, [ADMIN_ROLE]);
        assert!(ac.check("ed", &READ_HALLER).is_ok());
    }

    #[test]
    fn the_administrator_cannot_be_locked_out() {
        let ac = AccessControl::in_memory(cred("adminpass"));
        assert!(matches!(
            ac.drop_user("admin"),
            Err(AccessError::Invalid(_))
        ));
        assert!(matches!(
            ac.drop_role("admin"),
            Err(AccessError::Invalid(_))
        ));
        assert!(matches!(
            ac.create_user("admin", &cred("x2345678")),
            Err(AccessError::Exists(_))
        ));
        assert!(matches!(
            ac.create_role("admin"),
            Err(AccessError::Exists(_))
        ));
        assert!(ac.credential("admin").is_some());
    }

    #[test]
    fn names_are_checked() {
        let ac = AccessControl::in_memory(cred("adminpass"));
        for bad in ["", "a b", "a/b", &"x".repeat(65)] {
            assert!(
                matches!(ac.create_role(bad), Err(AccessError::Invalid(_))),
                "{bad:?}"
            );
        }
        ac.create_user("jana.nova@example", &cred("x2345678"))
            .unwrap();
    }

    #[test]
    fn what_a_user_holds() {
        use Privilege::{Manage, Read, Write};
        let server = |privilege| Grant::Server { privilege };
        let ac = AccessControl::in_memory(cred("adminpass"));
        for u in ["u", "boss", "weak", "nobody"] {
            ac.create_user(u, &cred("password")).unwrap();
        }
        ac.create_role("r").unwrap();
        ac.grant("r", coll("haller", Write)).unwrap();
        ac.grant("r", server(ServerPrivilege::ManageUsers)).unwrap();
        ac.add_role("u", "r").unwrap();
        ac.grant_user("u", db(Read)).unwrap();
        ac.add_role("boss", ADMIN_ROLE).unwrap();
        ac.grant_user("weak", coll("haller/1750", Read)).unwrap();

        // Same or less of a grant, on the same thing or inside it.
        for g in [
            coll("haller", Write),
            coll("haller", Read),
            coll("haller/1750", Write),
            coll("other", Read),
            db(Read),
            server(ServerPrivilege::ManageUsers),
        ] {
            assert!(ac.holds("u", &g), "{g}");
        }
        for g in [
            coll("haller", Manage),
            coll("hallerx", Write),
            db(Write),
            Grant::Database {
                database: "other".into(),
                privilege: Read,
            },
            server(ServerPrivilege::Files),
            server(ServerPrivilege::CreateDatabase),
        ] {
            assert!(!ac.holds("u", &g), "{g}");
        }
        assert!(ac.holds(ADMIN_USER, &server(ServerPrivilege::Processes)));
        assert!(ac.holds("boss", &server(ServerPrivilege::Processes)));
        assert!(!ac.holds("unknown", &db(Read)));

        assert!(ac.holds_all_of_user("u", "weak"));
        assert!(ac.holds_all_of_user("u", "nobody"));
        assert!(ac.holds_all_of_user("u", "unknown"));
        assert!(!ac.holds_all_of_user("weak", "u"));
        assert!(!ac.holds_all_of_user("u", "boss"));
        assert!(!ac.holds_all_of_user("u", ADMIN_USER));
        assert!(ac.holds_all_of_user("boss", "u"));

        assert!(ac.holds_all_of_role("u", "r"));
        assert!(!ac.holds_all_of_role("weak", "r"));
        assert!(!ac.holds_all_of_role("u", ADMIN_ROLE));
        assert!(ac.holds_all_of_role("boss", ADMIN_ROLE));
    }

    #[test]
    fn forget_removes_grants_on_dropped_things() {
        let ac = AccessControl::in_memory(cred("adminpass"));
        ac.create_role("r").unwrap();
        for g in [
            db(Privilege::Read),
            coll("haller", Privilege::Write),
            coll("haller/1750", Privilege::Write),
            coll("hallerx", Privilege::Write),
        ] {
            ac.grant("r", g).unwrap();
        }
        ac.forget("dict", Some("haller")).unwrap();
        assert_eq!(
            ac.roles()[0].1,
            [db(Privilege::Read), coll("hallerx", Privilege::Write)]
        );
        ac.forget("dict", None).unwrap();
        assert!(ac.roles()[0].1.is_empty());
    }

    #[test]
    fn state_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("access.json");
        let ac = AccessControl::open(cred("adminpass"), &file).unwrap();
        ac.create_user("ed", &cred("edpass12")).unwrap();
        ac.create_role("editor").unwrap();
        ac.grant("editor", coll("haller", Privilege::Write))
            .unwrap();
        ac.add_role("ed", "editor").unwrap();
        drop(ac);
        let ac = AccessControl::open(cred("adminpass"), &file).unwrap();
        assert!(ac.allowed(
            "ed",
            &Action::Write {
                database: "dict",
                collection: "haller"
            }
        ));
        assert!(ac.credential("ed").is_some());
        assert!(!file.with_extension("tmp").exists());
        std::fs::write(&file, b"{").unwrap();
        assert!(matches!(
            AccessControl::open(cred("adminpass"), &file),
            Err(AccessError::Storage(_))
        ));
    }

    #[test]
    fn own_grants_are_saved_and_optional_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("access.json");
        // A file without per-user grants, as the first builds wrote it.
        let ed = cred("ed's password").to_string();
        fs::write(
            &file,
            format!(r#"{{"version":1,"users":{{"ed":{{"credential":"{ed}","roles":[]}}}},"roles":{{}}}}"#),
        )
        .unwrap();
        let ac = AccessControl::open(cred("adminpass"), &file).unwrap();
        let read = Action::Read {
            database: "dict",
            collection: "c",
        };
        assert!(!ac.allowed("ed", &read));
        ac.grant_user("ed", db(Privilege::Manage)).unwrap();
        assert!(ac.allowed("ed", &read));
        let ac = AccessControl::open(cred("adminpass"), &file).unwrap();
        assert!(ac.allowed("ed", &read));
        assert_eq!(ac.users()[1].grants, [db(Privilege::Manage)]);
        ac.forget("dict", None).unwrap();
        assert!(!ac.allowed("ed", &read));
        assert!(ac.grant_user(ADMIN_USER, db(Privilege::Read)).is_err());
    }

    #[test]
    fn code_is_safe_to_run_only_if_its_writers_hold_the_runners_privileges() {
        let ac = AccessControl::in_memory(cred("adminpass"));
        for u in ["dev", "alice", "boss", "everyone"] {
            ac.create_user(u, &cred("password1")).unwrap();
        }
        // dev writes the modules and reads all data; alice reads data
        // and the modules; boss is an administrator.
        ac.grant_user("dev", coll("modules", Privilege::Write))
            .unwrap();
        ac.grant_user("dev", coll("data", Privilege::Read)).unwrap();
        ac.grant_user("alice", coll("data", Privilege::Read))
            .unwrap();
        ac.grant_user("alice", coll("modules", Privilege::Read))
            .unwrap();
        ac.add_role("boss", ADMIN_ROLE).unwrap();
        let lacking = |u: &str, c: &str| ac.writers_lacking(u, "dict", c);

        // A developer's modules are fine for those with fewer privileges,
        // and for the developer.
        assert!(lacking("alice", "modules").is_empty());
        assert!(lacking("dev", "modules").is_empty());
        // Not for administrators, who hold what dev lacks.
        assert_eq!(lacking(ADMIN_USER, "modules"), ["dev"]);
        assert_eq!(lacking("boss", "modules"), ["dev"]);
        // A collection only administrators write is fine for everyone.
        assert!(lacking(ADMIN_USER, "apps").is_empty());
        assert!(lacking("alice", "apps").is_empty());
        // Privileges are compared one by one: alice reading what dev may
        // not read is enough.
        ac.grant_user("alice", coll("private", Privilege::Read))
            .unwrap();
        assert_eq!(lacking("alice", "modules"), ["dev"]);
        // A collection everyone may write holds code only for those with
        // no more than everyone's privileges; sub-collections count.
        ac.grant_user("everyone", coll("modules", Privilege::Write))
            .unwrap();
        assert_eq!(lacking("alice", "modules/sub"), ["dev", "everyone"]);
        assert!(lacking("everyone", "modules").is_empty());
        ac.grant_user("dev", coll("private", Privilege::Read))
            .unwrap();
        assert_eq!(lacking("alice", "modules"), ["everyone"]);
    }
}
