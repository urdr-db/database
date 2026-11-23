//! Compiled RELAX NG patterns and matching by derivatives.
//!
//! A pattern says which sequences of attributes, text and elements an
//! element may hold. Validation follows James Clark's "An algorithm for
//! RELAX NG validation": reading a piece of the document (a start tag, an
//! attribute, some text, an end tag) turns the pattern into its
//! *derivative*, the pattern for what may still follow. The document is
//! valid when the pattern left at the end accepts the empty sequence.
//!
//! Patterns live in one table ([`Patterns`]) and are shared: building a
//! pattern that already exists gives back the existing one, so equal
//! patterns have equal ids, and the derivative of a pattern by a start tag
//! or an end tag is computed once and remembered. That keeps large
//! schemas such as TEI's `tei_all` fast after their first documents.

use std::collections::HashMap;

use super::datatype::{Datatype, Value};

/// A pattern: an index into [`Patterns`].
pub(super) type Id = u32;

/// The pattern that matches nothing.
pub(super) const NOT_ALLOWED: Id = 0;
/// The pattern that matches the empty sequence.
pub(super) const EMPTY: Id = 1;
/// The pattern that matches any text.
pub(super) const TEXT: Id = 2;

/// A name class: which element or attribute names a pattern allows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum NameClass {
    /// Every name, except those of the name class inside.
    AnyName(Option<Box<NameClass>>),
    /// Every name in a namespace, except those of the name class inside.
    NsName(String, Option<Box<NameClass>>),
    /// One name: namespace URI ("" for none) and local name.
    Name(String, String),
    /// Either name class.
    Choice(Box<NameClass>, Box<NameClass>),
}

impl NameClass {
    /// Whether the name class allows the name `{ns}local`.
    pub(super) fn contains(&self, ns: &str, local: &str) -> bool {
        match self {
            NameClass::AnyName(except) => except.as_ref().is_none_or(|e| !e.contains(ns, local)),
            NameClass::NsName(n, except) => {
                n == ns && except.as_ref().is_none_or(|e| !e.contains(ns, local))
            }
            NameClass::Name(n, l) => n == ns && l == local,
            NameClass::Choice(a, b) => a.contains(ns, local) || b.contains(ns, local),
        }
    }

    /// Whether some name is in both name classes (section 7.3 of the
    /// specification): one of the names that stand for each name class
    /// is in both.
    pub(super) fn overlaps(&self, other: &NameClass) -> bool {
        let mut names = Vec::new();
        self.representatives(&mut names);
        other.representatives(&mut names);
        names
            .iter()
            .any(|(ns, l)| self.contains(ns, l) && other.contains(ns, l))
    }

    /// Names that stand for the name class when testing overlap: its
    /// names, and for wildcards a name no schema can write ("\0" is not
    /// a valid character in a name or namespace).
    fn representatives(&self, out: &mut Vec<(String, String)>) {
        match self {
            NameClass::AnyName(except) => {
                out.push(("\0".into(), "\0".into()));
                if let Some(e) = except {
                    e.representatives(out);
                }
            }
            NameClass::NsName(ns, except) => {
                out.push((ns.clone(), "\0".into()));
                if let Some(e) = except {
                    e.representatives(out);
                }
            }
            NameClass::Name(ns, l) => out.push((ns.clone(), l.clone())),
            NameClass::Choice(a, b) => {
                a.representatives(out);
                b.representatives(out);
            }
        }
    }

    /// Whether the name class allows infinitely many names: it holds
    /// `anyName` or `nsName`.
    pub(super) fn is_infinite(&self) -> bool {
        match self {
            NameClass::AnyName(_) | NameClass::NsName(..) => true,
            NameClass::Name(..) => false,
            NameClass::Choice(a, b) => a.is_infinite() || b.is_infinite(),
        }
    }

    /// The names the name class lists, for messages.
    pub(super) fn describe(&self) -> String {
        self.describe_in("\0")
    }

    /// [`Self::describe`], with names in namespace `ns` written by their
    /// local name only.
    pub(super) fn describe_in(&self, ns: &str) -> String {
        match self {
            NameClass::AnyName(_) => "any name".into(),
            NameClass::NsName(n, _) => format!("any name in {{{n}}}"),
            NameClass::Name(n, l) if n.is_empty() || n == ns => l.clone(),
            NameClass::Name(n, l) => format!("{{{n}}}{l}"),
            NameClass::Choice(a, b) => format!("{} | {}", a.describe_in(ns), b.describe_in(ns)),
        }
    }
}

