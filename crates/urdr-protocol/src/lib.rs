//! Ratatoskr wire protocol: frame format and message codec generated from `spec/protocol`.
//!
//! Layer: 7. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! The message bodies are Protocol Buffers messages generated at build time
//! from `spec/protocol/proto/urdr/ratatoskr/v1/ratatoskr.proto` (module [`v1`]).
//! The frame header around them is defined in `spec/protocol/README.md` and
//! implemented by [`Frame`]:
//!
//! | Field | Size | Meaning |
//! | --- | --- | --- |
//! | length | u32, big-endian | Bytes that follow this field (`6 + payload`) |
//! | type | u8 | [`v1::FrameType`] |
//! | flags | u8 | Reserved, must be 0 in protocol 1.x |
//! | request id | u32, big-endian | 0 for session frames, client-chosen otherwise |
//! | payload | length - 6 | The encoded message |
#![forbid(unsafe_code)]

use std::fmt;

/// Generated message types for protocol major version 1.
#[allow(clippy::all, clippy::pedantic, missing_docs)]
pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/urdr.ratatoskr.v1.rs"));
    include!(concat!(env!("OUT_DIR"), "/urdr.ratatoskr.v1.serde.rs"));
}

use prost::Message as _;
use v1::FrameType;

/// Size of the frame header after the length field (type, flags, request id).
pub const HEADER_LEN: usize = 6;

/// Size of the length prefix.
pub const LENGTH_PREFIX_LEN: usize = 4;

/// Default largest payload a peer accepts when it does not announce one: 16 MiB.
pub const DEFAULT_MAX_FRAME_SIZE: u32 = 16 * 1024 * 1024;

/// Largest payload accepted before the handshake has negotiated a limit: 64 KiB.
pub const HANDSHAKE_MAX_FRAME_SIZE: u32 = 64 * 1024;

/// The highest protocol version this crate implements. Minor 1 added
/// document versions: `expected_version` on `StoreDocument` and
/// `DeleteDocument`, `ResourceDone.version` and `ResourceEntry.version`
/// (decision `conditional-store`); `Validate` with `ValidationReport`
/// (decision `validate-request`); and `Transform` with `TransformOutput`
/// (decision `transform-request`). Minor 2 added transactions (`Begin`,
/// `TransactionBegun`, `Commit`, `Rollback` and the `transaction` field of
/// steps) and `ResultEnd.documents_changed` (work package U-06). Minor 3
/// added `ReadMetrics` and `Metrics` (decision `server-metrics`). Minor 4
/// added `ManageSchemas` and `SchemaState` (decision `schema-sources`).
/// Minor 5 added `DescribeSchema` and `SchemaOutline` (decision
/// `describe-schema`). Minor 6 added binary resources to `StoreDocument`
/// and `RetrieveDocument`: `StoreDocument.kind` and `ResourceDone.kind`
/// (decision `binary-store`). Minor 7 has `Validate` check every schema
/// hint in its own language (XML Schema, RELAX NG, Schematron, DTD), with
/// `ValidationIssue.language`, `ValidationIssue.severity` and
/// `ValidationReport.languages` (decision `validate-request`). Minor 8
/// added schemas on plain `http:` after the user agrees:
/// `Validate.allow_http`, `DescribeSchema.allow_http`, `http_schemas` on
/// `ValidationReport` and `SchemaOutline`, and `SchemaCopy.plain_http`
/// (decision `schema-sources`). Minor 9 added login tokens: `CreateToken`,
/// `Token` and `RevokeToken`, and the `TOKEN` login (decision
/// `login-tokens`). Minor 10 added index administration:
/// `CreateRangeIndex`, `DropRangeIndex`, `SetCollectionSettings` and
/// `CollectionIndexes.range` (decision `index-admin`). Minor 12 added
/// `TransformMessage` and `Transform.assertions` (decision
/// `transform-request`). Minor 13 added HTTP API requests in the server
/// log: `ServerLogEntry.transport`, `http_method`, `http_path` and
/// `http_status` (decision `http-scope`). Minor 14 added full-text
/// indexes with lemmas: `CreateFullTextIndex.lemmas` and
/// `FullTextIndexInfo.lemmas` (work package FT-07). Minor 15 added
/// `ManageSandbox` and `SandboxState`, the folders and hosts open to
/// queries (P1-21). Minor 16 added `Execute.cores` and `Transform.cores`,
/// the threads one request may use (decision `query-cores`). Minor 17
/// added `ManageLimits` and `LimitsState`, the limit administrators set
/// while the server runs (decision `kept-limits`). Minor 18 added
/// `ListCollection.transaction`, listing as an open transaction sees the
/// database (decision `xml-export`). Minor 19 added `TransferBackup` and
/// `BackupTransfer`, which download a backup's files and upload them to
/// another server (decision `backup-transfer`). Minor 20 added the
/// server's health to `Metrics`: `disks`, `memory_bytes`,
/// `DatabaseSize.log_bytes` and `DatabaseSize.writable` (decision
/// `server-metrics`). Minor 21 added `CheckIndexes` and `IndexesChecked`,
/// which compare a database's indexes with its documents (decision
/// `index-check`).
pub const PROTOCOL_VERSION: v1::ProtocolVersion = v1::ProtocolVersion {
    major: 1,
    minor: 21,
};

/// The first minor version of major 1 whose servers honour
/// `expected_version`. A server before it ignores the field, so a client
/// must not send it there: the store would happen unchecked.
pub const CONDITIONAL_STORE_MINOR: u32 = 1;

/// The first minor version of major 1 whose servers know `Transform`. A
/// server before it ends the connection over a frame type it does not
/// know (spec §7), so a client must not send it there.
pub const TRANSFORM_MINOR: u32 = 1;

/// The minor version of protocol 1 that added `Validate` and
/// `ValidationReport`; a client sends `Validate` only from it on.
pub const VALIDATE_MINOR: u32 = 1;

/// The first minor version of major 1 whose servers know transactions:
/// `Begin`, `TransactionBegun`, `Commit`, `Rollback` and the `transaction`
/// field of `Execute`, `StoreDocument`, `RetrieveDocument` and
/// `DeleteDocument` (spec §4e). A server before it ends the connection over
/// the new frame types and ignores the field, running the step on its own,
/// so a client must use neither there.
pub const TRANSACTIONS_MINOR: u32 = 2;

/// The first minor version of major 1 whose servers know `ReadMetrics`
/// and `Metrics`. A server before it ends the connection over a frame type
/// it does not know (spec §7), so a client must not send it there.
pub const METRICS_MINOR: u32 = 3;

/// The first minor version of major 1 whose servers know `ManageSchemas`
/// and `SchemaState`. A client must not send it to an older server.
pub const SCHEMAS_MINOR: u32 = 4;

/// The first minor version of major 1 whose servers know `DescribeSchema`
/// and `SchemaOutline`. A client must not send it to an older server.
pub const DESCRIBE_SCHEMA_MINOR: u32 = 5;

/// The first minor version of major 1 whose servers store and retrieve
/// binary resources with `StoreDocument` and `RetrieveDocument`. A server
/// before it ignores `StoreDocument.kind` and would parse the bytes as
/// XML, so a client must not store a binary resource there.
pub const BINARY_STORE_MINOR: u32 = 6;

