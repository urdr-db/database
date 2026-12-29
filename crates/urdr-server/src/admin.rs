//! Users, roles and grants on the wire (spec/protocol §4b): conversions
//! between protocol messages and engine types.

use urdr_engine::{
    BackupInfo, CheckedIndex, CollectionIndexes, EngineError, ErrorCode, Grant, IndexReport,
    IssueSeverity, KeyField, KeyType, OutlineName, Privilege, ResourceInfo, ResourceKind,
    SchemaDescription, SchemaLanguage, ScramCredential, ServerPrivilege, UserInfo,
    ValidationReport, ValidationStatus,
};
use urdr_protocol::{Message, v1};

use crate::backend::{Holder, UserCommand};

fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::new(ErrorCode::RES0003, message)
}

/// The command a request asks for, or `None` if `message` is not one of
/// the user-changing requests.
pub(crate) fn command(message: Message) -> Option<Result<UserCommand, EngineError>> {
    Some(match message {
        Message::CreateUser(m) => {
            credential(m.credential).map(|credential| UserCommand::CreateUser {
                name: m.name,
                credential,
            })
        }
        Message::DropUser(m) => Ok(UserCommand::DropUser(m.name)),
        Message::SetCredential(m) => {
            credential(m.credential).map(|credential| UserCommand::SetCredential {
                name: m.name,
                credential,
            })
        }
        Message::CreateRole(m) => Ok(UserCommand::CreateRole(m.name)),
        Message::DropRole(m) => Ok(UserCommand::DropRole(m.name)),
        Message::AddRole(m) => Ok(UserCommand::AddRole {
            user: m.user,
            role: m.role,
        }),
        Message::RemoveRole(m) => Ok(UserCommand::RemoveRole {
            user: m.user,
            role: m.role,
        }),
        Message::Grant(m) => holder_and_grant(
            m.holder.map(|h| match h {
                v1::grant::Holder::Role(r) => Holder::Role(r),
                v1::grant::Holder::User(u) => Holder::User(u),
            }),
            m.grant,
        )
        .map(|(holder, grant)| UserCommand::Grant { holder, grant }),
        Message::Revoke(m) => holder_and_grant(
            m.holder.map(|h| match h {
                v1::revoke::Holder::Role(r) => Holder::Role(r),
                v1::revoke::Holder::User(u) => Holder::User(u),
            }),
            m.grant,
        )
        .map(|(holder, grant)| UserCommand::Revoke { holder, grant }),
        _ => return None,
    })
}

fn credential(c: Option<v1::ScramCredential>) -> Result<ScramCredential, EngineError> {
    let c = c.ok_or_else(|| invalid("the request carries no credential"))?;
    ScramCredential::from_parts(c.iterations, &c.salt, &c.stored_key, &c.server_key).map_err(|_| {
        invalid(
            "invalid SCRAM credential: it needs at least 4096 iterations, \
                 a salt of 16 to 1024 bytes and 32-byte keys",
        )
    })
}

fn holder_and_grant(
    holder: Option<Holder>,
    grant: Option<v1::PermissionGrant>,
) -> Result<(Holder, Grant), EngineError> {
    let holder = holder.ok_or_else(|| invalid("the request names no role or user"))?;
    let grant = grant.ok_or_else(|| invalid("the request carries no grant"))?;
    Ok((holder, from_wire(&grant)?))
}