/// One node of a pattern. Children are ids of other patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Pat {
    NotAllowed,
    Empty,
    Text,
    Choice(Id, Id),
    Interleave(Id, Id),
    Group(Id, Id),
    OneOrMore(Id),
    List(Id),
    /// A value of a datatype: an index into [`Patterns::datatypes`].
    Data(u32),
    /// A value of a datatype that the second pattern does not match.
    DataExcept(u32, Id),
    /// One value: an index into [`Patterns::values`].
    Value(u32),
    /// An attribute: name class (index into [`Patterns::name_classes`])
    /// and the pattern for its value.
    Attribute(u32, Id),
    /// An element: an index into [`Patterns::elements`].
    Element(u32),
    /// Only during validation: the first pattern for the content of an
    /// element being read, then the second for what follows the element.
    After(Id, Id),
}

/// An element pattern: its name class and the pattern for its content.
#[derive(Debug, Clone)]
pub(super) struct ElementPattern {
    pub(super) name: u32,
    pub(super) content: Id,
}

/// What [`Patterns::apply_after`] does to the second half of each
/// `After` pattern.
#[derive(Debug, Clone, Copy)]
enum AfterOp {
    /// `q` becomes `group(q, x)`.
    GroupWith(Id),
    /// `q` becomes `interleave(q, x)`.
    InterleaveWith(Id),
    /// `q` becomes `interleave(x, q)`.
    InterleaveAfter(Id),
    /// `q` becomes `after(q, x)`.
    AfterWith(Id),
}

/// The table of patterns of one schema, with the derivatives computed so
/// far.
#[derive(Debug)]
pub(super) struct Patterns {
    pats: Vec<Pat>,
    nullable: Vec<bool>,
    ids: HashMap<Pat, Id>,
    pub(super) elements: Vec<ElementPattern>,
    pub(super) name_classes: Vec<NameClass>,
    pub(super) datatypes: Vec<Datatype>,
    pub(super) values: Vec<Value>,
    names: HashMap<(String, String), u32>,
    start_tags: HashMap<(Id, u32), Id>,
    start_tag_ends: HashMap<Id, Id>,
    end_tags: HashMap<Id, Id>,
}

impl Default for Patterns {
    fn default() -> Self {
        let mut p = Patterns {
            pats: Vec::new(),
            nullable: Vec::new(),
            ids: HashMap::new(),
            elements: Vec::new(),
            name_classes: Vec::new(),
            datatypes: Vec::new(),
            values: Vec::new(),
            names: HashMap::new(),
            start_tags: HashMap::new(),
            start_tag_ends: HashMap::new(),
            end_tags: HashMap::new(),
        };
        // The fixed ids come first, in this order.
        p.intern(Pat::NotAllowed);
        p.intern(Pat::Empty);
        p.intern(Pat::Text);
        p
    }
}

/// Whether a string holds only XML whitespace (or nothing).
pub(super) fn is_whitespace(s: &str) -> bool {
    s.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
}

impl Patterns {
    /// The node of pattern `id`.
    pub(super) fn get(&self, id: Id) -> Pat {
        self.pats[id as usize]
    }

    /// Whether pattern `id` matches the empty sequence.
    pub(super) fn nullable(&self, id: Id) -> bool {
        self.nullable[id as usize]
    }

    fn intern(&mut self, p: Pat) -> Id {
        if let Some(&id) = self.ids.get(&p) {
            return id;
        }
        let nullable = match p {
            Pat::Empty | Pat::Text => true,
            Pat::Choice(a, b) => self.nullable(a) || self.nullable(b),
            Pat::Interleave(a, b) | Pat::Group(a, b) => self.nullable(a) && self.nullable(b),
            Pat::OneOrMore(a) => self.nullable(a),
            _ => false,
        };
        let id = Id::try_from(self.pats.len()).unwrap_or(Id::MAX);
        self.pats.push(p);
        self.nullable.push(nullable);
        self.ids.insert(p, id);
        id
    }

    /// Adds a name class; returns its index.
    pub(super) fn name_class(&mut self, nc: NameClass) -> u32 {
        if let Some(i) = self.name_classes.iter().position(|n| *n == nc) {
            return u32::try_from(i).unwrap_or(u32::MAX);
        }
        self.name_classes.push(nc);
        u32::try_from(self.name_classes.len() - 1).unwrap_or(u32::MAX)
    }

