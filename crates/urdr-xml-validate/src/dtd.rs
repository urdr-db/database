//! DTD validation: the validity constraints of XML 1.0 (package SA-10,
//! decision `dtd-validation`).
//!
//! The parser keeps a document's declarations as a
//! [`DocumentType`](urdr_xml_parse::doctype::DocumentType)
//! ([`urdr_xml_parse::parse_document`]); [`validate`] checks the
//! declarations themselves and then a document tree against them: element
//! content, attribute types, required and fixed attributes, ID uniqueness
//! and IDREF targets, entity and notation names, the root element type.
//! The parser notes the few problems a tree cannot show, such as a
//! standalone document that takes a default from an external declaration;
//! they are reported here too.
//!
//! Names are compared as written (`prefix:local`), as XML 1.0 defines
//! validity before namespaces; namespace declarations count as attributes.
//! Element content is matched by a small nondeterministic automaton per
//! content model (Thompson's construction): DTD content models have no
//! counters, so it is linear in the children.

use std::collections::{HashMap, HashSet};
use std::fmt;

use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::doctype::{
    AttType, AttributeDecl, ContentParticle, ContentSpec, ContentTerm, DefaultDecl, DocumentType,
    ElementDecl, Occurs,
};

/// One validity error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtdError {
    /// Where: a path such as `/doc/p[2]/@id`, or empty for an error in
    /// the declarations.
    pub path: String,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for DtdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

/// Checks the declarations of `dtd` and the document (or element) `node`
/// against them.
///
/// # Errors
/// Every validity error found, in document order after the errors in the
/// declarations.
pub fn validate(dtd: &DocumentType, node: &NodeHandle) -> Result<(), Vec<DtdError>> {
    let mut v = Validator::new(dtd);
    v.declarations();
    let root = match node.kind() {
        NodeKind::Document => node.children().find(|c| c.kind() == NodeKind::Element),
        NodeKind::Element => Some(node.clone()),
        _ => None,
    };
    if let Some(root) = root {
        let name = lexical(&root);
        if name != dtd.name {
            v.error(
                format!("/{name}"),
                format!(
                    "the root element is '{name}', but the document type declaration names '{}'",
                    dtd.name
                ),
            );
        }
        v.element(&root, &format!("/{name}"));
        v.idrefs();
    }
    if v.errors.is_empty() {
        Ok(())
    } else {
        Err(v.errors)
    }
}

/// An element type's declaration, compiled.
struct Element<'d> {
    decl: &'d ElementDecl,
    /// For element content, the automaton.
    automaton: Option<Automaton>,
}

struct Validator<'d> {
    dtd: &'d DocumentType,
    elements: HashMap<&'d str, Element<'d>>,
    /// The binding attribute declarations (the first per name) of each
    /// element type, in order.
    attributes: HashMap<&'d str, Vec<&'d AttributeDecl>>,
    /// Unparsed entities.
    unparsed: HashSet<&'d str>,
    notations: HashSet<&'d str>,
    ids: HashSet<String>,
    /// IDREF values and where they were seen.
    idrefs: Vec<(String, String)>,
    errors: Vec<DtdError>,
}

impl<'d> Validator<'d> {
    fn new(dtd: &'d DocumentType) -> Self {
        let mut elements = HashMap::new();
        for e in &dtd.elements {
            elements.entry(e.name.as_str()).or_insert_with(|| Element {
                decl: e,
                automaton: match &e.content {
                    ContentSpec::Children(p) => Some(Automaton::new(p)),
                    _ => None,
                },
            });
        }
        let mut attributes: HashMap<&str, Vec<&AttributeDecl>> = HashMap::new();
        for a in &dtd.attributes {
            let list = attributes.entry(a.element.as_str()).or_default();
            if !list.iter().any(|b| b.name == a.name) {
                list.push(a);
            }
        }
        let mut seen = HashSet::new();
        let unparsed = dtd
            .entities
            .iter()
            .filter(|e| seen.insert(e.name.as_str()))
            .filter(|e| e.notation.is_some())
            .map(|e| e.name.as_str())
            .collect();
        Self {
            dtd,
            elements,
            attributes,
            unparsed,
            notations: dtd.notations.iter().map(|n| n.name.as_str()).collect(),
            ids: HashSet::new(),
            idrefs: Vec::new(),
            errors: Vec::new(),
        }
    }

    fn error(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.errors.push(DtdError {
            path: path.into(),
            message: message.into(),
        });
    }

