//! Language versions.

use std::fmt;

/// A version of the XPath/XQuery language family.
///
/// Every grammar rule and token kind is tagged with the version it first appears
/// in, and a query only sees features of its declared (or default) version.
/// Queries declaring `xquery version "1.0"` or `"3.0"` are processed as 3.1, as
/// the 3.1 specification allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Version {
    /// XPath 3.1 and XQuery 3.1, including everything from 1.0 and 3.0.
    V3_1,
    /// XPath 4.0 and XQuery 4.0 (in progress at the W3C QT4 Community Group).
    V4_0,
}

impl Version {
    /// The newest version this crate fully supports.
    pub const LATEST_COMPLETE: Version = Version::V3_1;
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Version::V3_1 => "3.1",
            Version::V4_0 => "4.0",
        })
    }
}