    /// Adds an element pattern whose content is set later with
    /// [`Self::set_content`]; returns the pattern for it.
    pub(super) fn element(&mut self, name: u32) -> (u32, Id) {
        self.elements.push(ElementPattern {
            name,
            content: NOT_ALLOWED,
        });
        let e = u32::try_from(self.elements.len() - 1).unwrap_or(u32::MAX);
        (e, self.intern(Pat::Element(e)))
    }

    pub(super) fn set_content(&mut self, element: u32, content: Id) {
        self.elements[element as usize].content = content;
    }

    pub(super) fn data(&mut self, dt: Datatype, except: Option<Id>) -> Id {
        self.datatypes.push(dt);
        let d = u32::try_from(self.datatypes.len() - 1).unwrap_or(u32::MAX);
        match except {
            // 4.20: an except holding notAllowed is removed.
            None | Some(NOT_ALLOWED) => self.intern(Pat::Data(d)),
            Some(e) => self.intern(Pat::DataExcept(d, e)),
        }
    }

    pub(super) fn value(&mut self, v: Value) -> Id {
        self.values.push(v);
        let i = u32::try_from(self.values.len() - 1).unwrap_or(u32::MAX);
        self.intern(Pat::Value(i))
    }

    // ---- constructors, with the simplifications of section 4.20 ----

    pub(super) fn choice(&mut self, a: Id, b: Id) -> Id {
        if a == NOT_ALLOWED || a == b {
            return b;
        }
        if b == NOT_ALLOWED {
            return a;
        }
        // Choices are sets: flatten, sort and remove duplicates, so the
        // same set of alternatives always gives the same id.
        let mut members = Vec::new();
        self.choice_members(a, &mut members);
        self.choice_members(b, &mut members);
        members.sort_unstable();
        members.dedup();
        let mut it = members.into_iter().rev();
        let Some(mut acc) = it.next() else {
            return NOT_ALLOWED;
        };
        for m in it {
            acc = self.intern(Pat::Choice(m, acc));
        }
        acc
    }

    fn choice_members(&self, p: Id, out: &mut Vec<Id>) {
        match self.get(p) {
            Pat::Choice(a, b) => {
                self.choice_members(a, out);
                self.choice_members(b, out);
            }
            Pat::NotAllowed => {}
            _ => out.push(p),
        }
    }

    pub(super) fn group(&mut self, a: Id, b: Id) -> Id {
        match (a, b) {
            (NOT_ALLOWED, _) | (_, NOT_ALLOWED) => NOT_ALLOWED,
            (EMPTY, x) | (x, EMPTY) => x,
            _ => self.intern(Pat::Group(a, b)),
        }
    }

    pub(super) fn interleave(&mut self, a: Id, b: Id) -> Id {
        match (a, b) {
            (NOT_ALLOWED, _) | (_, NOT_ALLOWED) => NOT_ALLOWED,
            (EMPTY, x) | (x, EMPTY) => x,
            _ => self.intern(Pat::Interleave(a, b)),
        }
    }

    pub(super) fn one_or_more(&mut self, a: Id) -> Id {
        match a {
            NOT_ALLOWED => NOT_ALLOWED,
            EMPTY => EMPTY,
            _ => self.intern(Pat::OneOrMore(a)),
        }
    }

    pub(super) fn list(&mut self, a: Id) -> Id {
        match a {
            NOT_ALLOWED => NOT_ALLOWED,
            _ => self.intern(Pat::List(a)),
        }
    }

    pub(super) fn attribute(&mut self, name: u32, a: Id) -> Id {
        match a {
            NOT_ALLOWED => NOT_ALLOWED,
            _ => self.intern(Pat::Attribute(name, a)),
        }
    }

    fn after(&mut self, a: Id, b: Id) -> Id {
        if a == NOT_ALLOWED || b == NOT_ALLOWED {
            return NOT_ALLOWED;
        }
        self.intern(Pat::After(a, b))
    }

    fn apply_after(&mut self, p: Id, op: AfterOp) -> Id {
        match self.get(p) {
            Pat::After(a, b) => {
                let b = match op {
                    AfterOp::GroupWith(x) => self.group(b, x),
                    AfterOp::InterleaveWith(x) => self.interleave(b, x),
                    AfterOp::InterleaveAfter(x) => self.interleave(x, b),
                    AfterOp::AfterWith(x) => self.after(b, x),
                };
                self.after(a, b)
            }
            Pat::Choice(a, b) => {
                let a = self.apply_after(a, op);
                let b = self.apply_after(b, op);
                self.choice(a, b)
            }
            _ => NOT_ALLOWED,
        }
    }

