//! Reads `spec/protocol/test-vectors/v1.json`. Shared by the vector test and
//! the `gen-vectors` example.
#![allow(dead_code)]

use std::path::PathBuf;

use serde_json::Value;
use urdr_protocol::{Message, v1};

pub fn vectors_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/protocol/test-vectors/v1.json")
}

pub fn load() -> Value {
    let text = std::fs::read_to_string(vectors_path()).expect("read test vectors");
    serde_json::from_str(&text).expect("test vectors are JSON")
}

/// Builds the message a vector describes from its proto3 JSON form.
pub fn message_from_json(type_name: &str, json: &Value) -> Message {
    fn de<T: serde::de::DeserializeOwned>(json: &Value) -> T {
        serde_json::from_value(json.clone()).expect("message matches the schema")
    }
    let ty = v1::FrameType::from_str_name(type_name).expect("known frame type name");
    match ty {
        v1::FrameType::Hello => Message::Hello(de(json)),
        v1::FrameType::Welcome => Message::Welcome(de(json)),
        v1::FrameType::AuthStart => Message::AuthStart(de(json)),
        v1::FrameType::AuthChallenge => Message::AuthChallenge(de(json)),
        v1::FrameType::AuthResponse => Message::AuthResponse(de(json)),
        v1::FrameType::Ready => Message::Ready(de(json)),
        v1::FrameType::Goodbye => Message::Goodbye(de(json)),
        v1::FrameType::Execute => Message::Execute(de(json)),
        v1::FrameType::ResultChunk => Message::ResultChunk(de(json)),
        v1::FrameType::ResultEnd => Message::ResultEnd(de(json)),
        v1::FrameType::Cancel => Message::Cancel(de(json)),
        v1::FrameType::Transform => Message::Transform(de(json)),
        v1::FrameType::TransformOutput => Message::TransformOutput(de(json)),
        v1::FrameType::TransformMessage => Message::TransformMessage(de(json)),
        v1::FrameType::Begin => Message::Begin(de(json)),
        v1::FrameType::TransactionBegun => Message::TransactionBegun(de(json)),
        v1::FrameType::Commit => Message::Commit(de(json)),
        v1::FrameType::Rollback => Message::Rollback(de(json)),
        v1::FrameType::CreateDatabase => Message::CreateDatabase(de(json)),
        v1::FrameType::DropDatabase => Message::DropDatabase(de(json)),
        v1::FrameType::CreateCollection => Message::CreateCollection(de(json)),
        v1::FrameType::DropCollection => Message::DropCollection(de(json)),
        v1::FrameType::StoreDocument => Message::StoreDocument(de(json)),
        v1::FrameType::RetrieveDocument => Message::RetrieveDocument(de(json)),
        v1::FrameType::DeleteDocument => Message::DeleteDocument(de(json)),
        v1::FrameType::DocumentData => Message::DocumentData(de(json)),
        v1::FrameType::ResourceDone => Message::ResourceDone(de(json)),
        v1::FrameType::CompactDatabase => Message::CompactDatabase(de(json)),
        v1::FrameType::DatabaseCompacted => Message::DatabaseCompacted(de(json)),
        v1::FrameType::CreateFullTextIndex => Message::CreateFullTextIndex(de(json)),
        v1::FrameType::DropFullTextIndex => Message::DropFullTextIndex(de(json)),
        v1::FrameType::ListDatabases => Message::ListDatabases(de(json)),
        v1::FrameType::ListCollection => Message::ListCollection(de(json)),
        v1::FrameType::ResourceList => Message::ResourceList(de(json)),
        v1::FrameType::CreateUser => Message::CreateUser(de(json)),
        v1::FrameType::DropUser => Message::DropUser(de(json)),
        v1::FrameType::SetCredential => Message::SetCredential(de(json)),
        v1::FrameType::CreateRole => Message::CreateRole(de(json)),
        v1::FrameType::DropRole => Message::DropRole(de(json)),
        v1::FrameType::AddRole => Message::AddRole(de(json)),
        v1::FrameType::RemoveRole => Message::RemoveRole(de(json)),
        v1::FrameType::Grant => Message::Grant(de(json)),
        v1::FrameType::Revoke => Message::Revoke(de(json)),
        v1::FrameType::ListUsers => Message::ListUsers(de(json)),
        v1::FrameType::UserList => Message::UserList(de(json)),
        v1::FrameType::ListRoles => Message::ListRoles(de(json)),
        v1::FrameType::RoleList => Message::RoleList(de(json)),
        v1::FrameType::ShowPrivileges => Message::ShowPrivileges(de(json)),
        v1::FrameType::Privileges => Message::Privileges(de(json)),
        v1::FrameType::ListIndexes => Message::ListIndexes(de(json)),
        v1::FrameType::IndexList => Message::IndexList(de(json)),
        v1::FrameType::Validate => Message::Validate(de(json)),
        v1::FrameType::ValidationReport => Message::ValidationReport(de(json)),
        v1::FrameType::ReadServerLog => Message::ReadServerLog(de(json)),
        v1::FrameType::ReadMetrics => Message::ReadMetrics(de(json)),
        v1::FrameType::Metrics => Message::Metrics(de(json)),
        v1::FrameType::ManageSchemas => Message::ManageSchemas(de(json)),
        v1::FrameType::SchemaState => Message::SchemaState(de(json)),
        v1::FrameType::DescribeSchema => Message::DescribeSchema(de(json)),
        v1::FrameType::SchemaOutline => Message::SchemaOutline(de(json)),
        v1::FrameType::CreateToken => Message::CreateToken(de(json)),
        v1::FrameType::Token => Message::Token(de(json)),
        v1::FrameType::RevokeToken => Message::RevokeToken(de(json)),
        v1::FrameType::CreateRangeIndex => Message::CreateRangeIndex(de(json)),
        v1::FrameType::DropRangeIndex => Message::DropRangeIndex(de(json)),
        v1::FrameType::SetCollectionSettings => Message::SetCollectionSettings(de(json)),
        v1::FrameType::ServerLog => Message::ServerLog(de(json)),
        v1::FrameType::BackupDatabase => Message::BackupDatabase(de(json)),
        v1::FrameType::DatabaseBackedUp => Message::DatabaseBackedUp(de(json)),
        v1::FrameType::ListBackups => Message::ListBackups(de(json)),
        v1::FrameType::BackupList => Message::BackupList(de(json)),
        v1::FrameType::RestoreDatabase => Message::RestoreDatabase(de(json)),
        v1::FrameType::DeleteBackup => Message::DeleteBackup(de(json)),
        v1::FrameType::DeferValueIndex => Message::DeferValueIndex(de(json)),
        v1::FrameType::BuildValueIndexes => Message::BuildValueIndexes(de(json)),
        v1::FrameType::ManageSandbox => Message::ManageSandbox(de(json)),
        v1::FrameType::SandboxState => Message::SandboxState(de(json)),
        v1::FrameType::ManageLimits => Message::ManageLimits(de(json)),
        v1::FrameType::LimitsState => Message::LimitsState(de(json)),
        v1::FrameType::TransferBackup => Message::TransferBackup(de(json)),
        v1::FrameType::BackupTransfer => Message::BackupTransfer(de(json)),
        v1::FrameType::CheckIndexes => Message::CheckIndexes(de(json)),
        v1::FrameType::IndexesChecked => Message::IndexesChecked(de(json)),
        v1::FrameType::Error => Message::Error(de(json)),
        v1::FrameType::Unspecified => panic!("vector uses FRAME_TYPE_UNSPECIFIED"),
    }
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(hex: &str) -> Vec<u8> {
    assert!(hex.len() % 2 == 0, "odd-length hex");
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex digit"))
        .collect()
}
