//! Sections 4.17 to 4.20 and 7 of the specification: definitions of one
//! name are combined, references are resolved across nested grammars,
//! the schema is compiled into shared patterns (`pattern.rs`), and the
//! restrictions of section 7 are checked on the result.

use std::collections::{HashMap, HashSet};

use super::SchemaError;
use super::datatype::{Datatype, Value};
use super::pattern::{EMPTY, Id, NOT_ALLOWED, NameClass, Pat, Patterns, TEXT};
use super::syntax::{Combine, Component, Grammar, P};

type R<T> = Result<T, SchemaError>;

fn error(location: Option<&str>, message: impl Into<String>) -> SchemaError {
    SchemaError {
        message: message.into(),
        location: location.map(str::to_owned),
    }
}

/// One definition after combining (4.17): `start` of a grammar or a
/// named `define`.
struct Def {
    grammar: usize,
    name: Option<String>,
    body: P,
    location: String,
}

/// Compiles the grammars read from a schema, starting at grammar `top`.
/// Returns the patterns and the start pattern.
pub(super) fn compile(grammars: Vec<Grammar>, top: usize) -> R<(Patterns, Id)> {
    let mut defs = Vec::new();
    let mut index: HashMap<(usize, Option<String>), usize> = HashMap::new();
    for (g, grammar) in grammars.into_iter().enumerate() {
        let mut by_name: Vec<(Option<String>, Vec<Component>)> = Vec::new();
        for c in grammar.components {
            match by_name.iter_mut().find(|(n, _)| *n == c.name) {
                Some((_, v)) => v.push(c),
                None => by_name.push((c.name.clone(), vec![c])),
            }
        }
        if !by_name.iter().any(|(n, _)| n.is_none()) {
            return Err(error(None, "a grammar has no start (4.18)"));
        }
        for (name, comps) in by_name {
            let def = combine(g, name.clone(), comps)?;
            index.insert((g, name), defs.len());
            defs.push(def);
        }
    }
    // 4.18: every reference must name a definition, reachable or not;
    // datatypes must exist and values be valid, reachable or not.
    for d in &defs {
        check_refs(&d.body, &index, &d.location)?;
    }
    let mut c = Compiler {
        defs: &defs,
        index: &index,
        pats: Patterns::default(),
        compiled: vec![None; defs.len()],
        in_progress: vec![false; defs.len()],
        queue: Vec::new(),
    };
    let start_def = index
        .get(&(top, None))
        .copied()
        .ok_or_else(|| error(None, "the schema has no start"))?;
    let start = c.define(start_def)?;
    while let Some((e, g, body, location)) = c.queue.pop() {
        let content = c.pattern(body, g, location)?;
        c.pats.set_content(e, content);
    }
    let pats = c.pats;
    restrictions(&pats, start)?;
    Ok((pats, start))
}

/// Combines the definitions of one name in one grammar (4.17).
fn combine(g: usize, name: Option<String>, comps: Vec<Component>) -> R<Def> {
    let location = comps
        .first()
        .map(|c| c.location.clone())
        .unwrap_or_default();
    let what = match &name {
        Some(n) => format!("'{n}'"),
        None => "start".to_owned(),
    };
    let without = comps.iter().filter(|c| c.combine.is_none()).count();
    if without > 1 {
        return Err(error(
            Some(&location),
            format!("{what} is defined more than once without a combine attribute"),
        ));
    }
    let methods: HashSet<Combine> = comps.iter().filter_map(|c| c.combine).collect();
    if methods.len() > 1 {
        return Err(error(
            Some(&location),
            format!("the definitions of {what} combine with both choice and interleave"),
        ));
    }
    let method = methods.into_iter().next();
    let mut it = comps.into_iter();
    let first = it.next().map(|c| c.pattern).unwrap_or(P::NotAllowed);
    let body = it.fold(first, |acc, c| match method {
        Some(Combine::Interleave) => P::Interleave(Box::new(acc), Box::new(c.pattern)),
        _ => P::Choice(Box::new(acc), Box::new(c.pattern)),
    });
    Ok(Def {
        grammar: g,
        name,
        body,
        location,
    })
}

