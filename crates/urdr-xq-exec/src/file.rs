//! The EXPath File Module 4.0, prefix `file` (P1-21): reading files and
//! listing folders the server opens to queries, and working with paths.
//!
//! Paths are native paths (`/srv/tei/a.xml`, `C:\tei\a.xml`) or `file:`
//! URIs. A relative path would be resolved against the server's working
//! folder, which means nothing to a query sent from elsewhere, so the
//! functions that need an absolute path refuse a relative one with
//! `file:is-relative`.
//!
//! The functions that touch the filesystem ask the host
//! ([`AvailableDocuments`](crate::AvailableDocuments)`::file_entry` and its
//! relatives), which applies the sandbox: the `files` grant and the
//! folders the server opens. The path functions (`file:name`,
//! `file:parent`, `file:resolve-path`, `file:path-to-uri` and the
//! separators) only work on the text of a path and touch nothing.
//! `file:path-to-native` checks that the path exists and removes `.` and
//! `..`, but does not resolve symbolic links, which would show where they
//! lead.

use std::path::{Component, MAIN_SEPARATOR_STR, Path, PathBuf};

use urdr_xdm::atomic::Payload;
use urdr_xdm::{AtomicType, AtomicValue, Item};
use urdr_xq_plan::Span;

use crate::eval::{Cx, R, atomize_all};
use crate::{AvailableDocuments, DynamicError, FileData, FileEntry};

