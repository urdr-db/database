//! Language versions.

use std::fmt;

/// A version of the XPath/XQuery language family.
///
/// A query is parsed and analyzed for one version (the `version` of
/// [`ParseOptions`](crate::ParseOptions) and of the static context): grammar
/// rules, reserved names and built-in functions that are newer than it are
/// not available, and the handful of rules that changed between versions
/// follow the older version. A query declaring an older version than the one
/// it is processed in (`xquery version "1.0"` in 3.1) is processed in the
/// newer version, as the specifications allow; declaring a newer one is
/// `XQST0031`.
///
/// XPath 2.0 corresponds to [`Version::V1_0`]: XPath 2.0 and XQuery 1.0 were
/// published together, as were the 3.0 and 3.1 editions of both languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[non_exhaustive]
pub enum Version {
    /// XQuery 1.0 and XPath 2.0.
    V1_0,
    /// XQuery 3.0 and XPath 3.0.
    V3_0,
    /// XPath 3.1 and XQuery 3.1, including everything from 1.0 and 3.0.
    /// The default.
    #[default]
    V3_1,
    /// XPath 4.0 and XQuery 4.0 (in progress at the W3C QT4 Community Group).
    V4_0,
}

impl Version {
    /// The newest version this crate fully supports.
    pub const LATEST_COMPLETE: Version = Version::V3_1;

    /// The version an XQuery version declaration names (`"1.0"`, `"3.0"`,
    /// `"3.1"` or `"4.0"`), if it is one this crate knows.
    #[must_use]
    pub fn from_xquery(s: &str) -> Option<Version> {
        Some(match s {
            "1.0" => Version::V1_0,
            "3.0" => Version::V3_0,
            "3.1" => Version::V3_1,
            "4.0" => Version::V4_0,
            _ => return None,
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Version::V1_0 => "1.0",
            Version::V3_0 => "3.0",
            Version::V3_1 => "3.1",
            Version::V4_0 => "4.0",
        })
    }
}