fn check_refs(p: &P, index: &HashMap<(usize, Option<String>), usize>, location: &str) -> R<()> {
    match p {
        P::Ref(g, n) => {
            if index.contains_key(&(*g, Some(n.clone()))) {
                Ok(())
            } else {
                Err(error(
                    Some(location),
                    format!("reference to undefined '{n}'"),
                ))
            }
        }
        P::Element(_, a) | P::Attribute(_, a) | P::OneOrMore(a) | P::List(a) => {
            check_refs(a, index, location)
        }
        P::Data {
            library,
            name,
            params,
            except,
        } => {
            Datatype::new(library, name, params).map_err(|m| error(Some(location), m))?;
            match except {
                Some(a) => check_refs(a, index, location),
                None => Ok(()),
            }
        }
        P::Value {
            library,
            name,
            text,
            cx,
        } => {
            let dt = Datatype::new(library, name, &[]).map_err(|m| error(Some(location), m))?;
            Value::new(dt, text, cx).map_err(|m| error(Some(location), m))?;
            Ok(())
        }
        P::Group(a, b) | P::Interleave(a, b) | P::Choice(a, b) => {
            check_refs(a, index, location)?;
            check_refs(b, index, location)
        }
        _ => Ok(()),
    }
}

struct Compiler<'a> {
    defs: &'a [Def],
    index: &'a HashMap<(usize, Option<String>), usize>,
    pats: Patterns,
    compiled: Vec<Option<Id>>,
    in_progress: Vec<bool>,
    /// Elements whose content is still to compile: element, grammar,
    /// content, location.
    queue: Vec<(u32, usize, &'a P, &'a str)>,
}

impl<'a> Compiler<'a> {
    /// The pattern of definition `d`, with references to definitions that
    /// are not elements expanded (4.19).
    fn define(&mut self, d: usize) -> R<Id> {
        if let Some(id) = self.compiled[d] {
            return Ok(id);
        }
        let def = &self.defs[d];
        if self.in_progress[d] {
            let what = def.name.as_deref().unwrap_or("start");
            return Err(error(
                Some(&def.location),
                format!("'{what}' refers to itself without an element in between (4.19)"),
            ));
        }
        self.in_progress[d] = true;
        let id = self.pattern(&def.body, def.grammar, &def.location)?;
        self.in_progress[d] = false;
        self.compiled[d] = Some(id);
        Ok(id)
    }

    fn pattern(&mut self, p: &'a P, g: usize, location: &'a str) -> R<Id> {
        Ok(match p {
            P::Empty => EMPTY,
            P::NotAllowed => NOT_ALLOWED,
            P::Text => TEXT,
            P::Element(nc, content) => {
                let n = self.pats.name_class(nc.clone());
                let (e, id) = self.pats.element(n);
                self.queue.push((e, g, content, location));
                id
            }
            P::Attribute(nc, value) => {
                let n = self.pats.name_class(nc.clone());
                let v = self.pattern(value, g, location)?;
                self.pats.attribute(n, v)
            }
            P::Group(a, b) => {
                let a = self.pattern(a, g, location)?;
                let b = self.pattern(b, g, location)?;
                self.pats.group(a, b)
            }
            P::Interleave(a, b) => {
                let a = self.pattern(a, g, location)?;
                let b = self.pattern(b, g, location)?;
                self.pats.interleave(a, b)
            }
            P::Choice(a, b) => {
                let a = self.pattern(a, g, location)?;
                let b = self.pattern(b, g, location)?;
                self.pats.choice(a, b)
            }
            P::OneOrMore(a) => {
                let a = self.pattern(a, g, location)?;
                self.pats.one_or_more(a)
            }
            P::List(a) => {
                let a = self.pattern(a, g, location)?;
                self.pats.list(a)
            }
            P::Data {
                library,
                name,
                params,
                except,
            } => {
                let dt =
                    Datatype::new(library, name, params).map_err(|m| error(Some(location), m))?;
                let except = match except {
                    Some(e) => Some(self.pattern(e, g, location)?),
                    None => None,
                };
                self.pats.data(dt, except)
            }
            P::Value {
                library,
                name,
                text,
                cx,
            } => {
                let dt = Datatype::new(library, name, &[]).map_err(|m| error(Some(location), m))?;
                let v = Value::new(dt, text, cx).map_err(|m| error(Some(location), m))?;
                self.pats.value(v)
            }
            P::Ref(rg, name) => {
                let d = self
                    .index
                    .get(&(*rg, Some(name.clone())))
                    .copied()
                    .ok_or_else(|| {
                        error(Some(location), format!("reference to undefined '{name}'"))
                    })?;
                self.define(d)?
            }
            P::Grammar(inner) => {
                let d = self
                    .index
                    .get(&(*inner, None))
                    .copied()
                    .ok_or_else(|| error(Some(location), "a grammar has no start"))?;
                self.define(d)?
            }
        })
    }
}