/// A grant from its wire form; the fields that are set give its scope.
pub(crate) fn from_wire(g: &v1::PermissionGrant) -> Result<Grant, EngineError> {
    use v1::Privilege as P;
    let privilege = P::try_from(g.privilege).unwrap_or(P::Unspecified);
    let data = |p| match (g.database.is_empty(), g.collection.is_empty()) {
        (false, true) => Ok(Grant::Database {
            database: g.database.clone(),
            privilege: p,
        }),
        (false, false) => Ok(Grant::Collection {
            database: g.database.clone(),
            collection: g.collection.clone(),
            privilege: p,
        }),
        _ => Err(invalid(
            "read, write and manage need a database, and a collection only with it",
        )),
    };
    let server = |p| {
        if g.database.is_empty() && g.collection.is_empty() {
            Ok(Grant::Server { privilege: p })
        } else {
            Err(invalid(
                "create-database, manage-users, files, network and processes apply to the whole server",
            ))
        }
    };
    match privilege {
        P::Read => data(Privilege::Read),
        P::Write => data(Privilege::Write),
        P::Manage => data(Privilege::Manage),
        P::CreateDatabase => server(ServerPrivilege::CreateDatabase),
        P::ManageUsers => server(ServerPrivilege::ManageUsers),
        P::Files => server(ServerPrivilege::Files),
        P::Network => server(ServerPrivilege::Network),
        P::Processes => server(ServerPrivilege::Processes),
        P::Unspecified => Err(invalid("the grant names no privilege")),
    }
}

/// The wire form of a grant.
pub(crate) fn to_wire(g: &Grant) -> v1::PermissionGrant {
    use v1::Privilege as P;
    let data = |p: &Privilege| match p {
        Privilege::Read => P::Read,
        Privilege::Write => P::Write,
        Privilege::Manage => P::Manage,
    };
    let (privilege, database, collection) = match g {
        Grant::Server { privilege } => (
            match privilege {
                ServerPrivilege::CreateDatabase => P::CreateDatabase,
                ServerPrivilege::ManageUsers => P::ManageUsers,
                ServerPrivilege::Files => P::Files,
                ServerPrivilege::Network => P::Network,
                ServerPrivilege::Processes => P::Processes,
            },
            String::new(),
            String::new(),
        ),
        Grant::Database {
            database,
            privilege,
        } => (data(privilege), database.clone(), String::new()),
        Grant::Collection {
            database,
            collection,
            privilege,
        } => (data(privilege), database.clone(), collection.clone()),
    };
    v1::PermissionGrant {
        privilege: privilege.into(),
        database,
        collection,
    }
}

/// `UserList` frames for `users`, each at most about `budget` bytes.
pub(crate) fn user_lists(users: &[UserInfo], budget: usize) -> Vec<Message> {
    let items = users.iter().map(|u| v1::UserInfo {
        name: u.name.clone(),
        roles: u.roles.clone(),
        grants: u.grants.iter().map(to_wire).collect(),
    });
    split(items, budget, |users| {
        Message::UserList(v1::UserList { users })
    })
}

/// `RoleList` frames for `roles`, each at most about `budget` bytes.
pub(crate) fn role_lists(roles: &[(String, Vec<Grant>)], budget: usize) -> Vec<Message> {
    let items = roles.iter().map(|(name, grants)| v1::RoleInfo {
        name: name.clone(),
        grants: grants.iter().map(to_wire).collect(),
    });
    split(items, budget, |roles| {
        Message::RoleList(v1::RoleList { roles })
    })
}

/// `Privileges` frames for `user`: the name and roles in the first, the
/// grants split so each frame is at most about `budget` bytes.
pub(crate) fn privilege_lists(
    user: &str,
    roles: Vec<String>,
    grants: &[Grant],
    budget: usize,
) -> Vec<Message> {
    let head: usize = user.len() + roles.iter().map(|r| r.len() + 6).sum::<usize>();
    let mut frames = split(
        grants.iter().map(to_wire),
        budget.saturating_sub(head).max(1),
        |grants| {
            Message::Privileges(v1::Privileges {
                grants,
                ..Default::default()
            })
        },
    );
    if let Some(Message::Privileges(first)) = frames.first_mut() {
        first.user = user.to_owned();
        first.roles = roles;
    }
    frames
}

/// `BackupList` frames for `backups`, each at most about `budget` bytes.
pub(crate) fn backup_lists(backups: &[BackupInfo], budget: usize) -> Vec<Message> {
    split(backups.iter().map(backup_to_wire), budget, |backups| {
        Message::BackupList(v1::BackupList { backups })
    })
}

