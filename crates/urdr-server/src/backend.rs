//! What the server needs from the engine.
//!
//! The server talks to the engine through [`Backend`] so the protocol layer
//! can be tested on its own. [`urdr_engine::Engine`] is the real
//! implementation.

use urdr_engine::{
    BackupFile, BackupInfo, CachedSchema, CancelToken, CollectionIndexes, CompactReport, Engine,
    EngineError, ErrorCode, Executed, FullTextSpec, Grant, IndexReport, KeyField, QueryRequest,
    Resource, ResourceInfo, SchemaDescription, SchemaSiteList, ScramCredential, SerializedItem,
    StoreMode, Transaction, TransformOutput, TransformRequest, UserInfo, ValidationReport, Version,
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

/// What a `ManageSchemas` asks (spec/protocol §4d, decision
/// `schema-sources`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaCommand {
    /// Only list the sites and the copies.
    List,
    /// Add a site pattern.
    AddSite(String),
    /// Remove a site pattern an administrator added.
    RemoveSite(String),
    /// Download these copies again, or all when empty.
    Refresh(Vec<String>),
    /// Remove these copies.
    Forget(Vec<String>),
}

/// What a `ManageSandbox` asks (spec/protocol §4d, P1-21).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxCommand {
    /// Only list what is open.
    List,
    /// Open a folder under a folder root, writable or not.
    AddFolder(std::path::PathBuf, bool),
    /// Close a folder an administrator opened.
    RemoveFolder(std::path::PathBuf),
    /// Open a host pattern.
    AddHost(String),
    /// Close a host pattern an administrator opened.
    RemoveHost(String),
}

/// What a `ManageLimits` asks (spec/protocol §4d, decision `kept-limits`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitsCommand {
    /// Only show what holds.
    List,
    /// Set the most threads one request may use.
    SetQueryCores(std::num::NonZeroUsize),
    /// Forget the number an administrator set.
    ForgetQueryCores,
}

/// What a `TransferBackup` asks (spec/protocol §4c, decision
/// `backup-transfer`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum BackupTransferCommand {
    /// The files of a backup.
    ListFiles { database: String, id: String },
    /// A piece of one of them.
    Read {
        database: String,
        id: String,
        path: String,
        offset: u64,
        length: usize,
    },
    /// Starts an upload.
    StartUpload { database: String },
    /// Writes a piece of an upload's file.
    Write {
        database: String,
        upload: String,
        path: String,
        offset: u64,
        data: Vec<u8>,
    },
    /// Makes an upload a backup.
    FinishUpload {
        database: String,
        upload: String,
        files: Vec<BackupFile>,
    },
    /// Drops an upload.
    CancelUpload { database: String, upload: String },
}

/// What a [`BackupTransferCommand`] gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupTransferAnswer {
    /// A backup's files.
    Files(Vec<BackupFile>),
    /// A piece of a file.
    Data(Vec<u8>),
    /// The token of the upload started.
    Upload(String),
    /// The backup an upload became.
    Backup(BackupInfo),
    /// Nothing to tell.
    Done,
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