/// The first minor version of major 1 whose servers check `Validate`
/// against RELAX NG, Schematron and DTD hints too, and say each issue's
/// language and severity. A server before it checks XML Schema only, and
/// reports a document whose only hints are in other languages as having
/// no schema.
pub const VALIDATE_LANGUAGES_MINOR: u32 = 7;

/// The first minor version of major 1 whose servers download schemas on
/// plain `http:` when a request says the user agreed, and list those not
/// downloaded in `http_schemas`. A server before it ignores `allow_http`.
pub const HTTP_SCHEMAS_MINOR: u32 = 8;

/// The first minor version of major 1 whose servers offer the `TOKEN`
/// login and know `CreateToken`, `Token` and `RevokeToken` (decision
/// `login-tokens`). A client must not send them to an older server.
pub const TOKENS_MINOR: u32 = 9;

/// The first minor version of major 1 whose servers know
/// `CreateRangeIndex`, `DropRangeIndex` and `SetCollectionSettings`, and
/// list range indexes (decision `index-admin`). A client must not send them
/// to an older server.
pub const INDEX_ADMIN_MINOR: u32 = 10;

/// The first minor version of major 1 whose servers send
/// `TransformMessage` frames and honour `Transform.assertions` (decision
/// `transform-request`). An older server ignores `assertions`, and a
/// server sends no `TransformMessage` to an older client.
pub const TRANSFORM_MESSAGES_MINOR: u32 = 12;

/// The first minor version of major 1 whose servers honour
/// `CreateFullTextIndex.lemmas` and list it (work package FT-07). An older
/// server ignores the field and builds the index without lemmas, so a
/// client must not ask for lemmas there.
pub const FULLTEXT_LEMMAS_MINOR: u32 = 14;

/// The first minor version of major 1 whose servers write HTTP API
/// requests to the server log, marked by `ServerLogEntry.transport`
/// (decision `http-scope`). Their entries reach older clients too, which
/// show them as the request they match.
pub const HTTP_LOG_MINOR: u32 = 13;

/// The first minor version of major 1 whose servers know `ManageSandbox`
/// and `SandboxState` (P1-21). A client must not send it to an older
/// server.
pub const SANDBOX_MINOR: u32 = 15;

/// The first minor version of major 1 whose servers honour
/// `Execute.cores` and `Transform.cores` (decision `query-cores`). An
/// older server ignores them and runs the request on one thread, with
/// the same result.
pub const QUERY_CORES_MINOR: u32 = 16;

/// The first minor version of major 1 whose servers know `ManageLimits`
/// and `LimitsState` (decision `kept-limits`). A client must not send it
/// to an older server.
pub const LIMITS_MINOR: u32 = 17;

/// The first minor version of major 1 whose servers honour
/// `ListCollection.transaction` (decision `xml-export`). An older server
/// ignores it and lists what is committed now, so a client that needs one
/// moment must not rely on it there.
pub const LIST_IN_TRANSACTION_MINOR: u32 = 18;

/// The first minor version of major 1 whose servers know `TransferBackup`
/// and `BackupTransfer` (decision `backup-transfer`). A client must not
/// send it to an older server.
pub const BACKUP_TRANSFER_MINOR: u32 = 19;

/// The first minor version of major 1 whose servers know `CheckIndexes`
/// and `IndexesChecked` (decision `index-check`). A client must not send
/// it to an older server.
pub const CHECK_INDEXES_MINOR: u32 = 21;