/// The schema sites and copies as one `SchemaState` (spec/protocol §4d).
pub(crate) fn sandbox_state(list: urdr_engine::SandboxList) -> Message {
    let folders = |f: Vec<urdr_engine::OpenFolder>| {
        f.into_iter()
            .map(|f| v1::OpenFolder {
                path: f.path.to_string_lossy().into_owned(),
                writable: f.writable,
            })
            .collect()
    };
    Message::SandboxState(v1::SandboxState {
        folder_roots: list
            .folder_roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        fixed_folders: folders(list.fixed_folders),
        added_folders: folders(list.added_folders),
        fixed_hosts: list.fixed_hosts,
        added_hosts: list.added_hosts,
    })
}

/// The limit administrators set as one `LimitsState` (spec/protocol §4d).
pub(crate) fn limits_state(state: urdr_engine::QueryCoresState) -> Message {
    let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let set = |n: Option<std::num::NonZeroUsize>| n.map_or(0, |n| number(n.get()));
    Message::LimitsState(v1::LimitsState {
        query_cores: number(state.in_force),
        configured_query_cores: set(state.configured),
        kept_query_cores: set(state.kept),
        default_query_cores: number(state.default),
        most_query_cores: number(state.most),
    })
}

pub(crate) fn schema_state(
    sites: urdr_engine::SchemaSiteList,
    copies: &[urdr_engine::CachedSchema],
) -> Message {
    let millis = |t: std::time::SystemTime| {
        t.duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
    };
    Message::SchemaState(v1::SchemaState {
        fixed_sites: sites.fixed,
        added_sites: sites.added,
        copies: copies
            .iter()
            .map(|c| v1::SchemaCopy {
                url: c.url.clone(),
                source: c.source.clone(),
                bytes: c.bytes,
                fetched_millis: millis(c.fetched),
                plain_http: c.plain_http,
            })
            .collect(),
    })
}

/// The server log's entries as `ServerLog` frames (spec/protocol §4d),
/// each carrying `last_id`.
pub(crate) fn server_log_frames(
    entries: Vec<v1::ServerLogEntry>,
    last_id: u64,
    budget: usize,
) -> Vec<Message> {
    split(entries.into_iter(), budget, |entries| {
        Message::ServerLog(v1::ServerLog { entries, last_id })
    })
}

/// What a `TransferBackup` asks; a READ asks for at most `budget` bytes,
/// which fit in one frame to the client.
pub(crate) fn backup_transfer_command(
    m: v1::TransferBackup,
    budget: usize,
) -> Result<crate::backend::BackupTransferCommand, EngineError> {
    use crate::backend::BackupTransferCommand as C;
    use v1::BackupTransferAction as A;
    let v1::TransferBackup {
        action,
        database,
        id,
        path,
        offset,
        length,
        upload,
        data,
        files,
    } = m;
    Ok(match A::try_from(action) {
        Ok(A::ListFiles) => C::ListFiles { database, id },
        Ok(A::Read) => C::Read {
            database,
            id,
            path,
            offset,
            length: usize::try_from(length).unwrap_or(usize::MAX).min(budget),
        },
        Ok(A::StartUpload) => C::StartUpload { database },
        Ok(A::Write) => C::Write {
            database,
            upload,
            path,
            offset,
            data,
        },
        Ok(A::FinishUpload) => C::FinishUpload {
            database,
            upload,
            files: files
                .into_iter()
                .map(|f| urdr_engine::BackupFile {
                    path: f.path,
                    size: f.size,
                })
                .collect(),
        },
        Ok(A::CancelUpload) => C::CancelUpload { database, upload },
        Ok(A::Unspecified) | Err(_) => {
            return Err(EngineError::new(
                ErrorCode::RES0003,
                "TransferBackup needs an action",
            ));
        }
    })
}