    // ---- names ----

    /// The number that stands for the name `{ns}local` in the tables of
    /// derivatives.
    pub(super) fn name_id(&mut self, ns: &str, local: &str) -> u32 {
        let key = (ns.to_owned(), local.to_owned());
        if let Some(&n) = self.names.get(&key) {
            return n;
        }
        let n = u32::try_from(self.names.len()).unwrap_or(u32::MAX);
        self.names.insert(key, n);
        n
    }

    // ---- derivatives ----

    /// The pattern after a start tag `<{ns}local`, before its attributes.
    pub(super) fn start_tag_open(&mut self, p: Id, ns: &str, local: &str) -> Id {
        let name = self.name_id(ns, local);
        self.start_tag_open_named(p, name, ns, local)
    }

    fn start_tag_open_named(&mut self, p: Id, name: u32, ns: &str, local: &str) -> Id {
        if let Some(&d) = self.start_tags.get(&(p, name)) {
            return d;
        }
        let d = match self.get(p) {
            Pat::Choice(a, b) => {
                let a = self.start_tag_open_named(a, name, ns, local);
                let b = self.start_tag_open_named(b, name, ns, local);
                self.choice(a, b)
            }
            Pat::Element(e) => {
                let ElementPattern { name: nc, content } = self.elements[e as usize];
                if self.name_classes[nc as usize].contains(ns, local) {
                    self.after(content, EMPTY)
                } else {
                    NOT_ALLOWED
                }
            }
            Pat::Interleave(a, b) => {
                let da = self.start_tag_open_named(a, name, ns, local);
                let x = self.apply_after(da, AfterOp::InterleaveWith(b));
                let db = self.start_tag_open_named(b, name, ns, local);
                let y = self.apply_after(db, AfterOp::InterleaveAfter(a));
                self.choice(x, y)
            }
            Pat::OneOrMore(a) => {
                let da = self.start_tag_open_named(a, name, ns, local);
                let more = self.choice(p, EMPTY);
                self.apply_after(da, AfterOp::GroupWith(more))
            }
            Pat::Group(a, b) => {
                let da = self.start_tag_open_named(a, name, ns, local);
                let x = self.apply_after(da, AfterOp::GroupWith(b));
                if self.nullable(a) {
                    let y = self.start_tag_open_named(b, name, ns, local);
                    self.choice(x, y)
                } else {
                    x
                }
            }
            Pat::After(a, b) => {
                let da = self.start_tag_open_named(a, name, ns, local);
                self.apply_after(da, AfterOp::AfterWith(b))
            }
            _ => NOT_ALLOWED,
        };
        self.start_tags.insert((p, name), d);
        d
    }

    /// The pattern after an attribute `{ns}local="value"`; `cx` resolves
    /// prefixes in the value.
    pub(super) fn attribute_deriv(
        &mut self,
        p: Id,
        ns: &str,
        local: &str,
        value: &str,
        cx: &dyn urdr_xsd_types::PrefixResolver,
    ) -> Id {
        self.attribute_deriv_with(p, ns, local, Some(value), cx)
    }

    /// The pattern after an attribute `{ns}local` with any value: what
    /// validation continues with after reporting an invalid value.
    pub(super) fn attribute_name_deriv(&mut self, p: Id, ns: &str, local: &str) -> Id {
        self.attribute_deriv_with(p, ns, local, None, &urdr_xsd_types::NoPrefixes)
    }