// ---- section 7 ----

/// Where in the schema a pattern is, for the prohibited paths of 7.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
struct Path {
    attribute: bool,
    one_or_more: bool,
    one_or_more_group: bool,
    list: bool,
    except: bool,
    start: bool,
}

/// The content types of 7.2, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ContentType {
    Empty,
    Complex,
    Simple,
}

fn groupable(a: ContentType, b: ContentType) -> bool {
    a == ContentType::Empty
        || b == ContentType::Empty
        || (a == ContentType::Complex && b == ContentType::Complex)
}

/// The names a part of a pattern uses for attributes or elements: the
/// plain names, and name classes with wildcards.
#[derive(Debug, Default, Clone)]
struct Names {
    names: HashSet<(String, String)>,
    wild: Vec<NameClass>,
}

impl Names {
    fn add(&mut self, nc: &NameClass) {
        match nc {
            NameClass::Name(ns, l) => {
                self.names.insert((ns.clone(), l.clone()));
            }
            NameClass::Choice(a, b) => {
                self.add(a);
                self.add(b);
            }
            other => self.wild.push(other.clone()),
        }
    }

    fn extend(&mut self, other: &Names) {
        self.names.extend(other.names.iter().cloned());
        self.wild.extend(other.wild.iter().cloned());
    }

    fn overlaps(&self, other: &Names) -> bool {
        let (small, large) = if self.names.len() <= other.names.len() {
            (self, other)
        } else {
            (other, self)
        };
        if small.names.iter().any(|n| large.names.contains(n)) {
            return true;
        }
        self.wild.iter().any(|w| {
            other.wild.iter().any(|o| w.overlaps(o))
                || other.names.iter().any(|(ns, l)| w.contains(ns, l))
        }) || other
            .wild
            .iter()
            .any(|w| self.names.iter().any(|(ns, l)| w.contains(ns, l)))
    }
}

struct Checker<'p> {
    pats: &'p Patterns,
    seen: HashSet<(Id, Path)>,
    attributes: HashMap<Id, Names>,
    elements: HashMap<Id, Names>,
    text: HashMap<Id, bool>,
    content_types: HashMap<Id, Option<ContentType>>,
}

fn restrictions(pats: &Patterns, start: Id) -> R<()> {
    let mut c = Checker {
        pats,
        seen: HashSet::new(),
        attributes: HashMap::new(),
        elements: HashMap::new(),
        text: HashMap::new(),
        content_types: HashMap::new(),
    };
    let start_path = Path {
        start: true,
        ..Path::default()
    };
    c.check(start, start_path)?;
    // The elements reachable from the start, each checked once.
    let mut todo = Vec::new();
    let mut done = HashSet::new();
    c.reachable_elements(start, &mut todo, &mut HashSet::new());
    while let Some(e) = todo.pop() {
        if !done.insert(e) {
            continue;
        }
        let el = &c.pats.elements[e as usize];
        let (content, nc) = (el.content, el.name);
        c.check(content, Path::default())?;
        if c.content_type(content).is_none() {
            return Err(error(
                None,
                format!(
                    "the content of element {} mixes data with other content (7.2)",
                    c.pats.name_classes[nc as usize].describe()
                ),
            ));
        }
        c.reachable_elements(content, &mut todo, &mut HashSet::new());
    }
    Ok(())
}