/// Runs the EXPath File function `local`.
pub(crate) fn call(local: &str, args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let arg = |i: usize| args.get(i).map_or(&[][..], Vec::as_slice);
    match local {
        "dir-separator" => Ok(string(MAIN_SEPARATOR_STR)),
        "path-separator" => Ok(string(if cfg!(windows) { ";" } else { ":" })),
        "line-separator" => Ok(string(if cfg!(windows) { "\r\n" } else { "\n" })),
        "base-dir" => Ok(cx
            .base_uri()
            .and_then(|b| file_uri_path(b))
            .and_then(|p| p.parent().map(|d| with_separator(&normalize(d))))
            .map(|d| string(&d))
            .unwrap_or_default()),
        "is-absolute" => {
            let path = path_text(arg(0), span)?;
            Ok(boolean(
                is_file_uri(&path) || Path::new(&path).is_absolute(),
            ))
        }
        "name" => {
            let path = path_text(arg(0), span)?;
            let name = native(&path, span)?
                .components()
                .next_back()
                .and_then(|c| match c {
                    Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
                    _ => None,
                })
                .unwrap_or_default();
            Ok(string(&name))
        }
        "parent" => {
            let path = absolute(arg(0), span)?;
            Ok(path
                .parent()
                .map(|p| string(&with_separator(p)))
                .unwrap_or_default())
        }
        "path-to-uri" => {
            let text = path_text(arg(0), span)?;
            let path = absolute_text(&text, span)?;
            let mut uri = path_uri(&path);
            if ends_with_separator(&text) && !uri.ends_with('/') {
                uri.push('/');
            }
            Ok(vec![Item::Atomic(AtomicValue::any_uri(uri))])
        }
        "resolve-path" => resolve_path(arg(0), args.get(1).map(Vec::as_slice), span),
        "exists" | "is-dir" | "is-file" => {
            let entry = entry(&absolute(arg(0), span)?, cx, span)?;
            Ok(boolean(match local {
                "exists" => entry.is_some(),
                "is-dir" => entry.is_some_and(|e| e.folder),
                _ => entry.is_some_and(|e| e.file),
            }))
        }
        "size" | "last-modified" | "path-to-native" => {
            let path = absolute(arg(0), span)?;
            let entry = entry(&path, cx, span)?.ok_or_else(|| not_found(&path, span))?;
            match local {
                "size" => Ok(vec![Item::Atomic(AtomicValue::integer(if entry.folder {
                    0
                } else {
                    entry.size
                }))]),
                "path-to-native" => Ok(string(&if entry.folder {
                    with_separator(&path)
                } else {
                    path.to_string_lossy().into_owned()
                })),
                _ => last_modified(&path, &entry, span),
            }
        }
        "list" | "children" | "descendants" => {
            let dir = absolute(arg(0), span)?;
            let recursive = local == "descendants"
                || (local == "list" && optional_boolean(arg(1), span)?.unwrap_or(false));
            let pattern = if local == "list" {
                string_argument(arg(2), "the pattern", span)?
            } else {
                None
            };
            let mut found = Vec::new();
            list(
                &dir,
                Path::new(""),
                recursive,
                pattern.as_deref(),
                cx,
                span,
                &mut found,
            )?;
            let base = if local == "list" {
                None
            } else {
                Some(with_separator(&dir))
            };
            Ok(found
                .into_iter()
                .map(|rel| match &base {
                    Some(b) => Item::Atomic(AtomicValue::string(format!("{b}{rel}"))),
                    None => Item::Atomic(AtomicValue::string(rel)),
                })
                .collect())
        }
        "read-binary" => {
            let path = absolute(arg(0), span)?;
            let offset = optional_integer(arg(1), span)?;
            let length = optional_integer(arg(2), span)?;
            let bytes = host(cx, span)?.file_bytes(&path).map_err(|e| at(e, span))?;
            let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
            let start = offset.unwrap_or(0);
            let end = match length {
                Some(l) if l >= 0 => start.checked_add(l),
                Some(_) => None,
                None => Some(size),
            };
            let range = match end {
                Some(end) if start >= 0 && start <= size && end <= size => {
                    usize::try_from(start).unwrap_or(0)..usize::try_from(end).unwrap_or(0)
                }
                _ => {
                    return Err(DynamicError::file(
                        "out-of-range",
                        format!(
                            "{} has {size} bytes: offset {start} and length {} are out of range",
                            path.display(),
                            length.map_or_else(|| "(rest)".to_owned(), |l| l.to_string())
                        ),
                        span,
                    ));
                }
            };
            let value = AtomicValue::new(
                AtomicType::Base64Binary,
                Payload::Binary(bytes[range].into()),
            )
            .map_err(|e| DynamicError::w3c("FORG0001", e.message().to_owned(), span))?;
            Ok(vec![Item::Atomic(value)])
        }
        "read-text" | "read-text-lines" => {
            let path = absolute(arg(0), span)?;
            let encoding =
                string_argument(arg(1), "the encoding", span)?.unwrap_or_else(|| "UTF-8".into());
            let fallback = optional_boolean(arg(2), span)?.unwrap_or(false);
            let text = host(cx, span)?
                .file_text(&path, &encoding, fallback)
                .map_err(|e| at(e, span))?;
            if local == "read-text" {
                Ok(string(&text))
            } else {
                Ok(crate::resources::lines(&text)
                    .map(|l| Item::Atomic(AtomicValue::string(l)))
                    .collect())
            }
        }
        "write" | "append" => {
            let path = absolute(arg(0), span)?;
            let params = args.get(2).cloned().unwrap_or_default();
            let encoding = match params.as_slice() {
                [Item::Map(m)] => m
                    .get(&AtomicValue::string("encoding"))
                    .and_then(|v| v.get(0))
                    .and_then(|i| match i {
                        Item::Atomic(a) => a.as_str().map(str::to_owned),
                        _ => None,
                    }),
                _ => None,
            };
            let text = serialize(arg(1).to_vec(), params, cx, span)?;
            write(
                &path,
                FileData::Text {
                    text: &text,
                    encoding: encoding.as_deref().unwrap_or("UTF-8"),
                },
                local == "append",
                cx,
                span,
            )
        }
        "write-text" | "append-text" | "write-text-lines" | "append-text-lines" => {
            let path = absolute(arg(0), span)?;
            let text = if local.ends_with("-lines") {
                let separator = if cfg!(windows) { "\r\n" } else { "\n" };
                let mut text = String::new();
                for a in atoms(arg(1), span)? {
                    let line = a.as_str().ok_or_else(|| {
                        DynamicError::w3c("XPTY0004", "the lines must be strings", span)
                    })?;
                    text.push_str(line);
                    text.push_str(separator);
                }
                text
            } else {
                path_text(arg(1), span).map_err(|_| {
                    DynamicError::w3c("XPTY0004", "the text must be a single string", span)
                })?
            };
            let encoding =
                string_argument(arg(2), "the encoding", span)?.unwrap_or_else(|| "UTF-8".into());
            write(
                &path,
                FileData::Text {
                    text: &text,
                    encoding: &encoding,
                },
                local.starts_with("append"),
                cx,
                span,
            )
        }
        "write-binary" | "append-binary" => {
            let path = absolute(arg(0), span)?;
            let bytes = match atoms(arg(1), span)?.as_slice() {
                [a] => match a.payload() {
                    Payload::Binary(b) => b.clone(),
                    _ => {
                        return Err(DynamicError::w3c(
                            "XPTY0004",
                            "the value must be xs:base64Binary or xs:hexBinary",
                            span,
                        ));
                    }
                },
                _ => {
                    return Err(DynamicError::w3c(
                        "XPTY0004",
                        "the value must be one binary value",
                        span,
                    ));
                }
            };
            write(
                &path,
                FileData::Bytes(&bytes),
                local == "append-binary",
                cx,
                span,
            )
        }
        "create-dir" => {
            let path = absolute(arg(0), span)?;
            host(cx, span)?
                .file_create_dir(&path)
                .map_err(|e| at(e, span))?;
            Ok(Vec::new())
        }
        "delete" => {
            let path = absolute(arg(0), span)?;
            let recursive = optional_boolean(arg(1), span)?.unwrap_or(false);
            host(cx, span)?
                .file_delete(&path, recursive)
                .map_err(|e| at(e, span))?;
            Ok(Vec::new())
        }
        "move" => {
            let (from, to) = (absolute(arg(0), span)?, absolute(arg(1), span)?);
            host(cx, span)?
                .file_move(&from, &to)
                .map_err(|e| at(e, span))?;
            Ok(Vec::new())
        }
        "copy" => {
            let (from, to) = (absolute(arg(0), span)?, absolute(arg(1), span)?);
            copy(&from, &to, cx, span)?;
            Ok(Vec::new())
        }
        _ => Err(DynamicError::urdr(
            "NIMP0001",
            format!("the function file:{local} is not implemented yet"),
            span,
        )),
    }
}