    fn attribute_deriv_with(
        &mut self,
        p: Id,
        ns: &str,
        local: &str,
        value: Option<&str>,
        cx: &dyn urdr_xsd_types::PrefixResolver,
    ) -> Id {
        match self.get(p) {
            Pat::After(a, b) => {
                let a = self.attribute_deriv_with(a, ns, local, value, cx);
                self.after(a, b)
            }
            Pat::Choice(a, b) => {
                let a = self.attribute_deriv_with(a, ns, local, value, cx);
                let b = self.attribute_deriv_with(b, ns, local, value, cx);
                self.choice(a, b)
            }
            Pat::Group(a, b) => {
                let da = self.attribute_deriv_with(a, ns, local, value, cx);
                let x = self.group(da, b);
                let db = self.attribute_deriv_with(b, ns, local, value, cx);
                let y = self.group(a, db);
                self.choice(x, y)
            }
            Pat::Interleave(a, b) => {
                let da = self.attribute_deriv_with(a, ns, local, value, cx);
                let x = self.interleave(da, b);
                let db = self.attribute_deriv_with(b, ns, local, value, cx);
                let y = self.interleave(a, db);
                self.choice(x, y)
            }
            Pat::OneOrMore(a) => {
                let da = self.attribute_deriv_with(a, ns, local, value, cx);
                let more = self.choice(p, EMPTY);
                self.group(da, more)
            }
            Pat::Attribute(nc, v) => {
                if self.name_classes[nc as usize].contains(ns, local)
                    && value.is_none_or(|value| self.value_matches(v, value, cx))
                {
                    EMPTY
                } else {
                    NOT_ALLOWED
                }
            }
            _ => NOT_ALLOWED,
        }
    }

    /// Whether `value` matches pattern `p`, as an attribute value or the
    /// whole text of an element.
    fn value_matches(
        &mut self,
        p: Id,
        value: &str,
        cx: &dyn urdr_xsd_types::PrefixResolver,
    ) -> bool {
        (self.nullable(p) && is_whitespace(value)) || {
            let d = self.text_deriv(p, value, cx);
            self.nullable(d)
        }
    }

    /// The pattern after the attributes, when the start tag closes:
    /// attributes not given are no longer allowed.
    pub(super) fn start_tag_close(&mut self, p: Id) -> Id {
        if let Some(&d) = self.start_tag_ends.get(&p) {
            return d;
        }
        let d = match self.get(p) {
            Pat::After(a, b) => {
                let a = self.start_tag_close(a);
                self.after(a, b)
            }
            Pat::Choice(a, b) => {
                let a = self.start_tag_close(a);
                let b = self.start_tag_close(b);
                self.choice(a, b)
            }
            Pat::Group(a, b) => {
                let a = self.start_tag_close(a);
                let b = self.start_tag_close(b);
                self.group(a, b)
            }
            Pat::Interleave(a, b) => {
                let a = self.start_tag_close(a);
                let b = self.start_tag_close(b);
                self.interleave(a, b)
            }
            Pat::OneOrMore(a) => {
                let a = self.start_tag_close(a);
                self.one_or_more(a)
            }
            Pat::Attribute(..) => NOT_ALLOWED,
            _ => p,
        };
        self.start_tag_ends.insert(p, d);
        d
    }

    /// Like [`Self::start_tag_close`], but treating attributes not given
    /// as present: what validation continues with after reporting missing
    /// attributes.
    pub(super) fn drop_attributes(&mut self, p: Id) -> Id {
        match self.get(p) {
            Pat::After(a, b) => {
                let a = self.drop_attributes(a);
                self.after(a, b)
            }
            Pat::Choice(a, b) => {
                let a = self.drop_attributes(a);
                let b = self.drop_attributes(b);
                self.choice(a, b)
            }
            Pat::Group(a, b) => {
                let a = self.drop_attributes(a);
                let b = self.drop_attributes(b);
                self.group(a, b)
            }
            Pat::Interleave(a, b) => {
                let a = self.drop_attributes(a);
                let b = self.drop_attributes(b);
                self.interleave(a, b)
            }
            Pat::OneOrMore(a) => {
                let a = self.drop_attributes(a);
                self.one_or_more(a)
            }
            Pat::Attribute(..) => EMPTY,
            _ => p,
        }
    }

    /// The pattern after an element's end tag.
    pub(super) fn end_tag(&mut self, p: Id) -> Id {
        if let Some(&d) = self.end_tags.get(&p) {
            return d;
        }
        let d = match self.get(p) {
            Pat::Choice(a, b) => {
                let a = self.end_tag(a);
                let b = self.end_tag(b);
                self.choice(a, b)
            }
            Pat::After(a, b) if self.nullable(a) => b,
            _ => NOT_ALLOWED,
        };
        self.end_tags.insert(p, d);
        d
    }