/// A transfer's answer as `BackupTransfer` on the wire.
pub(crate) fn backup_transfer(answer: crate::backend::BackupTransferAnswer) -> Message {
    use crate::backend::BackupTransferAnswer as A;
    let mut out = v1::BackupTransfer::default();
    match answer {
        A::Files(files) => {
            out.files = files
                .into_iter()
                .map(|f| v1::BackupFile {
                    path: f.path,
                    size: f.size,
                })
                .collect();
        }
        A::Data(data) => out.data = data,
        A::Upload(token) => out.upload = token,
        A::Backup(b) => out.backup = Some(backup_to_wire(&b)),
        A::Done => {}
    }
    Message::BackupTransfer(out)
}

/// Problems, and names of waiting collections, that one `IndexesChecked`
/// lists at most.
const LISTED: usize = 1000;

/// What a check of a database's indexes found, as `IndexesChecked`: as
/// many of the problems as fit in about `budget` bytes, and how many there
/// are.
pub(crate) fn indexes_checked(
    report: IndexReport,
    elapsed_micros: u64,
    budget: usize,
) -> v1::IndexesChecked {
    let problem_count = report.problems.len() as u64;
    let waiting_count = report.waiting.len() as u64;
    let problems = report.problems.into_iter().map(|p| v1::IndexProblem {
        kind: match p.kind {
            CheckedIndex::Document => v1::CheckedIndex::Document,
            CheckedIndex::Paths => v1::CheckedIndex::Paths,
            CheckedIndex::Values => v1::CheckedIndex::Values,
            CheckedIndex::Range => v1::CheckedIndex::Range,
            CheckedIndex::FullText => v1::CheckedIndex::FullText,
        } as i32,
        index: p.index,
        collection: p.collection,
        document: p.document,
        expected: p.expected,
        stored: p.stored,
        detail: p.detail,
    });
    v1::IndexesChecked {
        documents: report.documents,
        entries: report.entries,
        problems: first_of(problems, budget / 2, prost::Message::encoded_len),
        problem_count,
        waiting: first_of(report.waiting.into_iter(), budget / 2, String::len),
        waiting_count,
        elapsed_micros,
    }
}

/// The first of `items` that fit in about `budget` bytes, at least one and
/// at most [`LISTED`].
fn first_of<T>(
    items: impl Iterator<Item = T>,
    budget: usize,
    size: impl Fn(&T) -> usize,
) -> Vec<T> {
    let mut bytes = 0;
    items
        .take(LISTED)
        .enumerate()
        .take_while(|(i, item)| {
            // A few bytes for the field's tag and length.
            bytes += size(item) + 8;
            *i == 0 || bytes <= budget
        })
        .map(|(_, item)| item)
        .collect()
}

/// A backup as `BackupInfo` on the wire (spec/protocol §4c).
pub(crate) fn backup_to_wire(b: &BackupInfo) -> v1::BackupInfo {
    v1::BackupInfo {
        database: b.database.clone(),
        id: b.id.clone(),
        created_unix_millis: b.created_unix_millis,
        records: b.records,
        bytes: b.bytes,
    }
}

/// `ResourceList` frames for `databases`, each at most about `budget`
/// bytes.
pub(crate) fn database_lists(databases: Vec<String>, budget: usize) -> Vec<Message> {
    split_strings(databases, budget, |databases| {
        Message::ResourceList(v1::ResourceList {
            databases,
            ..Default::default()
        })
    })
}

/// `ResourceList` frames for one collection's listing: the
/// sub-collections first, then the documents, each frame at most about
/// `budget` bytes.
pub(crate) fn collection_lists(
    collections: Vec<String>,
    resources: &[ResourceInfo],
    budget: usize,
) -> Vec<Message> {
    let mut out = Vec::new();
    if !collections.is_empty() || resources.is_empty() {
        out = split_strings(collections, budget, |collections| {
            Message::ResourceList(v1::ResourceList {
                collections,
                ..Default::default()
            })
        });
    }
    if !resources.is_empty() {
        out.extend(split(
            resources.iter().map(resource_to_wire),
            budget,
            |resources| {
                Message::ResourceList(v1::ResourceList {
                    resources,
                    ..Default::default()
                })
            },
        ));
    }
    out
}