/// A decoded message body, tagged by its frame type.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// `FRAME_TYPE_HELLO`
    Hello(v1::Hello),
    /// `FRAME_TYPE_WELCOME`
    Welcome(v1::Welcome),
    /// `FRAME_TYPE_AUTH_START`
    AuthStart(v1::AuthStart),
    /// `FRAME_TYPE_AUTH_CHALLENGE`
    AuthChallenge(v1::AuthChallenge),
    /// `FRAME_TYPE_AUTH_RESPONSE`
    AuthResponse(v1::AuthResponse),
    /// `FRAME_TYPE_READY`
    Ready(v1::Ready),
    /// `FRAME_TYPE_GOODBYE`
    Goodbye(v1::Goodbye),
    /// `FRAME_TYPE_EXECUTE`
    Execute(v1::Execute),
    /// `FRAME_TYPE_RESULT_CHUNK`
    ResultChunk(v1::ResultChunk),
    /// `FRAME_TYPE_RESULT_END`
    ResultEnd(v1::ResultEnd),
    /// `FRAME_TYPE_CANCEL`
    Cancel(v1::Cancel),
    /// `FRAME_TYPE_TRANSFORM` (protocol 1.1)
    Transform(v1::Transform),
    /// `FRAME_TYPE_TRANSFORM_OUTPUT` (protocol 1.1)
    TransformOutput(v1::TransformOutput),
    /// `FRAME_TYPE_TRANSFORM_MESSAGE` (protocol 1.12)
    TransformMessage(v1::TransformMessage),
    /// `FRAME_TYPE_BEGIN` (protocol 1.2)
    Begin(v1::Begin),
    /// `FRAME_TYPE_TRANSACTION_BEGUN` (protocol 1.2)
    TransactionBegun(v1::TransactionBegun),
    /// `FRAME_TYPE_COMMIT` (protocol 1.2)
    Commit(v1::Commit),
    /// `FRAME_TYPE_ROLLBACK` (protocol 1.2)
    Rollback(v1::Rollback),
    /// `FRAME_TYPE_CREATE_DATABASE`
    CreateDatabase(v1::CreateDatabase),
    /// `FRAME_TYPE_DROP_DATABASE`
    DropDatabase(v1::DropDatabase),
    /// `FRAME_TYPE_CREATE_COLLECTION`
    CreateCollection(v1::CreateCollection),
    /// `FRAME_TYPE_DROP_COLLECTION`
    DropCollection(v1::DropCollection),
    /// `FRAME_TYPE_STORE_DOCUMENT`
    StoreDocument(v1::StoreDocument),
    /// `FRAME_TYPE_RETRIEVE_DOCUMENT`
    RetrieveDocument(v1::RetrieveDocument),
    /// `FRAME_TYPE_DELETE_DOCUMENT`
    DeleteDocument(v1::DeleteDocument),
    /// `FRAME_TYPE_DOCUMENT_DATA`
    DocumentData(v1::DocumentData),
    /// `FRAME_TYPE_RESOURCE_DONE`
    ResourceDone(v1::ResourceDone),
    /// `FRAME_TYPE_COMPACT_DATABASE`
    CompactDatabase(v1::CompactDatabase),
    /// `FRAME_TYPE_DATABASE_COMPACTED`
    DatabaseCompacted(v1::DatabaseCompacted),
    /// `FRAME_TYPE_CREATE_FULL_TEXT_INDEX`
    CreateFullTextIndex(v1::CreateFullTextIndex),
    /// `FRAME_TYPE_DROP_FULL_TEXT_INDEX`
    DropFullTextIndex(v1::DropFullTextIndex),
    /// `FRAME_TYPE_LIST_DATABASES`
    ListDatabases(v1::ListDatabases),
    /// `FRAME_TYPE_LIST_COLLECTION`
    ListCollection(v1::ListCollection),
    /// `FRAME_TYPE_RESOURCE_LIST`
    ResourceList(v1::ResourceList),
    /// `FRAME_TYPE_CREATE_USER`
    CreateUser(v1::CreateUser),
    /// `FRAME_TYPE_DROP_USER`
    DropUser(v1::DropUser),
    /// `FRAME_TYPE_SET_CREDENTIAL`
    SetCredential(v1::SetCredential),
    /// `FRAME_TYPE_CREATE_ROLE`
    CreateRole(v1::CreateRole),
    /// `FRAME_TYPE_DROP_ROLE`
    DropRole(v1::DropRole),
    /// `FRAME_TYPE_ADD_ROLE`
    AddRole(v1::AddRole),
    /// `FRAME_TYPE_REMOVE_ROLE`
    RemoveRole(v1::RemoveRole),
    /// `FRAME_TYPE_GRANT`
    Grant(v1::Grant),
    /// `FRAME_TYPE_REVOKE`
    Revoke(v1::Revoke),
    /// `FRAME_TYPE_LIST_USERS`
    ListUsers(v1::ListUsers),
    /// `FRAME_TYPE_USER_LIST`
    UserList(v1::UserList),
    /// `FRAME_TYPE_LIST_ROLES`
    ListRoles(v1::ListRoles),
    /// `FRAME_TYPE_ROLE_LIST`
    RoleList(v1::RoleList),
    /// `FRAME_TYPE_SHOW_PRIVILEGES`
    ShowPrivileges(v1::ShowPrivileges),
    /// `FRAME_TYPE_PRIVILEGES`
    Privileges(v1::Privileges),
    /// `FRAME_TYPE_LIST_INDEXES`
    ListIndexes(v1::ListIndexes),
    /// `FRAME_TYPE_INDEX_LIST`
    IndexList(v1::IndexList),
    /// `FRAME_TYPE_VALIDATE`
    Validate(v1::Validate),
    /// `FRAME_TYPE_VALIDATION_REPORT`
    ValidationReport(v1::ValidationReport),
    /// `FRAME_TYPE_READ_SERVER_LOG`
    ReadServerLog(v1::ReadServerLog),
    /// `FRAME_TYPE_SERVER_LOG`
    ServerLog(v1::ServerLog),
    /// `FRAME_TYPE_READ_METRICS`
    ReadMetrics(v1::ReadMetrics),
    /// `FRAME_TYPE_METRICS`
    Metrics(v1::Metrics),
    /// `FRAME_TYPE_MANAGE_SCHEMAS`
    ManageSchemas(v1::ManageSchemas),
    /// `FRAME_TYPE_SCHEMA_STATE`
    SchemaState(v1::SchemaState),
    /// `FRAME_TYPE_DESCRIBE_SCHEMA`
    DescribeSchema(v1::DescribeSchema),
    /// `FRAME_TYPE_SCHEMA_OUTLINE`
    SchemaOutline(v1::SchemaOutline),
    /// `FRAME_TYPE_CREATE_TOKEN`
    CreateToken(v1::CreateToken),
    /// `FRAME_TYPE_TOKEN`
    Token(v1::Token),
    /// `FRAME_TYPE_REVOKE_TOKEN`
    RevokeToken(v1::RevokeToken),
    /// `FRAME_TYPE_CREATE_RANGE_INDEX`
    CreateRangeIndex(v1::CreateRangeIndex),
    /// `FRAME_TYPE_DROP_RANGE_INDEX`
    DropRangeIndex(v1::DropRangeIndex),
    /// `FRAME_TYPE_SET_COLLECTION_SETTINGS`
    SetCollectionSettings(v1::SetCollectionSettings),
    /// `FRAME_TYPE_MANAGE_SANDBOX`
    ManageSandbox(v1::ManageSandbox),
    /// `FRAME_TYPE_SANDBOX_STATE`
    SandboxState(v1::SandboxState),
    /// `FRAME_TYPE_MANAGE_LIMITS`
    ManageLimits(v1::ManageLimits),
    /// `FRAME_TYPE_LIMITS_STATE`
    LimitsState(v1::LimitsState),
    /// `FRAME_TYPE_TRANSFER_BACKUP`
    TransferBackup(v1::TransferBackup),
    /// `FRAME_TYPE_BACKUP_TRANSFER`
    BackupTransfer(v1::BackupTransfer),
    /// `FRAME_TYPE_CHECK_INDEXES`
    CheckIndexes(v1::CheckIndexes),
    /// `FRAME_TYPE_INDEXES_CHECKED`
    IndexesChecked(v1::IndexesChecked),
    /// `FRAME_TYPE_BACKUP_DATABASE`
    BackupDatabase(v1::BackupDatabase),
    /// `FRAME_TYPE_DATABASE_BACKED_UP`
    DatabaseBackedUp(v1::DatabaseBackedUp),
    /// `FRAME_TYPE_LIST_BACKUPS`
    ListBackups(v1::ListBackups),
    /// `FRAME_TYPE_BACKUP_LIST`
    BackupList(v1::BackupList),
    /// `FRAME_TYPE_RESTORE_DATABASE`
    RestoreDatabase(v1::RestoreDatabase),
    /// `FRAME_TYPE_DELETE_BACKUP`
    DeleteBackup(v1::DeleteBackup),
    /// `FRAME_TYPE_DEFER_VALUE_INDEX`
    DeferValueIndex(v1::DeferValueIndex),
    /// `FRAME_TYPE_BUILD_VALUE_INDEXES`
    BuildValueIndexes(v1::BuildValueIndexes),
    /// `FRAME_TYPE_ERROR`
    Error(v1::Error),
}