    /// What follows an element whose content was incomplete: the patterns
    /// after it, as if its content had been complete.
    pub(super) fn end_tag_anyway(&mut self, p: Id) -> Id {
        match self.get(p) {
            Pat::Choice(a, b) => {
                let a = self.end_tag_anyway(a);
                let b = self.end_tag_anyway(b);
                self.choice(a, b)
            }
            Pat::After(_, b) => b,
            _ => NOT_ALLOWED,
        }
    }

    /// The pattern after the text `s`; `cx` resolves prefixes in values.
    pub(super) fn text_deriv(
        &mut self,
        p: Id,
        s: &str,
        cx: &dyn urdr_xsd_types::PrefixResolver,
    ) -> Id {
        match self.get(p) {
            Pat::Choice(a, b) => {
                let a = self.text_deriv(a, s, cx);
                let b = self.text_deriv(b, s, cx);
                self.choice(a, b)
            }
            Pat::Interleave(a, b) => {
                let da = self.text_deriv(a, s, cx);
                let x = self.interleave(da, b);
                let db = self.text_deriv(b, s, cx);
                let y = self.interleave(a, db);
                self.choice(x, y)
            }
            Pat::Group(a, b) => {
                let da = self.text_deriv(a, s, cx);
                let x = self.group(da, b);
                if self.nullable(a) {
                    let y = self.text_deriv(b, s, cx);
                    self.choice(x, y)
                } else {
                    x
                }
            }
            Pat::After(a, b) => {
                let a = self.text_deriv(a, s, cx);
                self.after(a, b)
            }
            Pat::OneOrMore(a) => {
                let da = self.text_deriv(a, s, cx);
                let more = self.choice(p, EMPTY);
                self.group(da, more)
            }
            Pat::Text => TEXT,
            Pat::Value(v) => {
                if self.values[v as usize].matches(s, cx) {
                    EMPTY
                } else {
                    NOT_ALLOWED
                }
            }
            Pat::Data(d) => {
                if self.datatypes[d as usize].allows(s, cx).is_ok() {
                    EMPTY
                } else {
                    NOT_ALLOWED
                }
            }
            Pat::DataExcept(d, e) => {
                if self.datatypes[d as usize].allows(s, cx).is_ok() {
                    let de = self.text_deriv(e, s, cx);
                    if self.nullable(de) {
                        NOT_ALLOWED
                    } else {
                        EMPTY
                    }
                } else {
                    NOT_ALLOWED
                }
            }
            Pat::List(a) => {
                let mut d = a;
                for token in s.split([' ', '\t', '\n', '\r']).filter(|t| !t.is_empty()) {
                    d = self.text_deriv(d, token, cx);
                    if d == NOT_ALLOWED {
                        break;
                    }
                }
                if self.nullable(d) { EMPTY } else { NOT_ALLOWED }
            }
            _ => NOT_ALLOWED,
        }
    }

    // ---- for messages ----

    /// A canonical text form of pattern `p`, with element contents shown
    /// to `depth` levels; choices list their members in sorted order.
    pub(super) fn describe_pattern(&self, p: Id, depth: usize) -> String {
        match self.get(p) {
            Pat::NotAllowed => "notAllowed".into(),
            Pat::Empty => "empty".into(),
            Pat::Text => "text".into(),
            Pat::Choice(..) => {
                let mut members = Vec::new();
                self.choice_members(p, &mut members);
                let mut parts: Vec<String> = members
                    .iter()
                    .map(|m| self.describe_pattern(*m, depth))
                    .collect();
                parts.sort();
                parts.dedup();
                format!("choice({})", parts.join(", "))
            }
            Pat::Interleave(a, b) => format!(
                "interleave({}, {})",
                self.describe_pattern(a, depth),
                self.describe_pattern(b, depth)
            ),
            Pat::Group(a, b) => format!(
                "group({}, {})",
                self.describe_pattern(a, depth),
                self.describe_pattern(b, depth)
            ),
            Pat::OneOrMore(a) => format!("oneOrMore({})", self.describe_pattern(a, depth)),
            Pat::List(a) => format!("list({})", self.describe_pattern(a, depth)),
            Pat::Data(d) => format!("data({:?})", self.datatypes[d as usize]),
            Pat::DataExcept(d, e) => format!(
                "data({:?} except {})",
                self.datatypes[d as usize],
                self.describe_pattern(e, depth)
            ),
            Pat::Value(v) => format!("value({:?})", self.values[v as usize]),
            Pat::Attribute(nc, v) => format!(
                "attribute({:?}, {})",
                self.name_classes[nc as usize],
                self.describe_pattern(v, depth)
            ),
            Pat::Element(e) => {
                let el = &self.elements[e as usize];
                let nc = &self.name_classes[el.name as usize];
                if depth == 0 {
                    format!("element({nc:?})")
                } else {
                    format!(
                        "element({nc:?}, {})",
                        self.describe_pattern(el.content, depth - 1)
                    )
                }
            }
            Pat::After(a, b) => format!(
                "after({}, {})",
                self.describe_pattern(a, depth),
                self.describe_pattern(b, depth)
            ),
        }
    }