/// `IndexList` frames for `collections`, each at most about `budget`
/// bytes (decision `list-indexes`).
pub(crate) fn index_lists(collections: &[CollectionIndexes], budget: usize) -> Vec<Message> {
    let items = collections.iter().map(|c| v1::CollectionIndexes {
        collection: c.collection.clone(),
        value_index: c.value_index,
        value_index_deferred: c.value_index_deferred,
        full_text: c
            .full_text
            .iter()
            .map(|(name, spec)| v1::FullTextIndexInfo {
                name: name.clone(),
                units: spec.units.clone(),
                inline: spec.inline.clone(),
                replace_inline: spec.replace_inline,
                skip: spec.skip.clone(),
                language: spec.language.clone(),
                no_latin_rules: spec.no_latin_rules,
                lemmas: spec.lemmas,
            })
            .collect(),
        range: c
            .range
            .iter()
            .map(|r| v1::RangeIndexInfo {
                name: r.name.clone(),
                target: r.target.clone(),
                fields: r.fields.iter().map(range_field_to_wire).collect(),
            })
            .collect(),
    });
    split(items, budget, |collections| {
        Message::IndexList(v1::IndexList { collections })
    })
}

/// A range index key field as `CreateRangeIndex` and `IndexList` write it.
pub(crate) fn range_field_to_wire(f: &KeyField) -> v1::RangeKeyField {
    let (ty, collation) = match &f.ty {
        KeyType::String { collation } => (
            v1::RangeKeyType::String,
            collation.clone().unwrap_or_default(),
        ),
        KeyType::Integer => (v1::RangeKeyType::Integer, String::new()),
        KeyType::Decimal => (v1::RangeKeyType::Decimal, String::new()),
        KeyType::Double => (v1::RangeKeyType::Double, String::new()),
        KeyType::Date => (v1::RangeKeyType::Date, String::new()),
        KeyType::DateTime => (v1::RangeKeyType::DateTime, String::new()),
        KeyType::Boolean => (v1::RangeKeyType::Boolean, String::new()),
    };
    v1::RangeKeyField {
        expr: f.expr.clone(),
        r#type: ty as i32,
        collation,
    }
}

/// The key fields of a `CreateRangeIndex`: `urdr:INDX0001` for none, an
/// unknown type, or a collation on a field that is not a string.
pub(crate) fn range_fields(fields: Vec<v1::RangeKeyField>) -> Result<Vec<KeyField>, EngineError> {
    let bad = |m: String| EngineError::new(ErrorCode::INDX0001, m);
    if fields.is_empty() {
        return Err(bad("a range index needs at least one key field".into()));
    }
    fields
        .into_iter()
        .enumerate()
        .map(|(i, f)| {
            let n = i + 1;
            if f.expr.trim().is_empty() {
                return Err(bad(format!("key field {n} has no expression")));
            }
            let ty = match v1::RangeKeyType::try_from(f.r#type) {
                Ok(v1::RangeKeyType::String) => {
                    return Ok(KeyField {
                        expr: f.expr,
                        ty: KeyType::String {
                            collation: (!f.collation.is_empty()).then_some(f.collation),
                        },
                    });
                }
                Ok(v1::RangeKeyType::Integer) => KeyType::Integer,
                Ok(v1::RangeKeyType::Decimal) => KeyType::Decimal,
                Ok(v1::RangeKeyType::Double) => KeyType::Double,
                Ok(v1::RangeKeyType::Date) => KeyType::Date,
                Ok(v1::RangeKeyType::DateTime) => KeyType::DateTime,
                Ok(v1::RangeKeyType::Boolean) => KeyType::Boolean,
                Ok(v1::RangeKeyType::Unspecified) | Err(_) => {
                    return Err(bad(format!("key field {n} has no known type")));
                }
            };
            if !f.collation.is_empty() {
                return Err(bad(format!(
                    "key field {n} has a collation, but only string fields take one"
                )));
            }
            Ok(KeyField { expr: f.expr, ty })
        })
        .collect()
}