impl Message {
    /// The frame type that carries this message.
    pub fn frame_type(&self) -> FrameType {
        match self {
            Message::Hello(_) => FrameType::Hello,
            Message::Welcome(_) => FrameType::Welcome,
            Message::AuthStart(_) => FrameType::AuthStart,
            Message::AuthChallenge(_) => FrameType::AuthChallenge,
            Message::AuthResponse(_) => FrameType::AuthResponse,
            Message::Ready(_) => FrameType::Ready,
            Message::Goodbye(_) => FrameType::Goodbye,
            Message::Execute(_) => FrameType::Execute,
            Message::ResultChunk(_) => FrameType::ResultChunk,
            Message::ResultEnd(_) => FrameType::ResultEnd,
            Message::Cancel(_) => FrameType::Cancel,
            Message::Transform(_) => FrameType::Transform,
            Message::TransformOutput(_) => FrameType::TransformOutput,
            Message::TransformMessage(_) => FrameType::TransformMessage,
            Message::Begin(_) => FrameType::Begin,
            Message::TransactionBegun(_) => FrameType::TransactionBegun,
            Message::Commit(_) => FrameType::Commit,
            Message::Rollback(_) => FrameType::Rollback,
            Message::CreateDatabase(_) => FrameType::CreateDatabase,
            Message::DropDatabase(_) => FrameType::DropDatabase,
            Message::CreateCollection(_) => FrameType::CreateCollection,
            Message::DropCollection(_) => FrameType::DropCollection,
            Message::StoreDocument(_) => FrameType::StoreDocument,
            Message::RetrieveDocument(_) => FrameType::RetrieveDocument,
            Message::DeleteDocument(_) => FrameType::DeleteDocument,
            Message::DocumentData(_) => FrameType::DocumentData,
            Message::ResourceDone(_) => FrameType::ResourceDone,
            Message::CompactDatabase(_) => FrameType::CompactDatabase,
            Message::DatabaseCompacted(_) => FrameType::DatabaseCompacted,
            Message::CreateFullTextIndex(_) => FrameType::CreateFullTextIndex,
            Message::DropFullTextIndex(_) => FrameType::DropFullTextIndex,
            Message::ListDatabases(_) => FrameType::ListDatabases,
            Message::ListCollection(_) => FrameType::ListCollection,
            Message::ResourceList(_) => FrameType::ResourceList,
            Message::CreateUser(_) => FrameType::CreateUser,
            Message::DropUser(_) => FrameType::DropUser,
            Message::SetCredential(_) => FrameType::SetCredential,
            Message::CreateRole(_) => FrameType::CreateRole,
            Message::DropRole(_) => FrameType::DropRole,
            Message::AddRole(_) => FrameType::AddRole,
            Message::RemoveRole(_) => FrameType::RemoveRole,
            Message::Grant(_) => FrameType::Grant,
            Message::Revoke(_) => FrameType::Revoke,
            Message::ListUsers(_) => FrameType::ListUsers,
            Message::UserList(_) => FrameType::UserList,
            Message::ListRoles(_) => FrameType::ListRoles,
            Message::RoleList(_) => FrameType::RoleList,
            Message::ShowPrivileges(_) => FrameType::ShowPrivileges,
            Message::Privileges(_) => FrameType::Privileges,
            Message::ListIndexes(_) => FrameType::ListIndexes,
            Message::IndexList(_) => FrameType::IndexList,
            Message::Validate(_) => FrameType::Validate,
            Message::ValidationReport(_) => FrameType::ValidationReport,
            Message::ReadServerLog(_) => FrameType::ReadServerLog,
            Message::ServerLog(_) => FrameType::ServerLog,
            Message::ReadMetrics(_) => FrameType::ReadMetrics,
            Message::Metrics(_) => FrameType::Metrics,
            Message::ManageSchemas(_) => FrameType::ManageSchemas,
            Message::SchemaState(_) => FrameType::SchemaState,
            Message::DescribeSchema(_) => FrameType::DescribeSchema,
            Message::SchemaOutline(_) => FrameType::SchemaOutline,
            Message::CreateToken(_) => FrameType::CreateToken,
            Message::Token(_) => FrameType::Token,
            Message::RevokeToken(_) => FrameType::RevokeToken,
            Message::CreateRangeIndex(_) => FrameType::CreateRangeIndex,
            Message::DropRangeIndex(_) => FrameType::DropRangeIndex,
            Message::SetCollectionSettings(_) => FrameType::SetCollectionSettings,
            Message::ManageSandbox(_) => FrameType::ManageSandbox,
            Message::SandboxState(_) => FrameType::SandboxState,
            Message::ManageLimits(_) => FrameType::ManageLimits,
            Message::LimitsState(_) => FrameType::LimitsState,
            Message::TransferBackup(_) => FrameType::TransferBackup,
            Message::BackupTransfer(_) => FrameType::BackupTransfer,
            Message::CheckIndexes(_) => FrameType::CheckIndexes,
            Message::IndexesChecked(_) => FrameType::IndexesChecked,
            Message::BackupDatabase(_) => FrameType::BackupDatabase,
            Message::DatabaseBackedUp(_) => FrameType::DatabaseBackedUp,
            Message::ListBackups(_) => FrameType::ListBackups,
            Message::BackupList(_) => FrameType::BackupList,
            Message::RestoreDatabase(_) => FrameType::RestoreDatabase,
            Message::DeleteBackup(_) => FrameType::DeleteBackup,
            Message::DeferValueIndex(_) => FrameType::DeferValueIndex,
            Message::BuildValueIndexes(_) => FrameType::BuildValueIndexes,
            Message::Error(_) => FrameType::Error,
        }
    }

    /// Encodes the message body (the frame payload).
    pub fn encode_payload(&self, buf: &mut Vec<u8>) {
        // Encoding into a Vec cannot run out of capacity, so `encode_raw` is
        // used instead of the fallible `encode`.
        match self {
            Message::Hello(m) => m.encode_raw(buf),
            Message::Welcome(m) => m.encode_raw(buf),
            Message::AuthStart(m) => m.encode_raw(buf),
            Message::AuthChallenge(m) => m.encode_raw(buf),
            Message::AuthResponse(m) => m.encode_raw(buf),
            Message::Ready(m) => m.encode_raw(buf),
            Message::Goodbye(m) => m.encode_raw(buf),
            Message::Execute(m) => m.encode_raw(buf),
            Message::ResultChunk(m) => m.encode_raw(buf),
            Message::ResultEnd(m) => m.encode_raw(buf),
            Message::Cancel(m) => m.encode_raw(buf),
            Message::Transform(m) => m.encode_raw(buf),
            Message::TransformOutput(m) => m.encode_raw(buf),
            Message::TransformMessage(m) => m.encode_raw(buf),
            Message::Begin(m) => m.encode_raw(buf),
            Message::TransactionBegun(m) => m.encode_raw(buf),
            Message::Commit(m) => m.encode_raw(buf),
            Message::Rollback(m) => m.encode_raw(buf),
            Message::CreateDatabase(m) => m.encode_raw(buf),
            Message::DropDatabase(m) => m.encode_raw(buf),
            Message::CreateCollection(m) => m.encode_raw(buf),
            Message::DropCollection(m) => m.encode_raw(buf),
            Message::StoreDocument(m) => m.encode_raw(buf),
            Message::RetrieveDocument(m) => m.encode_raw(buf),
            Message::DeleteDocument(m) => m.encode_raw(buf),
            Message::DocumentData(m) => m.encode_raw(buf),
            Message::ResourceDone(m) => m.encode_raw(buf),
            Message::CompactDatabase(m) => m.encode_raw(buf),
            Message::DatabaseCompacted(m) => m.encode_raw(buf),
            Message::CreateFullTextIndex(m) => m.encode_raw(buf),
            Message::DropFullTextIndex(m) => m.encode_raw(buf),
            Message::ListDatabases(m) => m.encode_raw(buf),
            Message::ListCollection(m) => m.encode_raw(buf),
            Message::ResourceList(m) => m.encode_raw(buf),
            Message::CreateUser(m) => m.encode_raw(buf),
            Message::DropUser(m) => m.encode_raw(buf),
            Message::SetCredential(m) => m.encode_raw(buf),
            Message::CreateRole(m) => m.encode_raw(buf),
            Message::DropRole(m) => m.encode_raw(buf),
            Message::AddRole(m) => m.encode_raw(buf),
            Message::RemoveRole(m) => m.encode_raw(buf),
            Message::Grant(m) => m.encode_raw(buf),
            Message::Revoke(m) => m.encode_raw(buf),
            Message::ListUsers(m) => m.encode_raw(buf),
            Message::UserList(m) => m.encode_raw(buf),
            Message::ListRoles(m) => m.encode_raw(buf),
            Message::RoleList(m) => m.encode_raw(buf),
            Message::ShowPrivileges(m) => m.encode_raw(buf),
            Message::Privileges(m) => m.encode_raw(buf),
            Message::ListIndexes(m) => m.encode_raw(buf),
            Message::IndexList(m) => m.encode_raw(buf),
            Message::Validate(m) => m.encode_raw(buf),
            Message::ValidationReport(m) => m.encode_raw(buf),
            Message::ReadServerLog(m) => m.encode_raw(buf),
            Message::ServerLog(m) => m.encode_raw(buf),
            Message::ReadMetrics(m) => m.encode_raw(buf),
            Message::Metrics(m) => m.encode_raw(buf),
            Message::ManageSchemas(m) => m.encode_raw(buf),
            Message::SchemaState(m) => m.encode_raw(buf),
            Message::DescribeSchema(m) => m.encode_raw(buf),
            Message::SchemaOutline(m) => m.encode_raw(buf),
            Message::CreateToken(m) => m.encode_raw(buf),
            Message::Token(m) => m.encode_raw(buf),
            Message::RevokeToken(m) => m.encode_raw(buf),
            Message::CreateRangeIndex(m) => m.encode_raw(buf),
            Message::DropRangeIndex(m) => m.encode_raw(buf),
            Message::SetCollectionSettings(m) => m.encode_raw(buf),
            Message::ManageSandbox(m) => m.encode_raw(buf),
            Message::SandboxState(m) => m.encode_raw(buf),
            Message::ManageLimits(m) => m.encode_raw(buf),
            Message::LimitsState(m) => m.encode_raw(buf),
            Message::TransferBackup(m) => m.encode_raw(buf),
            Message::BackupTransfer(m) => m.encode_raw(buf),
            Message::CheckIndexes(m) => m.encode_raw(buf),
            Message::IndexesChecked(m) => m.encode_raw(buf),
            Message::BackupDatabase(m) => m.encode_raw(buf),
            Message::DatabaseBackedUp(m) => m.encode_raw(buf),
            Message::ListBackups(m) => m.encode_raw(buf),
            Message::BackupList(m) => m.encode_raw(buf),
            Message::RestoreDatabase(m) => m.encode_raw(buf),
            Message::DeleteBackup(m) => m.encode_raw(buf),
            Message::DeferValueIndex(m) => m.encode_raw(buf),
            Message::BuildValueIndexes(m) => m.encode_raw(buf),
            Message::Error(m) => m.encode_raw(buf),
        }
    }

