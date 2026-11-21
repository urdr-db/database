//! Specification versions and QT3 `spec` dependencies.

use std::fmt;
use std::str::FromStr;

/// A language and version a test may target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Spec {
    /// XPath 2.0.
    XP20,
    /// XPath 3.0.
    XP30,
    /// XPath 3.1.
    XP31,
    /// XQuery 1.0.
    XQ10,
    /// XQuery 3.0.
    XQ30,
    /// XQuery 3.1.
    XQ31,
    /// XSLT 3.0 (only appears alongside XPath/XQuery in QT3).
    XT30,
}

impl Spec {
    fn family_and_rank(self) -> (u8, u8) {
        match self {
            Spec::XP20 => (0, 0),
            Spec::XP30 => (0, 1),
            Spec::XP31 => (0, 2),
            Spec::XQ10 => (1, 0),
            Spec::XQ30 => (1, 1),
            Spec::XQ31 => (1, 2),
            Spec::XT30 => (2, 0),
        }
    }

    /// The earlier versions of the same language, newest first: `XQ30`
    /// and `XQ10` for `XQ31`.
    #[must_use]
    pub fn earlier(self) -> Vec<Spec> {
        let (family, rank) = self.family_and_rank();
        let mut out: Vec<Spec> = ALL
            .into_iter()
            .filter(|s| {
                let (f, r) = s.family_and_rank();
                f == family && r < rank
            })
            .collect();
        out.reverse();
        out
    }

    /// Code as used in the catalog, for example `XQ31`.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Spec::XP20 => "XP20",
            Spec::XP30 => "XP30",
            Spec::XP31 => "XP31",
            Spec::XQ10 => "XQ10",
            Spec::XQ30 => "XQ30",
            Spec::XQ31 => "XQ31",
            Spec::XT30 => "XT30",
        }
    }
}

/// Every spec, oldest first within each language.
const ALL: [Spec; 7] = [
    Spec::XP20,
    Spec::XP30,
    Spec::XP31,
    Spec::XQ10,
    Spec::XQ30,
    Spec::XQ31,
    Spec::XT30,
];

impl serde::Serialize for Spec {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.code())
    }
}

impl fmt::Display for Spec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for Spec {
    type Err = String;

    fn from_str(s: &str) -> Result<Spec, String> {
        Ok(match s {
            "XP20" => Spec::XP20,
            "XP30" => Spec::XP30,
            "XP31" => Spec::XP31,
            "XQ10" => Spec::XQ10,
            "XQ30" => Spec::XQ30,
            "XQ31" => Spec::XQ31,
            "XT30" => Spec::XT30,
            other => return Err(format!("unknown spec `{other}`")),
        })
    }
}

/// Whether a `spec` dependency value such as `XP30+ XQ30+` admits
/// `target`. Tokens are alternatives; a trailing `+` means "this version or
/// later in the same language". Unknown tokens (for example a future
/// `XQ40`) never match.
#[must_use]
pub fn spec_matches(value: &str, target: Spec) -> bool {
    let (family, rank) = target.family_and_rank();
    value.split_whitespace().any(|token| {
        let (code, or_later) = match token.strip_suffix('+') {
            Some(c) => (c, true),
            None => (token, false),
        };
        let Ok(spec) = code.parse::<Spec>() else {
            return false;
        };
        let (f, r) = spec.family_and_rank();
        f == family && (r == rank || (or_later && rank >= r))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        assert!(spec_matches("XP31+ XQ31+", Spec::XQ31));
        assert!(spec_matches("XQ10+", Spec::XQ31));
        assert!(!spec_matches("XQ10", Spec::XQ31));
        assert!(!spec_matches("XQ31+", Spec::XP31));
        assert!(spec_matches("XP20 XP30 XP31", Spec::XP31));
        assert!(!spec_matches("XQ40+", Spec::XQ31));
        assert!(!spec_matches("XP31+", Spec::XQ31));
    }

    #[test]
    fn earlier_versions() {
        assert_eq!(Spec::XQ31.earlier(), [Spec::XQ30, Spec::XQ10]);
        assert_eq!(Spec::XP30.earlier(), [Spec::XP20]);
        assert!(Spec::XQ10.earlier().is_empty());
        assert!(Spec::XT30.earlier().is_empty());
    }
}