/// `ValidationReport` frames for `report`, each at most about `budget`
/// bytes: the first has the status, schemas and note, and every frame
/// some of the issues (decision `validate-request`).
pub(crate) fn validation_reports(report: &ValidationReport, budget: usize) -> Vec<Message> {
    let status = match report.status {
        ValidationStatus::Valid => v1::ValidationStatus::Valid,
        ValidationStatus::Invalid => v1::ValidationStatus::Invalid,
        ValidationStatus::NoSchema => v1::ValidationStatus::NoSchema,
    };
    let issues = report.issues.iter().map(|i| v1::ValidationIssue {
        constraint: i.constraint.clone(),
        path: i.path.clone(),
        message: i.message.clone(),
        language: schema_language(i.language) as i32,
        severity: match i.severity {
            IssueSeverity::Error => v1::ValidationSeverity::Error,
            IssueSeverity::Warning => v1::ValidationSeverity::Warning,
            IssueSeverity::Info => v1::ValidationSeverity::Info,
        } as i32,
    });
    let mut frames = split(issues, budget, |issues| {
        Message::ValidationReport(v1::ValidationReport {
            issues,
            ..v1::ValidationReport::default()
        })
    });
    if let Some(Message::ValidationReport(first)) = frames.first_mut() {
        first.status = status as i32;
        first.schemas.clone_from(&report.schemas);
        first.note.clone_from(&report.note);
        first.languages = report
            .languages
            .iter()
            .map(|l| schema_language(*l) as i32)
            .collect();
        first.http_schemas.clone_from(&report.http_schemas);
    }
    frames
}

fn schema_language(l: SchemaLanguage) -> v1::SchemaLanguage {
    match l {
        SchemaLanguage::Xsd => v1::SchemaLanguage::Xsd,
        SchemaLanguage::RelaxNg => v1::SchemaLanguage::RelaxNg,
        SchemaLanguage::Schematron => v1::SchemaLanguage::Schematron,
        SchemaLanguage::Dtd => v1::SchemaLanguage::Dtd,
    }
}

/// `SchemaOutline` frames for `d`, each at most about `budget` bytes: the
/// first has `found`, the schemas and the note, and every frame some of
/// the elements (decision `describe-schema`).
pub(crate) fn schema_outlines(d: &SchemaDescription, budget: usize) -> Vec<Message> {
    let name = |n: &OutlineName| v1::OutlineName {
        namespace: n.0.clone(),
        local: n.1.clone(),
    };
    let elements = d.outline.elements.iter().map(|e| v1::OutlineElement {
        name: Some(name(&e.name)),
        top: e.top,
        children: e.children.iter().map(name).collect(),
        any_children: e.any_children,
        text: e.text,
        text_values: e.text_values.clone(),
        attributes: e
            .attributes
            .iter()
            .map(|a| v1::OutlineAttribute {
                name: Some(name(&a.name)),
                required: a.required,
                values: a.values.clone(),
            })
            .collect(),
        any_attributes: e.any_attributes,
    });
    // One element must fit in a frame: an element with more children
    // than fit lists as many as do and allows any others.
    let elements = elements.map(|mut e| {
        while prost::Message::encoded_len(&e) > budget / 2 && !e.children.is_empty() {
            let keep = e.children.len() / 2;
            e.children.truncate(keep);
            e.any_children = true;
        }
        e
    });
    let mut frames = split(elements, budget, |elements| {
        Message::SchemaOutline(v1::SchemaOutline {
            elements,
            ..v1::SchemaOutline::default()
        })
    });
    if let Some(Message::SchemaOutline(first)) = frames.first_mut() {
        first.found = d.found;
        first.schemas.clone_from(&d.schemas);
        first.note.clone_from(&d.note);
        first.http_schemas.clone_from(&d.http_schemas);
    }
    frames
}