    /// Length in bytes of the encoded message body.
    pub fn payload_len(&self) -> usize {
        match self {
            Message::Hello(m) => m.encoded_len(),
            Message::Welcome(m) => m.encoded_len(),
            Message::AuthStart(m) => m.encoded_len(),
            Message::AuthChallenge(m) => m.encoded_len(),
            Message::AuthResponse(m) => m.encoded_len(),
            Message::Ready(m) => m.encoded_len(),
            Message::Goodbye(m) => m.encoded_len(),
            Message::Execute(m) => m.encoded_len(),
            Message::ResultChunk(m) => m.encoded_len(),
            Message::ResultEnd(m) => m.encoded_len(),
            Message::Cancel(m) => m.encoded_len(),
            Message::Transform(m) => m.encoded_len(),
            Message::TransformOutput(m) => m.encoded_len(),
            Message::TransformMessage(m) => m.encoded_len(),
            Message::Begin(m) => m.encoded_len(),
            Message::TransactionBegun(m) => m.encoded_len(),
            Message::Commit(m) => m.encoded_len(),
            Message::Rollback(m) => m.encoded_len(),
            Message::CreateDatabase(m) => m.encoded_len(),
            Message::DropDatabase(m) => m.encoded_len(),
            Message::CreateCollection(m) => m.encoded_len(),
            Message::DropCollection(m) => m.encoded_len(),
            Message::StoreDocument(m) => m.encoded_len(),
            Message::RetrieveDocument(m) => m.encoded_len(),
            Message::DeleteDocument(m) => m.encoded_len(),
            Message::DocumentData(m) => m.encoded_len(),
            Message::ResourceDone(m) => m.encoded_len(),
            Message::CompactDatabase(m) => m.encoded_len(),
            Message::DatabaseCompacted(m) => m.encoded_len(),
            Message::CreateFullTextIndex(m) => m.encoded_len(),
            Message::DropFullTextIndex(m) => m.encoded_len(),
            Message::ListDatabases(m) => m.encoded_len(),
            Message::ListCollection(m) => m.encoded_len(),
            Message::ResourceList(m) => m.encoded_len(),
            Message::CreateUser(m) => m.encoded_len(),
            Message::DropUser(m) => m.encoded_len(),
            Message::SetCredential(m) => m.encoded_len(),
            Message::CreateRole(m) => m.encoded_len(),
            Message::DropRole(m) => m.encoded_len(),
            Message::AddRole(m) => m.encoded_len(),
            Message::RemoveRole(m) => m.encoded_len(),
            Message::Grant(m) => m.encoded_len(),
            Message::Revoke(m) => m.encoded_len(),
            Message::ListUsers(m) => m.encoded_len(),
            Message::UserList(m) => m.encoded_len(),
            Message::ListRoles(m) => m.encoded_len(),
            Message::RoleList(m) => m.encoded_len(),
            Message::ShowPrivileges(m) => m.encoded_len(),
            Message::Privileges(m) => m.encoded_len(),
            Message::ListIndexes(m) => m.encoded_len(),
            Message::IndexList(m) => m.encoded_len(),
            Message::Validate(m) => m.encoded_len(),
            Message::ValidationReport(m) => m.encoded_len(),
            Message::ReadServerLog(m) => m.encoded_len(),
            Message::ServerLog(m) => m.encoded_len(),
            Message::ReadMetrics(m) => m.encoded_len(),
            Message::Metrics(m) => m.encoded_len(),
            Message::ManageSchemas(m) => m.encoded_len(),
            Message::SchemaState(m) => m.encoded_len(),
            Message::DescribeSchema(m) => m.encoded_len(),
            Message::SchemaOutline(m) => m.encoded_len(),
            Message::CreateToken(m) => m.encoded_len(),
            Message::Token(m) => m.encoded_len(),
            Message::RevokeToken(m) => m.encoded_len(),
            Message::CreateRangeIndex(m) => m.encoded_len(),
            Message::DropRangeIndex(m) => m.encoded_len(),
            Message::SetCollectionSettings(m) => m.encoded_len(),
            Message::ManageSandbox(m) => m.encoded_len(),
            Message::SandboxState(m) => m.encoded_len(),
            Message::ManageLimits(m) => m.encoded_len(),
            Message::LimitsState(m) => m.encoded_len(),
            Message::TransferBackup(m) => m.encoded_len(),
            Message::BackupTransfer(m) => m.encoded_len(),
            Message::CheckIndexes(m) => m.encoded_len(),
            Message::IndexesChecked(m) => m.encoded_len(),
            Message::BackupDatabase(m) => m.encoded_len(),
            Message::DatabaseBackedUp(m) => m.encoded_len(),
            Message::ListBackups(m) => m.encoded_len(),
            Message::BackupList(m) => m.encoded_len(),
            Message::RestoreDatabase(m) => m.encoded_len(),
            Message::DeleteBackup(m) => m.encoded_len(),
            Message::DeferValueIndex(m) => m.encoded_len(),
            Message::BuildValueIndexes(m) => m.encoded_len(),
            Message::Error(m) => m.encoded_len(),
        }
    }

