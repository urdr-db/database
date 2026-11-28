//! Expanded QNames.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// An expanded QName: an optional namespace URI, a local name and the prefix
/// it was written with.
///
/// Equality and hashing follow XDM: two QNames are equal when their namespace
/// URIs and local names are equal. The prefix is kept for serialization only.
/// Cloning is a reference-count increment.
#[derive(Clone)]
pub struct QName(Arc<QNameInner>);

#[derive(Debug)]
struct QNameInner {
    namespace: Option<Arc<str>>,
    prefix: Option<Arc<str>>,
    local: Arc<str>,
}

impl QName {
    /// Creates a QName. An empty namespace URI is treated as no namespace, and
    /// an empty prefix as no prefix.
    pub fn new(namespace: Option<&str>, prefix: Option<&str>, local: &str) -> Self {
        let non_empty = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(Arc::from);
        Self(Arc::new(QNameInner {
            namespace: non_empty(namespace),
            prefix: non_empty(prefix),
            local: Arc::from(local),
        }))
    }

    /// Creates a QName in no namespace and without a prefix.
    pub fn local(local: &str) -> Self {
        Self::new(None, None, local)
    }

    /// The namespace URI, or `None` for a name in no namespace.
    pub fn namespace(&self) -> Option<&str> {
        self.0.namespace.as_deref()
    }

    /// Whether the name is in the namespace `uri`, the empty string
    /// standing for no namespace.
    ///
    /// A name test asks this of every node it meets, and for a name in
    /// no namespace it compares nothing: comparing two empty strings
    /// byte for byte is slow on some processors when one of them is the
    /// `""` of the program, which is at no address that can be read.
    #[must_use]
    pub fn in_namespace(&self, uri: &str) -> bool {
        match self.namespace() {
            Some(ns) => ns.len() == uri.len() && (uri.is_empty() || ns == uri),
            None => uri.is_empty(),
        }
    }

    /// The prefix the name was written with, if any.
    pub fn prefix(&self) -> Option<&str> {
        self.0.prefix.as_deref()
    }

    /// The local part of the name.
    pub fn local_name(&self) -> &str {
        &self.0.local
    }
}

impl PartialEq for QName {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.0.local == other.0.local && self.0.namespace == other.0.namespace)
    }
}

impl Eq for QName {}

impl Hash for QName {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.namespace.hash(state);
        self.0.local.hash(state);
    }
}

impl fmt::Debug for QName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Formats the name as `prefix:local` when a prefix is known, otherwise as a
/// URI-qualified name (`Q{uri}local`), or the bare local name in no namespace.
impl fmt::Display for QName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.prefix(), self.namespace()) {
            (Some(p), _) => write!(f, "{p}:{}", self.local_name()),
            (None, Some(ns)) => write!(f, "Q{{{ns}}}{}", self.local_name()),
            (None, None) => f.write_str(self.local_name()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::QName;

    #[test]
    fn a_name_is_in_its_namespace_and_in_no_other() {
        let plain = QName::local("a");
        assert!(plain.in_namespace(""));
        // An empty string at an address that can be read.
        assert!(plain.in_namespace(&"urn:x"[..0]));
        assert!(!plain.in_namespace("urn:x"));
        let named = QName::new(Some("urn:x"), Some("x"), "a");
        assert!(named.in_namespace("urn:x"));
        assert!(!named.in_namespace("urn:y"));
        assert!(!named.in_namespace("urn:xy"));
        assert!(!named.in_namespace(""));
    }
}
