//! What the server needs from the engine.
//!
//! The server talks to the engine through [`Backend`] so the protocol layer
//! can be tested on its own. [`urdr_engine::Engine`] is the real
//! implementation.

use std::sync::Arc;

use urdr_engine::{
    BackupInfo, CancelToken, CompactReport, Engine, EngineError, FullTextSpec, Grant, QueryRequest,
    ScramCredential, SerializedItem, StoreMode, UserInfo,
};

/// Result items of a query, produced one at a time.
pub type ItemStream = Box<dyn Iterator<Item = Result<SerializedItem, EngineError>> + Send>;

/// Who a grant goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    /// A role.
    Role(String),
    /// A user, as a grant of their own.
    User(String),
}

/// A change to users, roles or grants (spec/protocol §4b).
#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub enum UserCommand {
    CreateUser {
        name: String,
        credential: ScramCredential,
    },
    DropUser(String),
    SetCredential {
        name: String,
        credential: ScramCredential,
    },
    CreateRole(String),
    DropRole(String),
    AddRole {
        user: String,
        role: String,
    },
    RemoveRole {
        user: String,
        role: String,
    },
    Grant {
        holder: Holder,
        grant: Grant,
    },
    Revoke {
        holder: Holder,
        grant: Grant,
    },
}

/// Engine operations on behalf of an authenticated user. Calls may block;
/// the server runs them off the network threads.
#[allow(missing_docs)]
pub trait Backend: Send + Sync + 'static {
    fn create_database(&self, user: &str, name: &str) -> Result<(), EngineError>;
    fn drop_database(&self, user: &str, name: &str) -> Result<(), EngineError>;
    fn create_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError>;
    fn drop_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError>;
    fn store_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<(), EngineError>;
    fn retrieve_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<Arc<[u8]>, EngineError>;
    fn delete_document(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError>;
    /// Compacts a database (decision 77).
    fn compact_database(&self, user: &str, name: &str) -> Result<CompactReport, EngineError>;
    /// Declares a full-text index on a collection (FT-03).
    fn create_fulltext_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
        spec: &FullTextSpec,
    ) -> Result<(), EngineError>;
    /// Drops a full-text index of a collection.
    fn drop_fulltext_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), EngineError>;
    /// Defers a collection's value index for a bulk import (decision
    /// `bulk-import`).
    fn defer_value_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<(), EngineError>;
    /// Builds the value indexes a bulk import deferred.
    fn build_value_indexes(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<(), EngineError>;
    fn execute(
        &self,
        user: &str,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<ItemStream, EngineError>;
    /// The query's plan as text, without running it (decision 58).
    fn explain(&self, user: &str, request: &QueryRequest) -> Result<String, EngineError>;
    fn manage_users(&self, user: &str, command: UserCommand) -> Result<(), EngineError>;
    fn list_users(&self, user: &str) -> Result<Vec<UserInfo>, EngineError>;
    fn list_roles(&self, user: &str) -> Result<Vec<(String, Vec<Grant>)>, EngineError>;
    /// The user's roles and every grant that applies to them.
    fn privileges(&self, user: &str) -> Result<(Vec<String>, Vec<Grant>), EngineError>;
    /// Backs up a database (decision `database-backup`).
    fn backup_database(&self, user: &str, name: &str) -> Result<BackupInfo, EngineError>;
    /// The backups `user` may see, of `database` or of all.
    fn list_backups(
        &self,
        user: &str,
        database: Option<&str>,
    ) -> Result<Vec<BackupInfo>, EngineError>;
    /// Creates database `name` from backup `id` of `database`.
    fn restore_database(
        &self,
        user: &str,
        database: &str,
        id: &str,
        name: &str,
    ) -> Result<(), EngineError>;
    /// Deletes backup `id` of `database`.
    fn delete_backup(&self, user: &str, database: &str, id: &str) -> Result<(), EngineError>;
}

/// Runs `command` in `session`; shared by [`Engine`] and test backends.
pub fn run_user_command(
    session: &urdr_engine::Session,
    command: UserCommand,
) -> Result<(), EngineError> {
    match command {
        UserCommand::CreateUser { name, credential } => {
            session.create_user_with_credential(&name, &credential)
        }
        UserCommand::DropUser(name) => session.drop_user(&name),
        UserCommand::SetCredential { name, credential } => {
            session.set_credential(&name, &credential)
        }
        UserCommand::CreateRole(name) => session.create_role(&name),
        UserCommand::DropRole(name) => session.drop_role(&name),
        UserCommand::AddRole { user, role } => session.add_role(&user, &role),
        UserCommand::RemoveRole { user, role } => session.remove_role(&user, &role),
        UserCommand::Grant {
            holder: Holder::Role(role),
            grant,
        } => session.grant(&role, grant),
        UserCommand::Grant {
            holder: Holder::User(user),
            grant,
        } => session.grant_user(&user, grant),
        UserCommand::Revoke {
            holder: Holder::Role(role),
            grant,
        } => session.revoke(&role, &grant),
        UserCommand::Revoke {
            holder: Holder::User(user),
            grant,
        } => session.revoke_user(&user, &grant),
    }
}

impl Backend for Engine {
    fn create_database(&self, user: &str, name: &str) -> Result<(), EngineError> {
        self.session(user).create_database(name)
    }

    fn drop_database(&self, user: &str, name: &str) -> Result<(), EngineError> {
        self.session(user).drop_database(name)
    }

    fn create_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError> {
        self.session(user).create_collection(database, path)
    }

    fn drop_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError> {
        self.session(user).drop_collection(database, path)
    }

    fn store_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<(), EngineError> {
        self.session(user)
            .store_document(database, path, mode, data)
    }

    fn retrieve_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<Arc<[u8]>, EngineError> {
        self.session(user).retrieve_document(database, path)
    }

    fn delete_document(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError> {
        self.session(user).delete_document(database, path)
    }

    fn compact_database(&self, user: &str, name: &str) -> Result<CompactReport, EngineError> {
        self.session(user).compact_database(name)
    }

    fn create_fulltext_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
        spec: &FullTextSpec,
    ) -> Result<(), EngineError> {
        self.session(user)
            .create_fulltext_index(database, collection, name, spec.to_def()?)
    }

    fn drop_fulltext_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        self.session(user)
            .drop_fulltext_index(database, collection, name)
    }

    fn defer_value_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<(), EngineError> {
        self.session(user)
            .defer_value_index(database, collection)
            .map(|_| ())
    }

    fn build_value_indexes(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<(), EngineError> {
        self.session(user).build_value_indexes(database, collection)
    }

    fn execute(
        &self,
        user: &str,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<ItemStream, EngineError> {
        self.session(user).execute(request, cancel)
    }

    fn explain(&self, user: &str, request: &QueryRequest) -> Result<String, EngineError> {
        self.session(user).explain(request)
    }

    fn manage_users(&self, user: &str, command: UserCommand) -> Result<(), EngineError> {
        run_user_command(&self.session(user), command)
    }

    fn list_users(&self, user: &str) -> Result<Vec<UserInfo>, EngineError> {
        self.session(user).users()
    }

    fn list_roles(&self, user: &str) -> Result<Vec<(String, Vec<Grant>)>, EngineError> {
        self.session(user).roles()
    }

    fn privileges(&self, user: &str) -> Result<(Vec<String>, Vec<Grant>), EngineError> {
        Ok(self.session(user).privileges())
    }

    fn backup_database(&self, user: &str, name: &str) -> Result<BackupInfo, EngineError> {
        self.session(user).backup_database(name)
    }

    fn list_backups(
        &self,
        user: &str,
        database: Option<&str>,
    ) -> Result<Vec<BackupInfo>, EngineError> {
        self.session(user).list_backups(database)
    }

    fn restore_database(
        &self,
        user: &str,
        database: &str,
        id: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        self.session(user).restore_database(database, id, name)
    }

    fn delete_backup(&self, user: &str, database: &str, id: &str) -> Result<(), EngineError> {
        self.session(user).delete_backup(database, id)
    }
}