    /// Decodes a message body of the given frame type.
    pub fn decode_payload(frame_type: u8, payload: &[u8]) -> Result<Message, ProtocolError> {
        let ty = FrameType::try_from(i32::from(frame_type))
            .map_err(|_| ProtocolError::UnknownFrameType(frame_type))?;
        let bad = |e: prost::DecodeError| ProtocolError::Malformed {
            frame_type,
            reason: e.to_string(),
        };
        Ok(match ty {
            FrameType::Unspecified => return Err(ProtocolError::UnknownFrameType(frame_type)),
            FrameType::Hello => Message::Hello(v1::Hello::decode(payload).map_err(bad)?),
            FrameType::Welcome => Message::Welcome(v1::Welcome::decode(payload).map_err(bad)?),
            FrameType::AuthStart => {
                Message::AuthStart(v1::AuthStart::decode(payload).map_err(bad)?)
            }
            FrameType::AuthChallenge => {
                Message::AuthChallenge(v1::AuthChallenge::decode(payload).map_err(bad)?)
            }
            FrameType::AuthResponse => {
                Message::AuthResponse(v1::AuthResponse::decode(payload).map_err(bad)?)
            }
            FrameType::Ready => Message::Ready(v1::Ready::decode(payload).map_err(bad)?),
            FrameType::Goodbye => Message::Goodbye(v1::Goodbye::decode(payload).map_err(bad)?),
            FrameType::Execute => Message::Execute(v1::Execute::decode(payload).map_err(bad)?),
            FrameType::ResultChunk => {
                Message::ResultChunk(v1::ResultChunk::decode(payload).map_err(bad)?)
            }
            FrameType::ResultEnd => {
                Message::ResultEnd(v1::ResultEnd::decode(payload).map_err(bad)?)
            }
            FrameType::Cancel => Message::Cancel(v1::Cancel::decode(payload).map_err(bad)?),
            FrameType::Transform => {
                Message::Transform(v1::Transform::decode(payload).map_err(bad)?)
            }
            FrameType::TransformOutput => {
                Message::TransformOutput(v1::TransformOutput::decode(payload).map_err(bad)?)
            }
            FrameType::TransformMessage => {
                Message::TransformMessage(v1::TransformMessage::decode(payload).map_err(bad)?)
            }
            FrameType::Begin => Message::Begin(v1::Begin::decode(payload).map_err(bad)?),
            FrameType::TransactionBegun => {
                Message::TransactionBegun(v1::TransactionBegun::decode(payload).map_err(bad)?)
            }
            FrameType::Commit => Message::Commit(v1::Commit::decode(payload).map_err(bad)?),
            FrameType::Rollback => Message::Rollback(v1::Rollback::decode(payload).map_err(bad)?),
            FrameType::CreateDatabase => {
                Message::CreateDatabase(v1::CreateDatabase::decode(payload).map_err(bad)?)
            }
            FrameType::DropDatabase => {
                Message::DropDatabase(v1::DropDatabase::decode(payload).map_err(bad)?)
            }
            FrameType::CreateCollection => {
                Message::CreateCollection(v1::CreateCollection::decode(payload).map_err(bad)?)
            }
            FrameType::DropCollection => {
                Message::DropCollection(v1::DropCollection::decode(payload).map_err(bad)?)
            }
            FrameType::StoreDocument => {
                Message::StoreDocument(v1::StoreDocument::decode(payload).map_err(bad)?)
            }
            FrameType::RetrieveDocument => {
                Message::RetrieveDocument(v1::RetrieveDocument::decode(payload).map_err(bad)?)
            }
            FrameType::DeleteDocument => {
                Message::DeleteDocument(v1::DeleteDocument::decode(payload).map_err(bad)?)
            }
            FrameType::DocumentData => {
                Message::DocumentData(v1::DocumentData::decode(payload).map_err(bad)?)
            }
            FrameType::ResourceDone => {
                Message::ResourceDone(v1::ResourceDone::decode(payload).map_err(bad)?)
            }
            FrameType::CompactDatabase => {
                Message::CompactDatabase(v1::CompactDatabase::decode(payload).map_err(bad)?)
            }
            FrameType::CreateFullTextIndex => {
                Message::CreateFullTextIndex(v1::CreateFullTextIndex::decode(payload).map_err(bad)?)
            }
            FrameType::DropFullTextIndex => {
                Message::DropFullTextIndex(v1::DropFullTextIndex::decode(payload).map_err(bad)?)
            }
            FrameType::ListDatabases => {
                Message::ListDatabases(v1::ListDatabases::decode(payload).map_err(bad)?)
            }
            FrameType::ListCollection => {
                Message::ListCollection(v1::ListCollection::decode(payload).map_err(bad)?)
            }
            FrameType::ResourceList => {
                Message::ResourceList(v1::ResourceList::decode(payload).map_err(bad)?)
            }
            FrameType::DatabaseCompacted => {
                Message::DatabaseCompacted(v1::DatabaseCompacted::decode(payload).map_err(bad)?)
            }
            FrameType::CreateUser => {
                Message::CreateUser(v1::CreateUser::decode(payload).map_err(bad)?)
            }
            FrameType::DropUser => Message::DropUser(v1::DropUser::decode(payload).map_err(bad)?),
            FrameType::SetCredential => {
                Message::SetCredential(v1::SetCredential::decode(payload).map_err(bad)?)
            }
            FrameType::CreateRole => {
                Message::CreateRole(v1::CreateRole::decode(payload).map_err(bad)?)
            }
            FrameType::DropRole => Message::DropRole(v1::DropRole::decode(payload).map_err(bad)?),
            FrameType::AddRole => Message::AddRole(v1::AddRole::decode(payload).map_err(bad)?),
            FrameType::RemoveRole => {
                Message::RemoveRole(v1::RemoveRole::decode(payload).map_err(bad)?)
            }
            FrameType::Grant => Message::Grant(v1::Grant::decode(payload).map_err(bad)?),
            FrameType::Revoke => Message::Revoke(v1::Revoke::decode(payload).map_err(bad)?),
            FrameType::ListUsers => {
                Message::ListUsers(v1::ListUsers::decode(payload).map_err(bad)?)
            }
            FrameType::UserList => Message::UserList(v1::UserList::decode(payload).map_err(bad)?),
            FrameType::ListRoles => {
                Message::ListRoles(v1::ListRoles::decode(payload).map_err(bad)?)
            }
            FrameType::RoleList => Message::RoleList(v1::RoleList::decode(payload).map_err(bad)?),
            FrameType::ShowPrivileges => {
                Message::ShowPrivileges(v1::ShowPrivileges::decode(payload).map_err(bad)?)
            }
            FrameType::Privileges => {
                Message::Privileges(v1::Privileges::decode(payload).map_err(bad)?)
            }
            FrameType::ListIndexes => {
                Message::ListIndexes(v1::ListIndexes::decode(payload).map_err(bad)?)
            }
            FrameType::IndexList => {
                Message::IndexList(v1::IndexList::decode(payload).map_err(bad)?)
            }
            FrameType::Validate => Message::Validate(v1::Validate::decode(payload).map_err(bad)?),
            FrameType::ValidationReport => {
                Message::ValidationReport(v1::ValidationReport::decode(payload).map_err(bad)?)
            }
            FrameType::ReadServerLog => {
                Message::ReadServerLog(v1::ReadServerLog::decode(payload).map_err(bad)?)
            }
            FrameType::ServerLog => {
                Message::ServerLog(v1::ServerLog::decode(payload).map_err(bad)?)
            }
            FrameType::ReadMetrics => {
                Message::ReadMetrics(v1::ReadMetrics::decode(payload).map_err(bad)?)
            }
            FrameType::Metrics => Message::Metrics(v1::Metrics::decode(payload).map_err(bad)?),
            FrameType::ManageSchemas => {
                Message::ManageSchemas(v1::ManageSchemas::decode(payload).map_err(bad)?)
            }
            FrameType::SchemaState => {
                Message::SchemaState(v1::SchemaState::decode(payload).map_err(bad)?)
            }
            FrameType::DescribeSchema => {
                Message::DescribeSchema(v1::DescribeSchema::decode(payload).map_err(bad)?)
            }
            FrameType::SchemaOutline => {
                Message::SchemaOutline(v1::SchemaOutline::decode(payload).map_err(bad)?)
            }
            FrameType::CreateToken => {
                Message::CreateToken(v1::CreateToken::decode(payload).map_err(bad)?)
            }
            FrameType::Token => Message::Token(v1::Token::decode(payload).map_err(bad)?),
            FrameType::RevokeToken => {
                Message::RevokeToken(v1::RevokeToken::decode(payload).map_err(bad)?)
            }
            FrameType::CreateRangeIndex => {
                Message::CreateRangeIndex(v1::CreateRangeIndex::decode(payload).map_err(bad)?)
            }
            FrameType::DropRangeIndex => {
                Message::DropRangeIndex(v1::DropRangeIndex::decode(payload).map_err(bad)?)
            }
            FrameType::SetCollectionSettings => Message::SetCollectionSettings(
                v1::SetCollectionSettings::decode(payload).map_err(bad)?,
            ),
            FrameType::ManageSandbox => {
                Message::ManageSandbox(v1::ManageSandbox::decode(payload).map_err(bad)?)
            }
            FrameType::SandboxState => {
                Message::SandboxState(v1::SandboxState::decode(payload).map_err(bad)?)
            }
            FrameType::ManageLimits => {
                Message::ManageLimits(v1::ManageLimits::decode(payload).map_err(bad)?)
            }
            FrameType::LimitsState => {
                Message::LimitsState(v1::LimitsState::decode(payload).map_err(bad)?)
            }
            FrameType::TransferBackup => {
                Message::TransferBackup(v1::TransferBackup::decode(payload).map_err(bad)?)
            }
            FrameType::BackupTransfer => {
                Message::BackupTransfer(v1::BackupTransfer::decode(payload).map_err(bad)?)
            }
            FrameType::CheckIndexes => {
                Message::CheckIndexes(v1::CheckIndexes::decode(payload).map_err(bad)?)
            }
            FrameType::IndexesChecked => {
                Message::IndexesChecked(v1::IndexesChecked::decode(payload).map_err(bad)?)
            }
            FrameType::BackupDatabase => {
                Message::BackupDatabase(v1::BackupDatabase::decode(payload).map_err(bad)?)
            }
            FrameType::DatabaseBackedUp => {
                Message::DatabaseBackedUp(v1::DatabaseBackedUp::decode(payload).map_err(bad)?)
            }
            FrameType::ListBackups => {
                Message::ListBackups(v1::ListBackups::decode(payload).map_err(bad)?)
            }
            FrameType::BackupList => {
                Message::BackupList(v1::BackupList::decode(payload).map_err(bad)?)
            }
            FrameType::RestoreDatabase => {
                Message::RestoreDatabase(v1::RestoreDatabase::decode(payload).map_err(bad)?)
            }
            FrameType::DeleteBackup => {
                Message::DeleteBackup(v1::DeleteBackup::decode(payload).map_err(bad)?)
            }
            FrameType::DeferValueIndex => {
                Message::DeferValueIndex(v1::DeferValueIndex::decode(payload).map_err(bad)?)
            }
            FrameType::BuildValueIndexes => {
                Message::BuildValueIndexes(v1::BuildValueIndexes::decode(payload).map_err(bad)?)
            }
            FrameType::Error => Message::Error(v1::Error::decode(payload).map_err(bad)?),
        })
    }
}