/// The EXPath File functions that change files.
const WRITING: &[&str] = &[
    "append",
    "append-binary",
    "append-text",
    "append-text-lines",
    "copy",
    "create-dir",
    "delete",
    "move",
    "write",
    "write-binary",
    "write-text",
    "write-text-lines",
];

/// Whether running `plan` may change files: it calls or names one of the
/// EXPath File functions that write, or looks functions up by name. A
/// host must then run it only once: writes happen as the query runs and
/// cannot be taken back.
#[must_use]
pub fn writes_files(plan: &urdr_xq_plan::Op) -> bool {
    use urdr_xq_functions::Namespace;
    use urdr_xq_plan::{FunctionRef, OpKind};
    let writing = |f: &urdr_xq_functions::BuiltinFunction| {
        (f.namespace == Namespace::File && WRITING.contains(&f.local))
            || (f.namespace == Namespace::Fn
                && matches!(f.local, "function-lookup" | "load-xquery-module"))
    };
    urdr_xq_plan::any_operator(plan, &|op| match &op.kind {
        OpKind::Call { function, .. } => writing(function),
        OpKind::FunctionRef(FunctionRef::Builtin(f, _) | FunctionRef::Focused(f, _)) => writing(f),
        _ => false,
    })
}

fn write(path: &Path, data: FileData<'_>, append: bool, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    host(cx, span)?
        .file_write(path, data, append)
        .map_err(|e| at(e, span))?;
    Ok(Vec::new())
}

/// `$items` serialized as `fn:serialize` does with `$params`.
fn serialize(items: Vec<Item>, params: Vec<Item>, cx: &Cx<'_>, span: Span) -> R<String> {
    let f = urdr_xq_functions::lookup(
        urdr_xq_functions::Namespace::Fn.uri(),
        "serialize",
        urdr_xq_syntax::Version::V3_1,
    )
    .ok_or_else(|| DynamicError::urdr("NIMP0001", "fn:serialize is missing", span))?;
    let out = crate::functions::builtin(f, vec![items, params], cx, span)?;
    match out.as_slice() {
        [Item::Atomic(a)] => Ok(a.as_str().unwrap_or_default().to_owned()),
        _ => Ok(String::new()),
    }
}