    /// The constraints on the declarations themselves.
    fn declarations(&mut self) {
        let dtd = self.dtd;
        if !dtd.complete {
            self.error(
                "",
                "part of the DTD was not read, so the document cannot be validated",
            );
        }
        for p in &dtd.problems {
            self.error("", p.clone());
        }
        let mut names = HashSet::new();
        for e in &dtd.elements {
            if !names.insert(e.name.as_str()) {
                self.error(
                    "",
                    format!("the element type '{}' is declared more than once", e.name),
                );
            }
            if let ContentSpec::Mixed(types) = &e.content {
                let mut seen = HashSet::new();
                for t in types {
                    if !seen.insert(t) {
                        self.error(
                            "",
                            format!(
                                "the mixed content of '{}' names '{t}' more than once",
                                e.name
                            ),
                        );
                    }
                }
            }
        }
        let mut notations = HashSet::new();
        for n in &dtd.notations {
            if !notations.insert(n.name.as_str()) {
                self.error(
                    "",
                    format!("the notation '{}' is declared more than once", n.name),
                );
            }
        }
        for e in &dtd.entities {
            if let Some(n) = &e.notation
                && !self.notations.contains(n.as_str())
            {
                self.error(
                    "",
                    format!(
                        "the unparsed entity '{}' names the undeclared notation '{n}'",
                        e.name
                    ),
                );
            }
        }
        for a in &dtd.attributes {
            let tokens = match &a.ty {
                AttType::Notation(t) | AttType::Enumeration(t) => Some(t),
                _ => None,
            };
            if let Some(tokens) = tokens {
                let mut seen = HashSet::new();
                for t in tokens {
                    if !seen.insert(t) {
                        self.error(
                            "",
                            format!(
                                "the type of attribute '{}' of '{}' lists '{t}' more than once",
                                a.name, a.element
                            ),
                        );
                    }
                }
            }
            if let AttType::Notation(names) = &a.ty {
                for n in names {
                    if !self.notations.contains(n.as_str()) {
                        self.error(
                            "",
                            format!(
                                "attribute '{}' of '{}' names the undeclared notation '{n}'",
                                a.name, a.element
                            ),
                        );
                    }
                }
            }
            if let Some(v) = a.default.value() {
                if a.ty == AttType::Id {
                    self.error(
                        "",
                        format!(
                            "the ID attribute '{}' of '{}' must be #IMPLIED or #REQUIRED",
                            a.name, a.element
                        ),
                    );
                } else if let Some(why) = lexical_error(&a.ty, v) {
                    self.error(
                        "",
                        format!(
                            "the default of attribute '{}' of '{}' {why}",
                            a.name, a.element
                        ),
                    );
                }
            }
        }
        let mut elements: Vec<&&str> = self.attributes.keys().collect();
        elements.sort();
        let mut found = Vec::new();
        for e in elements {
            let list = &self.attributes[*e];
            if list.iter().filter(|a| a.ty == AttType::Id).count() > 1 {
                found.push(format!(
                    "the element type '{e}' has more than one ID attribute"
                ));
            }
            let notation = list
                .iter()
                .filter(|a| matches!(a.ty, AttType::Notation(_)))
                .count();
            if notation > 1 {
                found.push(format!(
                    "the element type '{e}' has more than one NOTATION attribute"
                ));
            }
            if notation > 0
                && self
                    .elements
                    .get(*e)
                    .is_some_and(|d| d.decl.content == ContentSpec::Empty)
            {
                found.push(format!(
                    "the element type '{e}' is declared EMPTY and has a NOTATION attribute"
                ));
            }
        }
        for m in found {
            self.error("", m);
        }
    }

    fn element(&mut self, el: &NodeHandle, path: &str) {
        let name = lexical(el);
        self.attributes_of(el, &name, path);
        let decl = self.elements.get(name.as_str()).map(|e| e.decl);
        let Some(decl) = decl else {
            self.error(path, format!("the element type '{name}' is not declared"));
            self.children(el, path);
            return;
        };
        match &decl.content {
            ContentSpec::Empty => {
                if el.children().next().is_some() {
                    self.error(path, format!("'{name}' is declared EMPTY but has content"));
                }
            }
            ContentSpec::Any => {}
            ContentSpec::Mixed(types) => {
                for c in el.children().filter(|c| c.kind() == NodeKind::Element) {
                    let n = lexical(&c);
                    if !types.contains(&n) {
                        self.error(
                            path,
                            format!("'{n}' is not allowed in the mixed content of '{name}'"),
                        );
                    }
                }
            }
            ContentSpec::Children(_) => {
                let mut children = Vec::new();
                for c in el.children() {
                    match c.kind() {
                        NodeKind::Element => children.push(lexical(&c)),
                        NodeKind::Text if !c.string_value().chars().all(is_space) => {
                            self.error(
                                path,
                                format!("'{name}' has element content but holds text"),
                            );
                        }
                        _ => {}
                    }
                }
                let ok = self
                    .elements
                    .get(name.as_str())
                    .and_then(|e| e.automaton.as_ref())
                    .is_some_and(|a| a.matches(&children));
                if !ok {
                    self.error(
                        path,
                        format!(
                            "the content of '{name}' ({}) does not match its declaration",
                            children.join(", ")
                        ),
                    );
                }
            }
        }
        if self.dtd.standalone
            && decl.external
            && matches!(decl.content, ContentSpec::Children(_))
            && el
                .children()
                .any(|c| c.kind() == NodeKind::Text && !c.string_value().is_empty())
        {
            self.error(
                path,
                format!(
                    "the standalone document has whitespace in '{name}', whose element content is declared externally"
                ),
            );
        }
        self.children(el, path);
    }