/// One protocol frame: header fields plus a message.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Correlates responses with requests. 0 for session frames.
    pub request_id: u32,
    /// Frame flags. Reserved in protocol 1.x; must be 0.
    pub flags: u8,
    /// The message body.
    pub message: Message,
}

impl Frame {
    /// Creates a frame with no flags set.
    pub fn new(request_id: u32, message: Message) -> Frame {
        Frame {
            request_id,
            flags: 0,
            message,
        }
    }

    /// Appends the encoded frame to `buf`.
    ///
    /// Fails if the payload is larger than `max_payload` (the limit the peer
    /// announced).
    pub fn encode(&self, buf: &mut Vec<u8>, max_payload: u32) -> Result<(), ProtocolError> {
        let payload_len = self.message.payload_len();
        if payload_len > max_payload as usize {
            return Err(ProtocolError::FrameTooLarge {
                len: payload_len,
                max: max_payload,
            });
        }
        // payload_len <= max_payload <= u32::MAX, and a peer limit leaves room
        // for the header in practice; still guard the addition.
        let length =
            u32::try_from(payload_len + HEADER_LEN).map_err(|_| ProtocolError::FrameTooLarge {
                len: payload_len,
                max: max_payload,
            })?;
        buf.reserve(LENGTH_PREFIX_LEN + HEADER_LEN + payload_len);
        buf.extend_from_slice(&length.to_be_bytes());
        // FrameType values are defined in 0..=127, so they fit in a u8.
        buf.push(self.message.frame_type() as u8);
        buf.push(self.flags);
        buf.extend_from_slice(&self.request_id.to_be_bytes());
        self.message.encode_payload(buf);
        Ok(())
    }

    /// Encodes the frame into a new buffer.
    pub fn to_bytes(&self, max_payload: u32) -> Result<Vec<u8>, ProtocolError> {
        let mut buf = Vec::new();
        self.encode(&mut buf, max_payload)?;
        Ok(buf)
    }