/// Copies the file or folder `from` to `to`, or into `to` if that is a
/// folder. A folder is copied with everything in it, except symbolic
/// links, which are not followed.
fn copy(from: &Path, to: &Path, cx: &Cx<'_>, span: Span) -> R<()> {
    let source = entry(from, cx, span)?.ok_or_else(|| not_found(from, span))?;
    let target = match (entry(to, cx, span)?, from.file_name()) {
        (Some(e), Some(name)) if e.folder => to.join(name),
        _ => to.to_path_buf(),
    };
    if !source.folder {
        let bytes = host(cx, span)?.file_bytes(from).map_err(|e| at(e, span))?;
        write(&target, FileData::Bytes(&bytes), false, cx, span)?;
        return Ok(());
    }
    if target.starts_with(from) {
        return Err(DynamicError::file(
            "io-error",
            format!("cannot copy {} into itself", from.display()),
            span,
        ));
    }
    copy_folder(from, &target, cx, span)
}

fn copy_folder(from: &Path, to: &Path, cx: &Cx<'_>, span: Span) -> R<()> {
    let docs = host(cx, span)?;
    docs.file_create_dir(to).map_err(|e| at(e, span))?;
    for e in docs.file_list(from).map_err(|e| at(e, span))? {
        if e.link {
            continue;
        }
        let (source, target) = (from.join(&e.name), to.join(&e.name));
        if e.folder {
            copy_folder(&source, &target, cx, span)?;
        } else {
            let bytes = docs.file_bytes(&source).map_err(|e| at(e, span))?;
            write(&target, FileData::Bytes(&bytes), false, cx, span)?;
        }
    }
    Ok(())
}

/// Adds the entries of `dir`, below `rel`, to `found` as relative paths;
/// a folder's ends with the separator. A folder reached through a link is
/// listed but not entered.
fn list(
    dir: &Path,
    rel: &Path,
    recursive: bool,
    pattern: Option<&str>,
    cx: &Cx<'_>,
    span: Span,
    found: &mut Vec<String>,
) -> R<()> {
    let entries = host(cx, span)?
        .file_list(&dir.join(rel))
        .map_err(|e| at(e, span))?;
    for e in entries {
        let path = rel.join(&e.name);
        if pattern.is_none_or(|p| glob(p, &e.name)) {
            found.push(if e.folder {
                with_separator(&path)
            } else {
                path.to_string_lossy().into_owned()
            });
        }
        if recursive && e.folder && !e.link {
            list(dir, &path, recursive, pattern, cx, span, found)?;
        }
    }
    Ok(())
}

/// Whether `name` matches the glob `pattern`: `*` stands for any
/// characters, `?` for one. Case counts, except on Windows.
fn glob(pattern: &str, name: &str) -> bool {
    let fold = |s: &str| -> Vec<char> {
        if cfg!(windows) {
            s.chars().flat_map(char::to_lowercase).collect()
        } else {
            s.chars().collect()
        }
    };
    let (p, n) = (fold(pattern), fold(name));
    // Classic wildcard matching with one backtrack point.
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, ni));
                pi += 1;
            }
            Some(c) if *c == '?' || *c == n[ni] => {
                pi += 1;
                ni += 1;
            }
            _ => match star {
                Some((sp, sn)) => {
                    pi = sp + 1;
                    ni = sn + 1;
                    star = Some((sp, sn + 1));
                }
                None => return false,
            },
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

fn resolve_path(path: &[Item], base: Option<&[Item]>, span: Span) -> R<Vec<Item>> {
    let text = path_text(path, span)?;
    let p = native(&text, span)?;
    let resolved = if p.is_absolute() {
        normalize(&p)
    } else {
        let base_text = match base {
            Some(b) => string_argument(b, "the base", span)?,
            None => None,
        }
        .ok_or_else(|| relative(&text, span))?;
        let base = absolute_text(&base_text, span)?;
        // A base that ends with a separator is a folder; else the path is
        // resolved next to it, as a URI would be.
        let folder = if ends_with_separator(&base_text) {
            base
        } else {
            base.parent().map_or(base.clone(), Path::to_path_buf)
        };
        normalize(&folder.join(p))
    };
    let mut out = resolved.to_string_lossy().into_owned();
    if ends_with_separator(&text) && !ends_with_separator(&out) {
        out.push_str(MAIN_SEPARATOR_STR);
    }
    Ok(string(&out))
}

