//! Users, roles and grants as the client sees them (spec/protocol §4b).

use std::fmt;

use urdr_protocol::v1;

use crate::ClientError;

/// A privilege.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Privilege {
    /// Fetch and query documents.
    Read,
    /// Also store and delete documents.
    Write,
    /// Also create and drop collections and drop the database.
    Manage,
    /// Create databases (server-wide).
    CreateDatabase,
    /// Manage users, roles and grants (server-wide).
    ManageUsers,
    /// Let queries use files in the folders the server opens (server-wide).
    Files,
    /// Let queries connect to the hosts the server opens (server-wide).
    Network,
    /// Let queries run the programs the server opens (server-wide).
    Processes,
}

impl Privilege {
    /// The privilege's name: `read`, `write`, `manage`, `create-database`,
    /// `manage-users`, `files`, `network` or `processes`.
    pub fn name(self) -> &'static str {
        match self {
            Privilege::Read => "read",
            Privilege::Write => "write",
            Privilege::Manage => "manage",
            Privilege::CreateDatabase => "create-database",
            Privilege::ManageUsers => "manage-users",
            Privilege::Files => "files",
            Privilege::Network => "network",
            Privilege::Processes => "processes",
        }
    }

    /// Parses [`Privilege::name`].
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "read" => Privilege::Read,
            "write" => Privilege::Write,
            "manage" => Privilege::Manage,
            "create-database" => Privilege::CreateDatabase,
            "manage-users" => Privilege::ManageUsers,
            "files" => Privilege::Files,
            "network" => Privilege::Network,
            "processes" => Privilege::Processes,
            _ => return None,
        })
    }

    fn to_wire(self) -> v1::Privilege {
        match self {
            Privilege::Read => v1::Privilege::Read,
            Privilege::Write => v1::Privilege::Write,
            Privilege::Manage => v1::Privilege::Manage,
            Privilege::CreateDatabase => v1::Privilege::CreateDatabase,
            Privilege::ManageUsers => v1::Privilege::ManageUsers,
            Privilege::Files => v1::Privilege::Files,
            Privilege::Network => v1::Privilege::Network,
            Privilege::Processes => v1::Privilege::Processes,
        }
    }
}

/// One privilege on the server (`database` empty), a database, or a
/// collection of it (`collection` set).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Grant {
    /// What it allows.
    pub privilege: Privilege,
    /// The database; empty for server privileges.
    pub database: String,
    /// The collection path; empty for the whole database.
    pub collection: String,
}

impl Grant {
    /// A server-wide privilege.
    pub fn server(privilege: Privilege) -> Self {
        Self {
            privilege,
            database: String::new(),
            collection: String::new(),
        }
    }

    /// A privilege on a database.
    pub fn database(privilege: Privilege, database: &str) -> Self {
        Self {
            privilege,
            database: database.into(),
            collection: String::new(),
        }
    }

    /// A privilege on a collection and everything under it.
    pub fn collection(privilege: Privilege, database: &str, collection: &str) -> Self {
        Self {
            privilege,
            database: database.into(),
            collection: collection.into(),
        }
    }

    pub(crate) fn to_wire(&self) -> v1::PermissionGrant {
        v1::PermissionGrant {
            privilege: self.privilege.to_wire().into(),
            database: self.database.clone(),
            collection: self.collection.clone(),
        }
    }

    pub(crate) fn from_wire(g: v1::PermissionGrant) -> Result<Self, ClientError> {
        let privilege = match v1::Privilege::try_from(g.privilege) {
            Ok(v1::Privilege::Read) => Privilege::Read,
            Ok(v1::Privilege::Write) => Privilege::Write,
            Ok(v1::Privilege::Manage) => Privilege::Manage,
            Ok(v1::Privilege::CreateDatabase) => Privilege::CreateDatabase,
            Ok(v1::Privilege::ManageUsers) => Privilege::ManageUsers,
            Ok(v1::Privilege::Files) => Privilege::Files,
            Ok(v1::Privilege::Network) => Privilege::Network,
            Ok(v1::Privilege::Processes) => Privilege::Processes,
            _ => {
                return Err(ClientError::Protocol(format!(
                    "unknown privilege {}",
                    g.privilege
                )));
            }
        };
        Ok(Self {
            privilege,
            database: g.database,
            collection: g.collection,
        })
    }
}

impl fmt::Display for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = self.privilege.name();
        match (self.database.as_str(), self.collection.as_str()) {
            ("", _) => write!(f, "{p} on the server"),
            (d, "") => write!(f, "{p} on database {d}"),
            (d, c) => write!(f, "{p} on collection {d}/{c}"),
        }
    }
}

/// Who a grant goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    /// A role.
    Role(String),
    /// A user directly.
    User(String),
}

/// A user, as [`crate::Client::list_users`] returns them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserInfo {
    /// The name.
    pub name: String,
    /// The user's roles.
    pub roles: Vec<String>,
    /// Grants of the user's own.
    pub grants: Vec<Grant>,
}

impl UserInfo {
    pub(crate) fn from_wire(u: v1::UserInfo) -> Result<Self, ClientError> {
        Ok(Self {
            name: u.name,
            roles: u.roles,
            grants: u
                .grants
                .into_iter()
                .map(Grant::from_wire)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// A role, as [`crate::Client::list_roles`] returns them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleInfo {
    /// The name.
    pub name: String,
    /// Its grants.
    pub grants: Vec<Grant>,
}

impl RoleInfo {
    pub(crate) fn from_wire(r: v1::RoleInfo) -> Result<Self, ClientError> {
        Ok(Self {
            name: r.name,
            grants: r
                .grants
                .into_iter()
                .map(Grant::from_wire)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// The logged-in user's own privileges, as [`crate::Client::privileges`]
/// returns them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Privileges {
    /// The user.
    pub user: String,
    /// The user's roles, `admin` included. The `admin` role allows
    /// everything and lists no grants.
    pub roles: Vec<String>,
    /// Every grant that applies to the user: their own and their roles'.
    pub grants: Vec<Grant>,
}