    /// Decodes one frame from the start of `buf`.
    ///
    /// Returns `Ok(None)` if `buf` does not yet hold a whole frame, otherwise
    /// the frame and the number of bytes it used. Fails on a frame whose
    /// payload exceeds `max_payload`, as soon as its length prefix is read.
    pub fn decode(buf: &[u8], max_payload: u32) -> Result<Option<(Frame, usize)>, ProtocolError> {
        let Some(prefix) = buf.get(..LENGTH_PREFIX_LEN) else {
            return Ok(None);
        };
        let mut len_bytes = [0u8; LENGTH_PREFIX_LEN];
        len_bytes.copy_from_slice(prefix);
        let length = u32::from_be_bytes(len_bytes) as usize;
        if length < HEADER_LEN {
            return Err(ProtocolError::ShortFrame(length));
        }
        let payload_len = length - HEADER_LEN;
        if payload_len > max_payload as usize {
            return Err(ProtocolError::FrameTooLarge {
                len: payload_len,
                max: max_payload,
            });
        }
        let total = LENGTH_PREFIX_LEN + length;
        let Some(frame) = buf.get(LENGTH_PREFIX_LEN..total) else {
            return Ok(None);
        };
        let frame_type = frame[0];
        let flags = frame[1];
        if flags != 0 {
            return Err(ProtocolError::ReservedFlags(flags));
        }
        let mut id_bytes = [0u8; 4];
        id_bytes.copy_from_slice(&frame[2..HEADER_LEN]);
        let request_id = u32::from_be_bytes(id_bytes);
        let message = Message::decode_payload(frame_type, &frame[HEADER_LEN..])?;
        Ok(Some((
            Frame {
                request_id,
                flags,
                message,
            },
            total,
        )))
    }
}

/// Picks the protocol version for a connection from the client's `Hello`.
///
/// `server` lists the versions the server supports, one entry per major with
/// its highest minor. The result is the highest common major, at the lower
/// of the two minors, or `None` if no major is shared.
pub fn negotiate_version(
    client: &[v1::ProtocolVersion],
    server: &[v1::ProtocolVersion],
) -> Option<v1::ProtocolVersion> {
    server
        .iter()
        .filter_map(|s| {
            client
                .iter()
                .filter(|c| c.major == s.major)
                .map(|c| c.minor)
                .max()
                .map(|minor| v1::ProtocolVersion {
                    major: s.major,
                    minor: minor.min(s.minor),
                })
        })
        .max_by_key(|v| (v.major, v.minor))
}

/// Errors from encoding or decoding frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    /// The length prefix is smaller than the frame header.
    ShortFrame(usize),
    /// The payload is larger than the negotiated limit.
    FrameTooLarge {
        /// Payload length in bytes.
        len: usize,
        /// The limit in force.
        max: u32,
    },
    /// The type byte names no known message.
    UnknownFrameType(u8),
    /// A reserved flag bit is set.
    ReservedFlags(u8),
    /// The payload is not a valid encoding of the message for its type.
    Malformed {
        /// The frame's type byte.
        frame_type: u8,
        /// Decoder message.
        reason: String,
    },
}

impl ProtocolError {
    /// The Urdr error code (in the `urn:urdr:errors` namespace) a server
    /// reports for this error.
    pub fn code(&self) -> &'static str {
        match self {
            ProtocolError::ShortFrame(_) | ProtocolError::Malformed { .. } => "PROT0002",
            ProtocolError::FrameTooLarge { .. } => "PROT0004",
            ProtocolError::UnknownFrameType(_) | ProtocolError::ReservedFlags(_) => "PROT0003",
        }
    }
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProtocolError::ShortFrame(len) => {
                write!(
                    f,
                    "frame length {len} is shorter than the {HEADER_LEN}-byte header"
                )
            }
            ProtocolError::FrameTooLarge { len, max } => {
                write!(
                    f,
                    "frame payload of {len} bytes exceeds the limit of {max} bytes"
                )
            }
            ProtocolError::UnknownFrameType(t) => write!(f, "unknown frame type {t}"),
            ProtocolError::ReservedFlags(flags) => {
                write!(f, "reserved frame flags set: {flags:#04x}")
            }
            ProtocolError::Malformed { frame_type, reason } => {
                write!(f, "malformed payload for frame type {frame_type}: {reason}")
            }
        }
    }
}

impl std::error::Error for ProtocolError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u32, minor: u32) -> v1::ProtocolVersion {
        v1::ProtocolVersion { major, minor }
    }

    #[test]
    fn negotiates_highest_common_version() {
        assert_eq!(negotiate_version(&[v(1, 3)], &[v(1, 0)]), Some(v(1, 0)));
        assert_eq!(negotiate_version(&[v(1, 0)], &[v(1, 2)]), Some(v(1, 0)));
        assert_eq!(
            negotiate_version(&[v(1, 4), v(2, 1)], &[v(1, 2), v(2, 0)]),
            Some(v(2, 0))
        );
        assert_eq!(negotiate_version(&[v(2, 0)], &[v(1, 0)]), None);
        assert_eq!(negotiate_version(&[], &[v(1, 0)]), None);
    }

    #[test]
    fn partial_frames_need_more_bytes() {
        let frame = Frame::new(
            7,
            Message::ResultEnd(v1::ResultEnd {
                item_count: 3,
                elapsed_micros: 10,
                documents_changed: 0,
            }),
        );
        let bytes = frame.to_bytes(DEFAULT_MAX_FRAME_SIZE).expect("encodes");
        for cut in 0..bytes.len() {
            assert_eq!(
                Frame::decode(&bytes[..cut], DEFAULT_MAX_FRAME_SIZE),
                Ok(None)
            );
        }
        let mut extra = bytes.clone();
        extra.extend_from_slice(&[0xde, 0xad]);
        assert_eq!(
            Frame::decode(&extra, DEFAULT_MAX_FRAME_SIZE),
            Ok(Some((frame, bytes.len())))
        );
    }

    #[test]
    fn rejects_bad_headers() {
        assert_eq!(
            Frame::decode(&[0, 0, 0, 5, 1, 0, 0, 0, 0], DEFAULT_MAX_FRAME_SIZE),
            Err(ProtocolError::ShortFrame(5))
        );
        assert_eq!(
            Frame::decode(&[0, 0, 0, 6, 200, 0, 0, 0, 0, 0], DEFAULT_MAX_FRAME_SIZE),
            Err(ProtocolError::UnknownFrameType(200))
        );
        assert_eq!(
            Frame::decode(&[0, 0, 0, 6, 0, 0, 0, 0, 0, 0], DEFAULT_MAX_FRAME_SIZE),
            Err(ProtocolError::UnknownFrameType(0))
        );
        assert_eq!(
            Frame::decode(&[0, 0, 0, 6, 19, 1, 0, 0, 0, 0], DEFAULT_MAX_FRAME_SIZE),
            Err(ProtocolError::ReservedFlags(1))
        );
        // Too large is reported from the prefix alone, before the body arrives.
        assert_eq!(
            Frame::decode(&[0, 1, 0, 7], HANDSHAKE_MAX_FRAME_SIZE),
            Err(ProtocolError::FrameTooLarge {
                len: 65537,
                max: HANDSHAKE_MAX_FRAME_SIZE
            })
        );
    }

    #[test]
    fn rejects_malformed_payload() {
        // Field 1 of Hello is a message; a truncated length-delimited field.
        let err = Frame::decode(
            &[0, 0, 0, 8, 1, 0, 0, 0, 0, 0, 0x0a, 0x05],
            DEFAULT_MAX_FRAME_SIZE,
        );
        assert!(matches!(
            err,
            Err(ProtocolError::Malformed { frame_type: 1, .. })
        ));
    }

    #[test]
    fn refuses_to_encode_oversized_frames() {
        let frame = Frame::new(
            1,
            Message::AuthChallenge(v1::AuthChallenge { data: vec![0; 100] }),
        );
        assert!(matches!(
            frame.to_bytes(50),
            Err(ProtocolError::FrameTooLarge { max: 50, .. })
        ));
    }
}