fn last_modified(path: &Path, entry: &FileEntry, span: Span) -> R<Vec<Item>> {
    let nanos = entry.modified.ok_or_else(|| {
        DynamicError::file(
            "io-error",
            format!("the system does not say when {} changed", path.display()),
            span,
        )
    })?;
    let value = urdr_xq_functions::builtins::datetime_from_unix_nanos(nanos, 0)
        .and_then(|d| AtomicValue::new(AtomicType::DateTime, Payload::DateTime(d)))
        .map_err(|e| DynamicError::file("io-error", e.message().to_owned(), span))?;
    Ok(vec![Item::Atomic(value)])
}

fn host<'a>(cx: &'a Cx<'_>, span: Span) -> R<&'a dyn AvailableDocuments> {
    cx.q.ctx
        .documents
        .as_deref()
        .ok_or_else(|| DynamicError::file("io-error", "no files are open to this query", span))
}

fn entry(path: &Path, cx: &Cx<'_>, span: Span) -> R<Option<FileEntry>> {
    host(cx, span)?.file_entry(path).map_err(|e| at(e, span))
}

fn at(mut e: DynamicError, span: Span) -> DynamicError {
    e.span = span;
    e
}

fn not_found(path: &Path, span: Span) -> DynamicError {
    DynamicError::file(
        "not-found",
        format!("{} does not exist", path.display()),
        span,
    )
}

fn relative(path: &str, span: Span) -> DynamicError {
    DynamicError::file(
        "is-relative",
        format!(
            "'{path}' is a relative path, which the server cannot place: give an absolute path or a file: URI"
        ),
        span,
    )
}

/// The path argument, made absolute and without `.` or `..`.
fn absolute(arg: &[Item], span: Span) -> R<PathBuf> {
    absolute_text(&path_text(arg, span)?, span)
}

fn absolute_text(text: &str, span: Span) -> R<PathBuf> {
    let path = native(text, span)?;
    if path.is_absolute() {
        Ok(normalize(&path))
    } else {
        Err(relative(text, span))
    }
}

/// A native path or a `file:` URI as a path.
fn native(text: &str, span: Span) -> R<PathBuf> {
    if is_file_uri(text) {
        return file_uri_path(text).ok_or_else(|| {
            DynamicError::file(
                "invalid-path",
                format!("'{text}' is not a file URI of this machine"),
                span,
            )
        });
    }
    if text.contains('\0') {
        return Err(DynamicError::file(
            "invalid-path",
            "a path cannot hold the character U+0000",
            span,
        ));
    }
    Ok(PathBuf::from(text))
}

/// `path` with `.` and `..` taken out by their names alone: `/a/b/../c` is
/// `/a/c`, and `..` at the root stays at the root.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                // `..` at the root stays there.
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(c),
            },
            _ => out.push(c),
        }
    }
    out
}

fn with_separator(path: &Path) -> String {
    let mut s = path.to_string_lossy().into_owned();
    if !ends_with_separator(&s) {
        s.push_str(MAIN_SEPARATOR_STR);
    }
    s
}

fn ends_with_separator(text: &str) -> bool {
    text.ends_with('/') || (cfg!(windows) && text.ends_with('\\'))
}

/// The `file:` URI of the absolute path `path`, escaped.
pub(crate) fn path_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    // On Windows `C:\data` is `/C:/data`; a path without a drive, such
    // as `\data`, already starts with `/`.
    let text = if cfg!(windows) {
        let text = text.replace('\\', "/");
        if text.starts_with('/') {
            text
        } else {
            format!("/{text}")
        }
    } else {
        text.into_owned()
    };
    let mut uri = String::from("file://");
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:@!$&'()*+,;=".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

fn path_text(arg: &[Item], span: Span) -> R<String> {
    string_argument(arg, "the path", span)?
        .ok_or_else(|| DynamicError::w3c("XPTY0004", "the path must be a single string", span))
}

fn atoms(arg: &[Item], span: Span) -> R<Vec<AtomicValue>> {
    atomize_all(Box::new(arg.iter().cloned().map(Ok)), span)
}

fn string_argument(arg: &[Item], what: &str, span: Span) -> R<Option<String>> {
    match atoms(arg, span)?.as_slice() {
        [] => Ok(None),
        [a] if a.as_str().is_some() => Ok(a.as_str().map(str::to_owned)),
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            format!("{what} must be a single string"),
            span,
        )),
    }
}