/// An open transaction: the steps of spec/protocol §4e. Dropping it rolls
/// it back. Calls may block.
#[allow(missing_docs)]
pub trait TxnHandle: Send + 'static {
    /// The database the transaction is on.
    fn database(&self) -> &str;
    fn store_document(
        &self,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError>;
    fn store_binary(
        &self,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError>;
    /// An XML document or a binary resource, with its version.
    fn retrieve(&self, path: &str) -> Result<(Resource, Version), EngineError>;
    fn delete_document(&self, path: &str, expected: Option<&Version>) -> Result<(), EngineError>;
    /// The sub-collections and resources directly in `path` (the top-level
    /// collections for an empty one), as the transaction sees them, like
    /// [`Backend::list_collection`] (protocol 1.18, decision `xml-export`).
    fn list_collection(&self, path: &str) -> Result<(Vec<String>, Vec<ResourceInfo>), EngineError>;
    fn execute(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Executed, EngineError>;
    fn commit(self: Box<Self>) -> Result<(), EngineError>;
    fn rollback(self: Box<Self>) -> Result<(), EngineError>;
}

impl TxnHandle for Transaction {
    fn database(&self) -> &str {
        Transaction::database(self)
    }

    fn store_document(
        &self,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.store_document_if(path, mode, data, expected)
    }

    fn store_binary(
        &self,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.store_binary_if(path, mode, data, expected)
    }

    fn retrieve(&self, path: &str) -> Result<(Resource, Version), EngineError> {
        self.retrieve_versioned(path)
    }

    fn delete_document(&self, path: &str, expected: Option<&Version>) -> Result<(), EngineError> {
        self.delete_document_if(path, expected)
    }

    fn list_collection(&self, path: &str) -> Result<(Vec<String>, Vec<ResourceInfo>), EngineError> {
        // As `Backend::list_collection`: the contents first, which checks
        // read access to the collection.
        let resources = if path.is_empty() {
            Vec::new()
        } else {
            self.list(path)?
        };
        let all = self.collections()?;
        Ok((children(&all, path), resources))
    }

    fn execute(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Executed, EngineError> {
        Transaction::execute(self, request, cancel)
    }

    fn commit(self: Box<Self>) -> Result<(), EngineError> {
        Transaction::commit(*self)
    }

    fn rollback(self: Box<Self>) -> Result<(), EngineError> {
        Transaction::rollback(*self)
    }
}

/// Engine operations on behalf of an authenticated user. Calls may block;
/// the server runs them off the network threads.
#[allow(missing_docs)]
pub trait Backend: Send + Sync + 'static {
    fn create_database(&self, user: &str, name: &str) -> Result<(), EngineError>;
    fn drop_database(&self, user: &str, name: &str) -> Result<(), EngineError>;
    fn create_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError>;
    fn drop_collection(&self, user: &str, database: &str, path: &str) -> Result<(), EngineError>;
    /// Stores a document; with `expected`, only if it is at that version
    /// (decision `conditional-store`). Returns the new version.
    fn store_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError>;
    /// Checks `data` against its schema as the document `path` would be
    /// stored, without storing it (decision `validate-request`).
    fn validate(
        &self,
        user: &str,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
        plain_http: bool,
    ) -> Result<ValidationReport, EngineError>;
    /// The schema of `data`, as the document `path` would be stored, as an
    /// outline for an editor's suggestions (decision `describe-schema`).
    fn describe_schema(
        &self,
        user: &str,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
        plain_http: bool,
    ) -> Result<SchemaDescription, EngineError>;
    /// Stores a binary resource, byte for byte; with `expected`, only if
    /// what is there is at that version (decision `binary-store`).
    fn store_binary(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError>;
    /// An XML document or a binary resource, with its version.
    fn retrieve(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<(Resource, Version), EngineError>;
    /// Deletes a document; with `expected`, only if it is at that version.
    fn delete_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        expected: Option<&Version>,
    ) -> Result<(), EngineError>;
    /// Compares a database's indexes with its documents (decision
    /// `index-check`), until `cancel` is cancelled.
    fn check_indexes(
        &self,
        user: &str,
        name: &str,
        cancel: &CancelToken,
    ) -> Result<IndexReport, EngineError>;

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
    /// Declares range index `name` on a collection: the nodes of `target`,
    /// keyed by `fields` (decision `index-admin`).
    fn create_range_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
        target: &str,
        fields: Vec<KeyField>,
    ) -> Result<(), EngineError>;
    /// Drops a range index of a collection.
    fn drop_range_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), EngineError>;
    /// Changes the collection settings that are `Some`: today the value
    /// index (decision `index-admin`). With none, only checks that the
    /// collection exists and `user` may manage it.
    fn set_collection_settings(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        value_index: Option<bool>,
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
    /// The indexes of `collection`, or of every collection `user` may
    /// read when it is empty (decision `list-indexes`).
    fn list_indexes(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<Vec<CollectionIndexes>, EngineError>;
    /// Runs a query, in a transaction of its own; also says how many
    /// stored documents it changed.
    fn execute(
        &self,
        user: &str,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Executed, EngineError>;
    /// Opens a transaction on `database` that stays open across requests
    /// (spec/protocol §4e). Dropping the handle rolls it back.
    fn begin(&self, user: &str, database: &str) -> Result<Box<dyn TxnHandle>, EngineError>;
    /// Runs an XSLT stylesheet (decision `transform-request`), adding the
    /// texts of its messages to `messages`, also when it fails.
    fn transform(
        &self,
        user: &str,
        request: &TransformRequest,
        cancel: &CancelToken,
        messages: &mut Vec<String>,
    ) -> Result<TransformOutput, EngineError>;
    /// The query's plan as text, without running it (decision 58).
    fn explain(&self, user: &str, request: &QueryRequest) -> Result<String, EngineError>;
    fn manage_users(&self, user: &str, command: UserCommand) -> Result<(), EngineError>;
    /// The databases `user` can see, by name.
    fn list_databases(&self, user: &str) -> Result<Vec<String>, EngineError>;
    /// What is directly in collection `path` of `database` (its top level
    /// when `path` is empty): sub-collection paths the user may read, in
    /// order, and documents by name (spec/protocol §4a).
    fn list_collection(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<(Vec<String>, Vec<ResourceInfo>), EngineError>;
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
    /// Does `command` and returns the schema sites and copies after it.
    fn manage_schemas(
        &self,
        user: &str,
        command: SchemaCommand,
    ) -> Result<(SchemaSiteList, Vec<CachedSchema>), EngineError> {
        let _ = (user, command);
        Err(EngineError::new(
            ErrorCode::NIMP0001,
            "this server does not download schemas",
        ))
    }
    /// Does `command` and returns what is open to queries after it, as
    /// `user` may see it.
    fn manage_sandbox(
        &self,
        user: &str,
        command: SandboxCommand,
    ) -> Result<urdr_engine::SandboxList, EngineError> {
        let _ = (user, command);
        Err(EngineError::new(
            ErrorCode::NIMP0001,
            "this server opens nothing to queries",
        ))
    }
    /// Copies a backup's files out, or an upload's in (decision
    /// `backup-transfer`).
    fn transfer_backup(
        &self,
        user: &str,
        command: BackupTransferCommand,
    ) -> Result<BackupTransferAnswer, EngineError> {
        let _ = (user, command);
        Err(EngineError::new(
            ErrorCode::NIMP0001,
            "this server cannot copy backups",
        ))
    }
    /// Does `command` and returns the limit administrators set, after it.
    fn manage_limits(
        &self,
        user: &str,
        command: LimitsCommand,
    ) -> Result<urdr_engine::QueryCoresState, EngineError> {
        let _ = (user, command);
        Err(EngineError::new(
            ErrorCode::NIMP0001,
            "this server's limits cannot be set while it runs",
        ))
    }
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
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.session(user)
            .store_document_if(database, path, mode, data, expected)
    }

    fn validate(
        &self,
        user: &str,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
        plain_http: bool,
    ) -> Result<ValidationReport, EngineError> {
        self.session(user)
            .validate_with(database, path, data, schema, plain_http)
    }

    fn describe_schema(
        &self,
        user: &str,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
        plain_http: bool,
    ) -> Result<SchemaDescription, EngineError> {
        self.session(user)
            .describe_schema_with(database, path, data, schema, plain_http)
    }

    fn store_binary(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.session(user)
            .store_binary_if(database, path, mode, data, expected)
    }

    fn retrieve(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<(Resource, Version), EngineError> {
        self.session(user).retrieve_versioned(database, path)
    }

    fn delete_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        expected: Option<&Version>,
    ) -> Result<(), EngineError> {
        self.session(user)
            .delete_document_if(database, path, expected)
    }

    fn check_indexes(
        &self,
        user: &str,
        name: &str,
        cancel: &CancelToken,
    ) -> Result<IndexReport, EngineError> {
        self.session(user).check_indexes(name, cancel)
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

    fn create_range_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
        target: &str,
        fields: Vec<KeyField>,
    ) -> Result<(), EngineError> {
        self.session(user)
            .create_index(database, collection, name, target, fields)
    }

    fn drop_range_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        self.session(user).drop_index(database, collection, name)
    }

    fn set_collection_settings(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        value_index: Option<bool>,
    ) -> Result<(), EngineError> {
        self.session(user)
            .set_collection_settings(database, collection, value_index)
            .map(|_| ())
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

    fn list_indexes(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<Vec<CollectionIndexes>, EngineError> {
        self.session(user).indexes(database, collection)
    }

    fn execute(
        &self,
        user: &str,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Executed, EngineError> {
        self.session(user).execute_update(request, cancel)
    }

    fn begin(&self, user: &str, database: &str) -> Result<Box<dyn TxnHandle>, EngineError> {
        Ok(Box::new(self.session(user).begin(database)?))
    }

    fn explain(&self, user: &str, request: &QueryRequest) -> Result<String, EngineError> {
        self.session(user).explain(request)
    }

    fn transform(
        &self,
        user: &str,
        request: &TransformRequest,
        cancel: &CancelToken,
        messages: &mut Vec<String>,
    ) -> Result<TransformOutput, EngineError> {
        self.session(user)
            .transform_with_messages(request, cancel, messages)
    }

    fn manage_users(&self, user: &str, command: UserCommand) -> Result<(), EngineError> {
        run_user_command(&self.session(user), command)
    }

    fn list_databases(&self, user: &str) -> Result<Vec<String>, EngineError> {
        self.session(user).databases()
    }

    fn list_collection(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<(Vec<String>, Vec<ResourceInfo>), EngineError> {
        let session = self.session(user);
        // Listing the contents first checks read access to the collection,
        // so a user without it learns nothing about the sub-collections.
        let resources = if path.is_empty() {
            Vec::new()
        } else {
            session.list(database, path)?
        };
        let all = session.collections(database)?;
        Ok((children(&all, path), resources))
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

    fn manage_schemas(
        &self,
        user: &str,
        command: SchemaCommand,
    ) -> Result<(SchemaSiteList, Vec<CachedSchema>), EngineError> {
        let session = self.session(user);
        match command {
            SchemaCommand::List => {}
            SchemaCommand::AddSite(site) => {
                session.add_schema_site(&site)?;
            }
            SchemaCommand::RemoveSite(site) => {
                session.remove_schema_site(&site)?;
            }
            SchemaCommand::Refresh(urls) => {
                session.refresh_schemas(&urls)?;
            }
            SchemaCommand::Forget(urls) => {
                for url in &urls {
                    session.forget_schema(url)?;
                }
            }
        }
        Ok((session.schema_sites(), session.schema_copies()?))
    }

    fn manage_sandbox(
        &self,
        user: &str,
        command: SandboxCommand,
    ) -> Result<urdr_engine::SandboxList, EngineError> {
        let session = self.session(user);
        match command {
            SandboxCommand::List => {}
            SandboxCommand::AddFolder(path, writable) => {
                session.open_folder(&path, writable)?;
            }
            SandboxCommand::RemoveFolder(path) => {
                session.close_folder(&path)?;
            }
            SandboxCommand::AddHost(host) => {
                session.open_host(&host)?;
            }
            SandboxCommand::RemoveHost(host) => {
                session.close_host(&host)?;
            }
        }
        Ok(session.sandbox())
    }

    fn transfer_backup(
        &self,
        user: &str,
        command: BackupTransferCommand,
    ) -> Result<BackupTransferAnswer, EngineError> {
        use BackupTransferAnswer as A;
        use BackupTransferCommand as C;
        let session = self.session(user);
        Ok(match command {
            C::ListFiles { database, id } => A::Files(session.backup_files(&database, &id)?),
            C::Read {
                database,
                id,
                path,
                offset,
                length,
            } => A::Data(session.read_backup_file(&database, &id, &path, offset, length)?),
            C::StartUpload { database } => A::Upload(session.start_backup_upload(&database)?),
            C::Write {
                database,
                upload,
                path,
                offset,
                data,
            } => {
                session.write_backup_upload(&database, &upload, &path, offset, &data)?;
                A::Done
            }
            C::FinishUpload {
                database,
                upload,
                files,
            } => A::Backup(session.finish_backup_upload(&database, &upload, &files)?),
            C::CancelUpload { database, upload } => {
                session.cancel_backup_upload(&database, &upload)?;
                A::Done
            }
        })
    }

    fn manage_limits(
        &self,
        user: &str,
        command: LimitsCommand,
    ) -> Result<urdr_engine::QueryCoresState, EngineError> {
        let session = self.session(user);
        match command {
            LimitsCommand::List => session.query_cores(),
            LimitsCommand::SetQueryCores(cores) => session.set_query_cores(Some(cores)),
            LimitsCommand::ForgetQueryCores => session.set_query_cores(None),
        }
    }
}

/// The paths in `all` directly inside `path`, or at the top level when
/// `path` is empty, in their order.
pub(crate) fn children(all: &[String], path: &str) -> Vec<String> {
    all.iter()
        .filter(|c| {
            if path.is_empty() {
                !c.contains('/')
            } else {
                c.strip_prefix(path)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
            }
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::children;

    #[test]
    fn children_are_one_level_down() {
        let all: Vec<String> = ["a", "a/x", "a/x/y", "ab", "ab/z", "b"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(children(&all, ""), ["a", "ab", "b"]);
        assert_eq!(children(&all, "a"), ["a/x"]);
        assert_eq!(children(&all, "a/x"), ["a/x/y"]);
        assert!(children(&all, "b").is_empty());
    }
}
