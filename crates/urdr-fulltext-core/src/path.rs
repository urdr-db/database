//! Paths that select the nodes an index covers: steps of `/` and `//`
//! with element or attribute name tests. Shared by the path index
//! (`urdr-index`) and full-text index definitions.

/// Whether a step reaches an element or an attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NodeTest {
    /// An element.
    Element,
    /// An attribute.
    Attribute,
}

/// A name test of a query step: `None` parts are wildcards.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct NameTest {
    /// Namespace URI to match (empty string for no namespace).
    pub uri: Option<String>,
    /// Local name to match.
    pub local: Option<String>,
}

impl NameTest {
    /// Matches `local` in no namespace.
    pub fn local(local: &str) -> Self {
        Self {
            uri: Some(String::new()),
            local: Some(local.to_owned()),
        }
    }
}

/// How a query step relates to the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepAxis {
    /// `/` (the child axis; the attribute axis for attribute steps).
    Child,
    /// `//` (descendant-or-self, then child or attribute).
    Descendant,
}

/// One step of a path query, from the document node down.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Step {
    /// `/` or `//`.
    pub axis: StepAxis,
    /// Element or attribute.
    pub kind: NodeTest,
    /// The name test.
    pub name: NameTest,
}