    /// The element names allowed next by pattern `p`, for messages;
    /// names in namespace `ns` are written by their local name.
    pub(super) fn expected_elements(&self, p: Id, ns: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        self.collect_expected(p, ns, &mut out, &mut seen);
        out.sort();
        out.dedup();
        out
    }

    fn collect_expected(
        &self,
        p: Id,
        ns: &str,
        out: &mut Vec<String>,
        seen: &mut std::collections::HashSet<Id>,
    ) {
        if !seen.insert(p) {
            return;
        }
        match self.get(p) {
            Pat::Choice(a, b) | Pat::Interleave(a, b) => {
                self.collect_expected(a, ns, out, seen);
                self.collect_expected(b, ns, out, seen);
            }
            Pat::Group(a, b) => {
                self.collect_expected(a, ns, out, seen);
                if self.nullable(a) {
                    self.collect_expected(b, ns, out, seen);
                }
            }
            Pat::OneOrMore(a) | Pat::After(a, _) => self.collect_expected(a, ns, out, seen),
            Pat::Element(e) => {
                let nc = self.elements[e as usize].name;
                out.push(self.name_classes[nc as usize].describe_in(ns));
            }
            _ => {}
        }
    }

    /// The attributes pattern `p` still requires, for messages; names in
    /// namespace `ns` are written by their local name.
    pub(super) fn expected_attributes(&self, p: Id, ns: &str) -> Vec<String> {
        let mut out = Vec::new();
        self.collect_attributes(p, ns, &mut out, &mut std::collections::HashSet::new());
        out.sort();
        out.dedup();
        out
    }

    fn collect_attributes(
        &self,
        p: Id,
        ns: &str,
        out: &mut Vec<String>,
        seen: &mut std::collections::HashSet<Id>,
    ) {
        if !seen.insert(p) {
            return;
        }
        match self.get(p) {
            // An optional part requires nothing.
            Pat::Choice(a, b) if self.nullable(a) || self.nullable(b) => {}
            Pat::Choice(a, b) | Pat::Interleave(a, b) | Pat::Group(a, b) => {
                self.collect_attributes(a, ns, out, seen);
                self.collect_attributes(b, ns, out, seen);
            }
            Pat::OneOrMore(a) | Pat::After(a, _) => self.collect_attributes(a, ns, out, seen),
            Pat::Attribute(nc, _) => out.push(self.name_classes[nc as usize].describe_in(ns)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_sets() {
        let mut p = Patterns::default();
        let nc = p.name_class(NameClass::Name(String::new(), "a".into()));
        let a = p.attribute(nc, TEXT);
        let ab = p.choice(a, EMPTY);
        let ba = p.choice(EMPTY, a);
        assert_eq!(ab, ba);
        assert_eq!(p.choice(ab, a), ab);
        assert_eq!(p.choice(NOT_ALLOWED, a), a);
    }

    #[test]
    fn simplifications_of_section_4_20() {
        let mut p = Patterns::default();
        assert_eq!(p.group(EMPTY, TEXT), TEXT);
        assert_eq!(p.interleave(TEXT, NOT_ALLOWED), NOT_ALLOWED);
        assert_eq!(p.one_or_more(EMPTY), EMPTY);
        assert!(p.nullable(TEXT));
        assert!(!p.nullable(NOT_ALLOWED));
    }

    #[test]
    fn name_classes_overlap_by_representatives() {
        let any = NameClass::AnyName(None);
        let a = NameClass::Name("u".into(), "a".into());
        let ns = NameClass::NsName(
            "u".into(),
            Some(Box::new(NameClass::Name("u".into(), "a".into()))),
        );
        assert!(any.overlaps(&a));
        assert!(!ns.overlaps(&a));
        assert!(ns.overlaps(&NameClass::NsName("u".into(), None)));
        assert!(!NameClass::NsName("v".into(), None).overlaps(&a));
    }
}
