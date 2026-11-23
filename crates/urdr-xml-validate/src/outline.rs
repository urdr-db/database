//! A schema's outline: for each element name, which children and
//! attributes it may have and which values its text and attributes may
//! take (work package ST-11, part 2). Editors suggest from it as the user
//! types; it is not a validator.
//!
//! The outline is per name: where a schema gives two elements of the same
//! name different content in different places, as XSD's local elements
//! may, their children and attributes are merged. An attribute is
//! required only where every element of that name requires it.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

/// At most this many values are listed for one attribute or text.
pub const MAX_VALUES: usize = 256;

/// An expanded name: namespace URI (empty for none) and local name.
pub type OutlineName = (String, String);

/// A schema's outline, elements sorted by namespace and local name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outline {
    pub elements: Vec<OutlineElement>,
}

/// What an element of one name may hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutlineElement {
    pub name: OutlineName,
    /// It may be the document element.
    pub top: bool,
    /// The names of the children it may have, sorted.
    pub children: Vec<OutlineName>,
    /// It may also have children the outline cannot list, such as any
    /// element of a namespace.
    pub any_children: bool,
    /// It may hold text.
    pub text: bool,
    /// The only values its text may take, when the schema lists them.
    pub text_values: Vec<String>,
    /// Its attributes, sorted by name.
    pub attributes: Vec<OutlineAttribute>,
    /// It may also have attributes the outline cannot list.
    pub any_attributes: bool,
}

/// An attribute an element may have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutlineAttribute {
    pub name: OutlineName,
    pub required: bool,
    /// The only values it may take, when the schema lists them.
    pub values: Vec<String>,
}

/// Collects an outline, merging what is found for one name.
#[derive(Default)]
pub(crate) struct Builder {
    elements: BTreeMap<OutlineName, Acc>,
}

#[derive(Default)]
struct Acc {
    /// How many element declarations or patterns of this name were added.
    seen: usize,
    top: bool,
    children: BTreeMap<OutlineName, ()>,
    any_children: bool,
    text: bool,
    text_values: Values,
    attributes: BTreeMap<OutlineName, AttrAcc>,
    any_attributes: bool,
}

#[derive(Default)]
struct AttrAcc {
    /// In how many of the element's declarations it is required.
    required: usize,
    values: Values,
}

/// Listed values; `None` once a declaration allows any value.
struct Values(Option<Vec<String>>, bool);

impl Default for Values {
    fn default() -> Self {
        Values(Some(Vec::new()), false)
    }
}

impl Values {
    /// Adds what one declaration allows: these values, or any (`None`).
    fn add(&mut self, values: Option<Vec<String>>) {
        self.1 = true;
        match (&mut self.0, values) {
            (Some(list), Some(more)) => {
                for v in more {
                    if !v.is_empty() && list.len() < MAX_VALUES && !list.contains(&v) {
                        list.push(v);
                    }
                }
            }
            (slot, _) => *slot = None,
        }
    }

    fn finish(self) -> Vec<String> {
        let mut v = if self.1 {
            self.0.unwrap_or_default()
        } else {
            Vec::new()
        };
        v.sort();
        v
    }
}

/// What one declaration of an element allows, added with [`Builder::add`].
#[derive(Default)]
pub(crate) struct Declared {
    pub(crate) children: Vec<OutlineName>,
    pub(crate) any_children: bool,
    pub(crate) text: bool,
    /// `None`: any text; only read when `text`.
    pub(crate) text_values: Option<Vec<String>>,
    /// Name, required, and the values (`None` for any).
    pub(crate) attributes: Vec<(OutlineName, bool, Option<Vec<String>>)>,
    pub(crate) any_attributes: bool,
}

impl Builder {
    /// Marks `name` as one that may be the document element.
    pub(crate) fn top(&mut self, name: OutlineName) {
        self.elements.entry(name).or_default().top = true;
    }

    /// Adds one declaration of the element `name`.
    pub(crate) fn add(&mut self, name: OutlineName, d: Declared) {
        let acc = self.elements.entry(name).or_default();
        acc.seen += 1;
        for c in d.children {
            acc.children.insert(c, ());
        }
        acc.any_children |= d.any_children;
        if d.text {
            acc.text = true;
            acc.text_values.add(d.text_values);
        }
        for (name, required, values) in d.attributes {
            let a = match acc.attributes.entry(name) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => e.insert(AttrAcc::default()),
            };
            if required {
                a.required += 1;
            }
            a.values.add(values);
        }
        acc.any_attributes |= d.any_attributes;
    }

    pub(crate) fn finish(self) -> Outline {
        Outline {
            elements: self
                .elements
                .into_iter()
                .map(|(name, acc)| OutlineElement {
                    name,
                    top: acc.top,
                    children: acc.children.into_keys().collect(),
                    any_children: acc.any_children,
                    text: acc.text,
                    text_values: acc.text_values.finish(),
                    attributes: acc
                        .attributes
                        .into_iter()
                        .map(|(name, a)| OutlineAttribute {
                            name,
                            required: acc.seen > 0 && a.required == acc.seen,
                            values: a.values.finish(),
                        })
                        .collect(),
                    any_attributes: acc.any_attributes,
                })
                .collect(),
        }
    }
}