    fn children(&mut self, el: &NodeHandle, path: &str) {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for c in el.children().filter(|c| c.kind() == NodeKind::Element) {
            let n = lexical(&c);
            let i = counts.entry(n.clone()).or_default();
            *i += 1;
            let p = format!("{path}/{n}[{i}]");
            self.element(&c, &p);
        }
    }

    fn attributes_of(&mut self, el: &NodeHandle, name: &str, path: &str) {
        let mut present: Vec<(String, String)> = el
            .attributes()
            .map(|a| (lexical(&a), a.string_value()))
            .collect();
        present.extend(namespace_declarations(el));
        let decls = self.attributes.get(name).cloned().unwrap_or_default();
        for (attr, value) in &present {
            let at = format!("{path}/@{attr}");
            let Some(d) = decls.iter().find(|d| d.name == *attr) else {
                self.error(
                    at,
                    format!("the attribute '{attr}' of '{name}' is not declared"),
                );
                continue;
            };
            if let DefaultDecl::Fixed(f) = &d.default
                && f != value
            {
                self.error(
                    &at,
                    format!("the value '{value}' differs from the #FIXED value '{f}'"),
                );
            }
            if let Some(why) = lexical_error(&d.ty, value) {
                self.error(&at, format!("the value {why}"));
                continue;
            }
            let names = matches!(
                d.ty,
                AttType::Id
                    | AttType::Idref
                    | AttType::Idrefs
                    | AttType::Entity
                    | AttType::Entities
                    | AttType::Notation(_)
            );
            if self.dtd.namespaces && names && value.contains(':') {
                self.error(
                    &at,
                    format!("the value '{value}' holds a colon, which a namespace-aware document does not allow here"),
                );
            }
            match &d.ty {
                AttType::Id => {
                    if !self.ids.insert(value.clone()) {
                        self.error(&at, format!("the ID '{value}' is used more than once"));
                    }
                }
                AttType::Idref | AttType::Idrefs => {
                    for v in value.split(' ') {
                        self.idrefs.push((v.to_owned(), at.clone()));
                    }
                }
                AttType::Entity | AttType::Entities => {
                    for v in value.split(' ') {
                        if !self.unparsed.contains(v) {
                            self.error(&at, format!("'{v}' is not an unparsed entity"));
                        }
                    }
                }
                _ => {}
            }
        }
        for d in decls {
            if d.default == DefaultDecl::Required && !present.iter().any(|(n, _)| *n == d.name) {
                self.error(
                    path,
                    format!("the required attribute '{}' of '{name}' is missing", d.name),
                );
            }
        }
    }

    fn idrefs(&mut self) {
        let refs = std::mem::take(&mut self.idrefs);
        for (v, at) in refs {
            if !self.ids.contains(&v) {
                self.error(at, format!("no element has the ID '{v}'"));
            }
        }
    }
}

/// The name of an element or attribute as written.
fn lexical(n: &NodeHandle) -> String {
    match n.name() {
        Some(q) => match q.prefix() {
            Some(p) if !p.is_empty() => format!("{p}:{}", q.local_name()),
            _ => q.local_name().to_owned(),
        },
        None => String::new(),
    }
}