/// A document or binary resource as `ResourceEntry` on the wire.
pub(crate) fn resource_to_wire(r: &ResourceInfo) -> v1::ResourceEntry {
    let kind = match r.kind {
        ResourceKind::Xml => v1::ResourceKind::Xml,
        ResourceKind::Binary => v1::ResourceKind::Binary,
    };
    v1::ResourceEntry {
        name: r.name.clone(),
        kind: kind.into(),
        size: r.size,
        created_unix_micros: r.created,
        changed_unix_micros: r.changed,
        version: r.version.as_str().to_owned(),
    }
}

/// Like [`split`], for plain strings.
fn split_strings(
    items: Vec<String>,
    budget: usize,
    wrap: impl Fn(Vec<String>) -> Message,
) -> Vec<Message> {
    let mut out = Vec::new();
    let mut batch = Vec::new();
    let mut size = 0;
    for item in items {
        let len = item.len() + 6;
        if !batch.is_empty() && size + len > budget {
            out.push(wrap(std::mem::take(&mut batch)));
            size = 0;
        }
        size += len;
        batch.push(item);
    }
    if !batch.is_empty() || out.is_empty() {
        out.push(wrap(batch));
    }
    out
}

/// Groups `items` into messages of about `budget` bytes, at least one
/// message and at least one item per non-empty message.
fn split<T: prost::Message>(
    items: impl Iterator<Item = T>,
    budget: usize,
    wrap: impl Fn(Vec<T>) -> Message,
) -> Vec<Message> {
    let mut out = Vec::new();
    let mut batch = Vec::new();
    let mut size = 0;
    for item in items {
        // Each entry costs its length, a tag and a length prefix.
        let len = item.encoded_len() + 6;
        if !batch.is_empty() && size + len > budget {
            out.push(wrap(std::mem::take(&mut batch)));
            size = 0;
        }
        size += len;
        batch.push(item);
    }
    if !batch.is_empty() || out.is_empty() {
        out.push(wrap(batch));
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn entry(name: &str) -> ResourceInfo {
        ResourceInfo {
            name: name.into(),
            kind: ResourceKind::Binary,
            size: 1,
            created: 2,
            changed: 3,
            version: urdr_engine::Version::new("4"),
        }
    }

    /// A badly damaged database's report still fits in a frame, and says
    /// how much it leaves out.
    #[test]
    fn a_long_check_report_is_cut_and_counted() {
        let problem = |i: usize| urdr_engine::IndexProblem {
            kind: CheckedIndex::Values,
            index: String::new(),
            collection: "dict".into(),
            document: format!("{i:05}.xml"),
            expected: 3,
            stored: 2,
            detail: String::new(),
        };
        let report = |n: usize| IndexReport {
            documents: 5000,
            entries: 15_000,
            problems: (0..n).map(problem).collect(),
            waiting: (0..n).map(|i| format!("c/{i:05}")).collect(),
        };
        let sent = indexes_checked(report(5000), 7, 1 << 20);
        assert_eq!((sent.problems.len(), sent.waiting.len()), (1000, 1000));
        assert_eq!((sent.problem_count, sent.waiting_count), (5000, 5000));
        let small = indexes_checked(report(5000), 7, 1024);
        assert!((2..50).contains(&small.problems.len()), "{small:?}");
        assert!((2..50).contains(&small.waiting.len()), "{small:?}");
        assert!(prost::Message::encoded_len(&small) <= 1100);
        assert_eq!(small.problems[..], sent.problems[..small.problems.len()]);
        assert_eq!(indexes_checked(report(1), 7, 1).problems.len(), 1);
    }

    #[test]
    fn long_listings_split_and_keep_their_order() {
        let collections: Vec<String> = (0..50).map(|i| format!("c/{i:03}")).collect();
        let resources: Vec<ResourceInfo> = (0..50).map(|i| entry(&format!("{i:03}.bin"))).collect();
        let frames = collection_lists(collections.clone(), &resources, 100);
        assert!(frames.len() > 2, "{} frames", frames.len());
        let (mut got_c, mut got_r) = (Vec::new(), Vec::new());
        for f in frames {
            let Message::ResourceList(l) = f else {
                panic!("expected ResourceList");
            };
            assert!(l.databases.is_empty());
            got_c.extend(l.collections);
            got_r.extend(l.resources.into_iter().map(|r| r.name));
        }
        assert_eq!(got_c, collections);
        let names: Vec<String> = resources.iter().map(|r| r.name.clone()).collect();
        assert_eq!(got_r, names);
    }

    #[test]
    fn empty_listings_still_answer_with_one_frame() {
        assert_eq!(collection_lists(Vec::new(), &[], 100).len(), 1);
        assert_eq!(database_lists(Vec::new(), 100).len(), 1);
    }

    fn wire(privilege: v1::Privilege, database: &str, collection: &str) -> v1::PermissionGrant {
        v1::PermissionGrant {
            privilege: privilege.into(),
            database: database.into(),
            collection: collection.into(),
        }
    }

    #[test]
    fn grants_round_trip_and_bad_scopes_are_refused() {
        use v1::Privilege as P;
        for g in [
            wire(P::Read, "dict", ""),
            wire(P::Manage, "dict", "haller/1750"),
            wire(P::CreateDatabase, "", ""),
            wire(P::ManageUsers, "", ""),
        ] {
            assert_eq!(to_wire(&from_wire(&g).unwrap()), g);
        }
        for g in [
            wire(P::Read, "", ""),
            wire(P::Write, "", "c"),
            wire(P::CreateDatabase, "dict", ""),
            wire(P::Unspecified, "dict", ""),
        ] {
            let e = from_wire(&g).unwrap_err();
            assert_eq!(e.code.to_string(), "urdr:RES0003", "{g:?}");
        }
    }

    #[test]
    fn privileges_split_with_name_and_roles_first() {
        let grants: Vec<Grant> = (0..60)
            .map(|i| from_wire(&wire(v1::Privilege::Read, &format!("db{i:02}"), "")).unwrap())
            .collect();
        let frames = privilege_lists("ada", vec!["readers".into()], &grants, 200);
        assert!(frames.len() > 1);
        let mut all = Vec::new();
        for (i, f) in frames.into_iter().enumerate() {
            let Message::Privileges(p) = f else {
                panic!("not Privileges")
            };
            if i == 0 {
                assert_eq!(
                    (p.user.as_str(), p.roles.as_slice()),
                    ("ada", ["readers".to_string()].as_slice())
                );
            } else {
                assert!(p.user.is_empty() && p.roles.is_empty());
            }
            all.extend(p.grants);
        }
        assert_eq!(all, grants.iter().map(to_wire).collect::<Vec<_>>());
        // No grants still answers with the name and roles.
        let frames = privilege_lists("admin", vec!["admin".into()], &[], 200);
        assert!(
            matches!(&frames[..], [Message::Privileges(p)] if p.user == "admin" && p.grants.is_empty())
        );
    }

    #[test]
    fn lists_split_by_size() {
        let roles: Vec<(String, Vec<Grant>)> = (0..100)
            .map(|i| (format!("role{i:03}"), Vec::new()))
            .collect();
        let frames = role_lists(&roles, 200);
        assert!(frames.len() > 5);
        let names: Vec<String> = frames
            .iter()
            .flat_map(|m| match m {
                Message::RoleList(l) => l.roles.iter().map(|r| r.name.clone()).collect(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(names.len(), 100);
        assert_eq!(names[0], "role000");
        assert_eq!(role_lists(&[], 200).len(), 1);
    }

    #[test]
    fn bad_credentials_are_refused() {
        let message = Message::CreateUser(v1::CreateUser {
            name: "ada".into(),
            credential: Some(v1::ScramCredential {
                iterations: 1,
                salt: vec![0; 16],
                stored_key: vec![0; 32],
                server_key: vec![0; 32],
            }),
        });
        let e = command(message).unwrap().unwrap_err();
        assert_eq!(e.code.to_string(), "urdr:RES0003");
        let none = Message::SetCredential(v1::SetCredential {
            name: "ada".into(),
            credential: None,
        });
        assert!(command(none).unwrap().is_err());
    }
}