fn optional_boolean(arg: &[Item], span: Span) -> R<Option<bool>> {
    match atoms(arg, span)?.as_slice() {
        [] => Ok(None),
        [a] => match a.payload() {
            Payload::Boolean(b) => Ok(Some(*b)),
            _ => Err(DynamicError::w3c("XPTY0004", "expected a boolean", span)),
        },
        _ => Err(DynamicError::w3c("XPTY0004", "expected one boolean", span)),
    }
}

fn optional_integer(arg: &[Item], span: Span) -> R<Option<i64>> {
    match atoms(arg, span)?.as_slice() {
        [] => Ok(None),
        [a] => match a.payload() {
            Payload::Integer(i) => i
                .to_i64()
                .map(Some)
                .ok_or_else(|| DynamicError::file("out-of-range", "the number is too large", span)),
            _ => Err(DynamicError::w3c("XPTY0004", "expected an integer", span)),
        },
        _ => Err(DynamicError::w3c("XPTY0004", "expected one integer", span)),
    }
}

fn string(text: &str) -> Vec<Item> {
    vec![Item::Atomic(AtomicValue::string(text))]
}

fn boolean(b: bool) -> Vec<Item> {
    vec![Item::Atomic(AtomicValue::boolean(b))]
}

pub(crate) fn is_file_uri(text: &str) -> bool {
    text.get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("file:"))
}

/// The local path a `file:` URI names: `file:///p`, `file://localhost/p`
/// or `file:/p`, percent-escapes decoded; on Windows `file:///C:/data` is
/// `C:/data`. `None` for another scheme or host, a relative path, a query
/// or fragment, or an escape that does not decode.
#[must_use]
pub fn file_uri_path(uri: &str) -> Option<PathBuf> {
    if !is_file_uri(uri) {
        return None;
    }
    let rest = &uri[5..];
    if rest.contains(['?', '#']) {
        return None;
    }
    let path = match rest.strip_prefix("//") {
        Some(after) => {
            let (host, path) = after.split_at(after.find('/').unwrap_or(after.len()));
            if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
                return None;
            }
            path
        }
        None => rest,
    };
    if !path.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(path)?;
    if decoded.contains('\0') {
        return None;
    }
    Some(PathBuf::from(local(&decoded)))
}

/// On Windows, `/C:/data` is the drive path `C:/data`.
#[cfg(windows)]
fn local(path: &str) -> &str {
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        &path[1..]
    } else {
        path
    }
}

#[cfg(not(windows))]
fn local(path: &str) -> &str {
    path
}

pub(crate) fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    #[test]
    fn file_uris() {
        let p = |u: &str| file_uri_path(u).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(p("file:///data/a.xml").as_deref(), Some("/data/a.xml"));
        assert_eq!(p("FILE:///data/a.xml").as_deref(), Some("/data/a.xml"));
        assert_eq!(p("file:/data/a.xml").as_deref(), Some("/data/a.xml"));
        assert_eq!(
            p("file://localhost/data/a%20b.xml").as_deref(),
            Some("/data/a b.xml")
        );
        assert_eq!(
            p("file:///data/%C3%BArdr.xml").as_deref(),
            Some("/data/úrdr.xml")
        );
        for bad in [
            "file://server/share/a.xml",
            "file:a.xml",
            "file:///a.xml?x=1",
            "file:///a.xml#top",
            "file:///a%2",
            "file:///a%00b",
            "http://example.org/a.xml",
            "db/coll/a.xml",
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn globs() {
        assert!(glob("*.xml", "a.xml"));
        assert!(glob("*", ""));
        assert!(glob("a?c", "abc"));
        assert!(!glob("a?c", "ac"));
        assert!(glob("*a*b*", "xxaxxbxx"));
        assert!(!glob("*.xml", "a.xml.bak"));
        assert!(glob("letter-*-*.xml", "letter-1771-03.xml"));
    }

    #[cfg(unix)]
    #[test]
    fn paths() {
        assert_eq!(normalize(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
        assert_eq!(normalize(Path::new("/../a")), Path::new("/a"));
        assert_eq!(
            path_uri(Path::new("/a b/ú.xml")),
            "file:///a%20b/%C3%BA.xml"
        );
        assert_eq!(with_separator(Path::new("/a")), "/a/");
        assert_eq!(with_separator(Path::new("/")), "/");
    }
}