impl Checker<'_> {
    fn reachable_elements(&self, p: Id, out: &mut Vec<u32>, seen: &mut HashSet<Id>) {
        if !seen.insert(p) {
            return;
        }
        match self.pats.get(p) {
            Pat::Element(e) => out.push(e),
            Pat::Choice(a, b) | Pat::Interleave(a, b) | Pat::Group(a, b) | Pat::After(a, b) => {
                self.reachable_elements(a, out, seen);
                self.reachable_elements(b, out, seen);
            }
            Pat::OneOrMore(a) | Pat::List(a) | Pat::Attribute(_, a) | Pat::DataExcept(_, a) => {
                self.reachable_elements(a, out, seen);
            }
            _ => {}
        }
    }

    fn check(&mut self, p: Id, path: Path) -> R<()> {
        if !self.seen.insert((p, path)) {
            return Ok(());
        }
        let prohibited = |what: &str, inside: &str| {
            Err(error(
                None,
                format!("{what} is not allowed inside {inside} (7.1)"),
            ))
        };
        let pat = self.pats.get(p);
        let name = match pat {
            Pat::Empty => "empty",
            Pat::Text => "text",
            Pat::Group(..) => "group",
            Pat::Interleave(..) => "interleave",
            Pat::OneOrMore(_) => "oneOrMore",
            Pat::List(_) => "list",
            Pat::Data(_) | Pat::DataExcept(..) => "data",
            Pat::Value(_) => "value",
            Pat::Attribute(..) => "attribute",
            Pat::Element(_) => "element",
            _ => "",
        };
        // start//(attribute | data | value | text | list | group |
        // interleave | oneOrMore | empty)
        if path.start && !matches!(pat, Pat::Choice(..) | Pat::Element(_) | Pat::NotAllowed) {
            return prohibited(name, "start");
        }
        // data/except//(attribute | ref | text | list | group |
        // interleave | oneOrMore | empty)
        if path.except
            && matches!(
                pat,
                Pat::Attribute(..)
                    | Pat::Element(_)
                    | Pat::Text
                    | Pat::List(_)
                    | Pat::Group(..)
                    | Pat::Interleave(..)
                    | Pat::OneOrMore(_)
                    | Pat::Empty
            )
        {
            return prohibited(name, "data/except");
        }
        // list//(list | ref | attribute | text | interleave)
        if path.list
            && matches!(
                pat,
                Pat::List(_)
                    | Pat::Element(_)
                    | Pat::Attribute(..)
                    | Pat::Text
                    | Pat::Interleave(..)
            )
        {
            return prohibited(name, "list");
        }
        // attribute//(ref | attribute)
        if path.attribute && matches!(pat, Pat::Element(_) | Pat::Attribute(..)) {
            return prohibited(name, "attribute");
        }
        match pat {
            Pat::Choice(a, b) => {
                self.check(a, path)?;
                self.check(b, path)?;
            }
            Pat::Group(a, b) | Pat::Interleave(a, b) => {
                let inner = Path {
                    one_or_more_group: path.one_or_more_group || path.one_or_more,
                    ..path
                };
                self.check(a, inner)?;
                self.check(b, inner)?;
                // 7.3: no attribute name in both halves.
                if self.attribute_names(a).overlaps(&self.attribute_names(b)) {
                    return Err(error(
                        None,
                        format!("{name} has the same attribute twice (7.3)"),
                    ));
                }
                if let Pat::Interleave(..) = pat {
                    // 7.4.
                    if self.element_names(a).overlaps(&self.element_names(b)) {
                        return Err(error(
                            None,
                            "both halves of an interleave allow the same element (7.4)",
                        ));
                    }
                    if self.has_text(a) && self.has_text(b) {
                        return Err(error(None, "both halves of an interleave allow text (7.4)"));
                    }
                }
            }
            Pat::OneOrMore(a) => self.check(
                a,
                Path {
                    one_or_more: true,
                    ..path
                },
            )?,
            Pat::List(a) => self.check(a, Path { list: true, ..path })?,
            Pat::DataExcept(_, e) => self.check(
                e,
                Path {
                    except: true,
                    ..path
                },
            )?,
            Pat::Attribute(nc, v) => {
                // oneOrMore//(group | interleave)//attribute
                if path.one_or_more_group {
                    return prohibited("attribute", "a group or interleave inside oneOrMore");
                }
                if self.pats.name_classes[nc as usize].is_infinite() && !path.one_or_more {
                    return Err(error(
                        None,
                        "an attribute with anyName or nsName must be inside oneOrMore (7.3)",
                    ));
                }
                self.check(
                    v,
                    Path {
                        attribute: true,
                        ..path
                    },
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    fn attribute_names(&mut self, p: Id) -> Names {
        if let Some(n) = self.attributes.get(&p) {
            return n.clone();
        }
        let mut out = Names::default();
        match self.pats.get(p) {
            Pat::Choice(a, b) | Pat::Group(a, b) | Pat::Interleave(a, b) => {
                out = self.attribute_names(a);
                out.extend(&self.attribute_names(b));
            }
            Pat::OneOrMore(a) => out = self.attribute_names(a),
            Pat::Attribute(nc, _) => out.add(&self.pats.name_classes[nc as usize]),
            _ => {}
        }
        self.attributes.insert(p, out.clone());
        out
    }

    fn element_names(&mut self, p: Id) -> Names {
        if let Some(n) = self.elements.get(&p) {
            return n.clone();
        }
        let mut out = Names::default();
        match self.pats.get(p) {
            Pat::Choice(a, b) | Pat::Group(a, b) | Pat::Interleave(a, b) => {
                out = self.element_names(a);
                out.extend(&self.element_names(b));
            }
            Pat::OneOrMore(a) => out = self.element_names(a),
            Pat::Element(e) => {
                let nc = self.pats.elements[e as usize].name;
                out.add(&self.pats.name_classes[nc as usize]);
            }
            _ => {}
        }
        self.elements.insert(p, out.clone());
        out
    }

    fn has_text(&mut self, p: Id) -> bool {
        if let Some(&t) = self.text.get(&p) {
            return t;
        }
        let t = match self.pats.get(p) {
            Pat::Text => true,
            Pat::Choice(a, b) | Pat::Group(a, b) | Pat::Interleave(a, b) => {
                self.has_text(a) || self.has_text(b)
            }
            Pat::OneOrMore(a) => self.has_text(a),
            _ => false,
        };
        self.text.insert(p, t);
        t
    }

    fn content_type(&mut self, p: Id) -> Option<ContentType> {
        if let Some(&c) = self.content_types.get(&p) {
            return c;
        }
        let ct = match self.pats.get(p) {
            Pat::Value(_) | Pat::Data(_) | Pat::DataExcept(..) | Pat::List(_) => {
                Some(ContentType::Simple)
            }
            Pat::Empty | Pat::NotAllowed | Pat::Attribute(..) => Some(ContentType::Empty),
            Pat::Text | Pat::Element(_) => Some(ContentType::Complex),
            Pat::Choice(a, b) => match (self.content_type(a), self.content_type(b)) {
                (Some(x), Some(y)) => Some(x.max(y)),
                _ => None,
            },
            Pat::Group(a, b) | Pat::Interleave(a, b) => {
                match (self.content_type(a), self.content_type(b)) {
                    (Some(x), Some(y)) if groupable(x, y) => Some(x.max(y)),
                    _ => None,
                }
            }
            Pat::OneOrMore(a) => self.content_type(a).filter(|&x| groupable(x, x)),
            Pat::After(..) => None,
        };
        self.content_types.insert(p, ct);
        ct
    }
}
