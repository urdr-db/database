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
}
