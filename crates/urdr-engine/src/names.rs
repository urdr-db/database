//! Database, collection and document names.
//!
//! A name segment is non-empty, at most 255 bytes, not `.` or `..`, and
//! contains no `/` and no control characters (`spec/protocol` §4a).

use crate::error::{EngineError, ErrorCode};

const MAX_SEGMENT_LEN: usize = 255;

fn invalid(what: &str, name: &str) -> EngineError {
    EngineError::new(ErrorCode::RES0003, format!("invalid {what} name {name:?}"))
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_SEGMENT_LEN
        && s != "."
        && s != ".."
        && !s.chars().any(|c| c == '/' || c.is_control())
}

/// Checks a database name (one segment).
pub(crate) fn database(name: &str) -> Result<(), EngineError> {
    if valid_segment(name) {
        Ok(())
    } else {
        Err(invalid("database", name))
    }
}

/// Splits a collection or document path into its segments.
pub(crate) fn path<'a>(what: &str, path: &'a str) -> Result<Vec<&'a str>, EngineError> {
    let segments: Vec<&str> = path.split('/').collect();
    if segments.iter().all(|s| valid_segment(s)) {
        Ok(segments)
    } else {
        Err(invalid(what, path))
    }
}

/// Longest directory name most file systems accept, in bytes.
const MAX_DIR_LEN: usize = 255;

/// Device names Windows reserves in every directory, whatever the case or
/// extension.
const WINDOWS_RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

fn plain(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-' || b == b'.'
}

/// The directory name of a database (decision 39): the name itself, with
/// every byte other than `a`–`z`, `0`–`9`, `_`, `-` and inner `.` written as
/// `%XX`. Capitals are escaped, so names that differ only in case get
/// different directories on case-insensitive file systems, and the result
/// is never a name Windows reserves. `urdr:RES0003` if the directory name
/// would be longer than 255 bytes.
pub(crate) fn directory(name: &str) -> Result<String, EngineError> {
    database(name)?;
    let bytes = name.as_bytes();
    let stem = name.split('.').next().unwrap_or("");
    let reserved = WINDOWS_RESERVED.contains(&stem);
    let mut out = String::with_capacity(name.len());
    for (i, &b) in bytes.iter().enumerate() {
        let edge = i == 0 || i == bytes.len() - 1;
        if plain(b) && !(b == b'.' && edge) && !(reserved && i == 0) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    if out.len() > MAX_DIR_LEN {
        return Err(invalid("database", name));
    }
    Ok(out)
}

/// The name of the folder a database is kept in, under the folder of all
/// databases; `None` for a name no database can have. The folder is named
/// after the database, with capitals and special characters escaped.
#[must_use]
pub fn database_folder(name: &str) -> Option<String> {
    directory(name).ok()
}

/// The database a directory holds, if `dir` is a name [`directory`] makes.
pub(crate) fn from_directory(dir: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(dir.len());
    let mut rest = dir.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        if b == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(b);
            rest = tail;
        }
    }
    let name = String::from_utf8(bytes).ok()?;
    // Only the one spelling `directory` produces counts.
    (directory(&name).ok()? == dir).then_some(name)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn segments() {
        assert!(database("dict").is_ok());
        for bad in ["", ".", "..", "a/b", "a\u{0}b", &"x".repeat(256)] {
            assert!(database(bad).is_err(), "{bad:?}");
        }
        assert_eq!(path("collection", "a/b/c").unwrap(), ["a", "b", "c"]);
        for bad in ["", "/a", "a/", "a//b", "a/../b"] {
            assert!(path("collection", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn directories() {
        for (name, dir) in [
            ("dict", "dict"),
            ("Dict", "%44ict"),
            ("a.b", "a.b"),
            (".hidden", "%2Ehidden"),
            ("end.", "end%2E"),
            ("con", "%63on"),
            ("nul.txt", "%6Eul.txt"),
            ("console", "console"),
            ("a b:c", "a%20b%3Ac"),
            ("vše", "v%C5%A1e"),
            ("100%", "100%25"),
        ] {
            assert_eq!(directory(name).unwrap(), dir, "{name:?}");
            assert_eq!(from_directory(dir).as_deref(), Some(name), "{dir:?}");
        }
        assert!(directory(&"\u{e9}".repeat(100)).is_err());
        for not_ours in [
            "Dict",
            "%64ict",
            ".DS_Store",
            "~creating-1",
            "%",
            "%4",
            "%zz",
        ] {
            assert_eq!(from_directory(not_ours), None, "{not_ours:?}");
        }
    }
}