/// The namespace declarations on an element, as `xmlns` attributes: the
/// bindings in scope that its parent does not have.
fn namespace_declarations(el: &NodeHandle) -> Vec<(String, String)> {
    let mine = el.tree().in_scope_namespaces(el.key());
    let parent = match el.parent() {
        Some(p) if p.kind() == NodeKind::Element => p.tree().in_scope_namespaces(p.key()),
        _ => Vec::new(),
    };
    let attr = |prefix: &str| {
        if prefix.is_empty() {
            "xmlns".to_owned()
        } else {
            format!("xmlns:{prefix}")
        }
    };
    let mut out = Vec::new();
    for (p, u) in &mine {
        if &**p == "xml" {
            continue;
        }
        if !parent.iter().any(|(q, v)| q == p && v == u) {
            out.push((attr(p), u.to_string()));
        }
    }
    // An undeclared default namespace.
    if parent.iter().any(|(q, _)| q.is_empty()) && !mine.iter().any(|(q, _)| q.is_empty()) {
        out.push(("xmlns".to_owned(), String::new()));
    }
    out
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// Why `value` is not a lexically correct value of type `ty`, if it is not.
fn lexical_error(ty: &AttType, value: &str) -> Option<String> {
    let names = |v: &str| !v.is_empty() && v.split(' ').all(is_name);
    let tokens = |v: &str| !v.is_empty() && v.split(' ').all(is_nmtoken);
    let ok = match ty {
        AttType::Cdata => true,
        AttType::Id | AttType::Idref | AttType::Entity => is_name(value),
        AttType::Idrefs | AttType::Entities => names(value),
        AttType::Nmtoken => is_nmtoken(value),
        AttType::Nmtokens => tokens(value),
        AttType::Notation(list) | AttType::Enumeration(list) => {
            return (!list.iter().any(|t| t == value))
                .then(|| format!("'{value}' is not one of {}", list.join(", ")));
        }
    };
    let what = match ty {
        AttType::Idrefs | AttType::Entities => "names",
        AttType::Nmtoken => "a name token",
        AttType::Nmtokens => "name tokens",
        _ => "a name",
    };
    (!ok).then(|| format!("'{value}' is not {what}"))
}

/// `NameStartChar` of XML 1.0 fifth edition.
fn is_name_start(c: char) -> bool {
    matches!(c, ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

fn is_name(s: &str) -> bool {
    let mut cs = s.chars();
    cs.next().is_some_and(is_name_start) && cs.all(is_name_char)
}

fn is_nmtoken(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_name_char)
}

/// A content model as a nondeterministic automaton with epsilon moves.
struct Automaton {
    /// Per state: moves on a name, and epsilon moves.
    states: Vec<State>,
    start: usize,
    end: usize,
}

#[derive(Default)]
struct State {
    on: Vec<(String, usize)>,
    epsilon: Vec<usize>,
}

impl Automaton {
    fn new(p: &ContentParticle) -> Self {
        let mut a = Self {
            states: Vec::new(),
            start: 0,
            end: 0,
        };
        let (s, e) = a.particle(p);
        a.start = s;
        a.end = e;
        a
    }

    fn state(&mut self) -> usize {
        self.states.push(State::default());
        self.states.len() - 1
    }

    /// Builds `p`; returns its entry and exit states.
    fn particle(&mut self, p: &ContentParticle) -> (usize, usize) {
        let (s, e) = match &p.term {
            ContentTerm::Name(n) => {
                let s = self.state();
                let e = self.state();
                self.states[s].on.push((n.clone(), e));
                (s, e)
            }
            ContentTerm::Sequence(items) => {
                let s = self.state();
                let mut at = s;
                for i in items {
                    let (is, ie) = self.particle(i);
                    self.states[at].epsilon.push(is);
                    at = ie;
                }
                (s, at)
            }
            ContentTerm::Choice(items) => {
                let s = self.state();
                let e = self.state();
                for i in items {
                    let (is, ie) = self.particle(i);
                    self.states[s].epsilon.push(is);
                    self.states[ie].epsilon.push(e);
                }
                (s, e)
            }
        };
        match p.occurs {
            Occurs::Once => (s, e),
            Occurs::Optional => {
                self.states[s].epsilon.push(e);
                (s, e)
            }
            Occurs::OneOrMore => {
                self.states[e].epsilon.push(s);
                (s, e)
            }
            Occurs::ZeroOrMore => {
                self.states[s].epsilon.push(e);
                self.states[e].epsilon.push(s);
                (s, e)
            }
        }
    }

    fn closure(&self, set: &mut [bool]) {
        let mut stack: Vec<usize> = (0..set.len()).filter(|i| set[*i]).collect();
        while let Some(i) = stack.pop() {
            for &j in &self.states[i].epsilon {
                if !set[j] {
                    set[j] = true;
                    stack.push(j);
                }
            }
        }
    }

    fn matches(&self, children: &[String]) -> bool {
        let mut set = vec![false; self.states.len()];
        set[self.start] = true;
        self.closure(&mut set);
        for c in children {
            let mut next = vec![false; self.states.len()];
            for (i, on) in set.iter().enumerate() {
                if *on {
                    for (n, j) in &self.states[i].on {
                        if n == c {
                            next[*j] = true;
                        }
                    }
                }
            }
            self.closure(&mut next);
            if !next.iter().any(|b| *b) {
                return false;
            }
            set = next;
        }
        set[self.end]
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use urdr_xml_parse::{ParseOptions, parse_document};

    fn check(xml: &str) -> Vec<String> {
        let (tree, dtd) = parse_document(xml.as_bytes(), ParseOptions::default()).unwrap();
        match validate(&dtd.unwrap(), &tree.root_handle()) {
            Ok(()) => Vec::new(),
            Err(e) => e.iter().map(ToString::to_string).collect(),
        }
    }

    const DTD: &str = r"<!DOCTYPE doc [
        <!ELEMENT doc (head, p+)>
        <!ELEMENT head (#PCDATA)>
        <!ELEMENT p (#PCDATA | b)*>
        <!ELEMENT b EMPTY>
        <!ATTLIST p id ID #IMPLIED ref IDREF #IMPLIED kind (a|b) 'a' v CDATA #FIXED 'x'>
        <!ATTLIST doc n NMTOKEN #REQUIRED>
    ]>";

    #[test]
    fn a_valid_document_passes() {
        let doc =
            format!("{DTD}<doc n='1'>\n <head>t</head>\n <p id='a'>x<b/></p><p ref='a'/></doc>");
        assert_eq!(check(&doc), Vec::<String>::new());
    }

    #[test]
    fn content_and_attributes_are_checked() {
        let doc = format!(
            "{DTD}<doc><p id='a' kind='c' v='y'>x<head/></p><p id='a' ref='z'><b>t</b></p></doc>"
        );
        assert_eq!(
            check(&doc),
            [
                "/doc: the required attribute 'n' of 'doc' is missing",
                "/doc: the content of 'doc' (p, p) does not match its declaration",
                "/doc/p[1]/@kind: the value 'c' is not one of a, b",
                "/doc/p[1]/@v: the value 'y' differs from the #FIXED value 'x'",
                "/doc/p[1]: 'head' is not allowed in the mixed content of 'p'",
                "/doc/p[2]/@id: the ID 'a' is used more than once",
                "/doc/p[2]/b[1]: 'b' is declared EMPTY but has content",
                "/doc/p[2]/@ref: no element has the ID 'z'",
            ]
        );
    }

    #[test]
    fn the_declarations_are_checked() {
        let doc = "<!DOCTYPE d [<!ELEMENT d ANY><!ELEMENT d EMPTY><!ATTLIST d a ID 'x' b (x|x) #IMPLIED>]><e/>";
        assert_eq!(
            check(doc),
            [
                "the element type 'd' is declared more than once",
                "the ID attribute 'a' of 'd' must be #IMPLIED or #REQUIRED",
                "the type of attribute 'b' of 'd' lists 'x' more than once",
                "/e: the root element is 'e', but the document type declaration names 'd'",
                "/e: the element type 'e' is not declared",
            ]
        );
    }

    #[test]
    fn the_parser_notes_what_a_tree_cannot_show() {
        let doc = "<?xml version='1.0' standalone='yes'?><!DOCTYPE d [\
            <!ELEMENT d (e*)><!ELEMENT e EMPTY><!ENTITY nothing ''>]>\
            <d><e>&nothing;</e>&#32;<![CDATA[]]></d>";
        assert_eq!(
            check(doc),
            [
                "'e' is declared EMPTY but holds an entity reference",
                "'d' is declared with element content but holds a character reference",
                "'d' is declared with element content but holds a CDATA section",
            ]
        );
    }

    #[test]
    fn content_models_match_by_automaton() {
        let p = |s: &str| {
            let doc =
                format!("<!DOCTYPE d [<!ELEMENT d {s}><!ELEMENT a EMPTY><!ELEMENT b EMPTY>]><d/>");
            let (_, dtd) = parse_document(doc.as_bytes(), ParseOptions::default()).unwrap();
            let dtd = dtd.unwrap();
            let ContentSpec::Children(p) = &dtd.elements[0].content else {
                panic!()
            };
            Automaton::new(p)
        };
        let names = |s: &str| -> Vec<String> { s.split_whitespace().map(str::to_owned).collect() };
        let m = p("((a, b)*, a?)");
        assert!(m.matches(&names("")));
        assert!(m.matches(&names("a b a b a")));
        assert!(!m.matches(&names("a a")));
        let m = p("(a | b)+");
        assert!(m.matches(&names("b a b")));
        assert!(!m.matches(&names("")));
    }
}
