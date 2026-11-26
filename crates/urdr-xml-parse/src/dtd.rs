//! The document type declaration: parsing the internal and external
//! subsets, and the entity and attribute-list declarations the parser needs
//! (XML 1.0 sections 2.8, 3.2, 3.3, 3.4, 4.1 to 4.7).
//!
//! The parser does not validate. It keeps entities, attribute types and
//! defaults for its own use, and every declaration in a
//! [`DocumentType`] for DTD validation, with the validity problems only
//! it can see, such as parameter-entity nesting (decision
//! `dtd-validation`).

use std::collections::HashMap;

use crate::chars::{
    is_char, is_name, is_name_char, is_name_start, is_pubid_char, is_referable, is_restricted,
    is_space,
};
use crate::doctype::{
    AttType, AttributeDecl, ContentParticle, ContentSpec, ContentTerm, DefaultDecl, DocumentType,
    ElementDecl, EntityDecl, NotationDecl, Occurs,
};
use crate::error::{Result, limit, wf};
use crate::{Budget, EntityResolver, Limits};

/// A declared entity.
#[derive(Debug, Clone)]
pub(crate) struct Entity {
    pub(crate) kind: EntityKind,
    /// Declared in the external subset or in an external parameter entity.
    pub(crate) external_decl: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum EntityKind {
    /// Replacement text, with character references and parameter-entity
    /// references already expanded.
    Internal(String),
    External {
        public_id: Option<String>,
        system_id: String,
        base: Option<String>,
    },
    /// An unparsed entity (`NDATA`): the parser keeps only its
    /// identifiers, for [`Parser::unparsed_entities`](crate::Parser::unparsed_entities).
    Unparsed {
        public_id: Option<String>,
        system_id: String,
        base: Option<String>,
    },
}

/// An attribute declared in an attribute-list declaration.
#[derive(Debug, Clone)]
pub(crate) struct AttDef {
    pub(crate) name: String,
    /// Not `CDATA`: the value is trimmed and its spaces collapsed.
    pub(crate) tokenized: bool,
    /// The normalized default value, unless `#REQUIRED` or `#IMPLIED`.
    pub(crate) default: Option<String>,
    /// The declared type, as far as identifiers are concerned.
    pub(crate) ty: crate::AttributeType,
    /// Declared in the external subset or an external parameter entity.
    pub(crate) external: bool,
}

/// What the parser keeps from the DTD.
#[derive(Debug, Default)]
pub(crate) struct Dtd {
    pub(crate) general: HashMap<String, Entity>,
    pub(crate) parameter: HashMap<String, Entity>,
    pub(crate) attlists: HashMap<String, Vec<AttDef>>,
    /// The DTD has an external subset or a parameter-entity reference, so
    /// an undeclared entity is not a well-formedness error (unless the
    /// document is standalone).
    pub(crate) has_external_or_pe: bool,
    /// An external parameter entity was not read; later entity and
    /// attribute-list declarations are not processed (section 5.1).
    pub(crate) skipping: bool,
    /// The document is XML 1.1, so character references may produce C0
    /// controls.
    pub(crate) xml11: bool,
    /// Every declaration, for validation.
    pub(crate) model: DocumentType,
    /// The content of each declared element type (the first declaration).
    pub(crate) content: HashMap<String, ContentKind>,
}

/// What an element type's declaration lets its content be, as far as the
/// parser's validity notes are concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContentKind {
    /// `EMPTY`: nothing at all, not even an entity reference.
    Empty,
    /// Element content: elements and whitespace, but no CDATA section and
    /// no character reference.
    Elements,
    /// `ANY`, mixed content, or not declared.
    Other,
}

/// How a general entity reference resolves.
pub(crate) enum Lookup<'d> {
    Predefined(char),
    Internal(&'d str),
    External {
        public_id: Option<&'d str>,
        system_id: &'d str,
        base: Option<&'d str>,
    },
    Unparsed,
    /// Not declared, and the DTD may not have been read in full.
    Skipped,
}

impl Dtd {
    /// The unparsed entities declared, each by its first declaration,
    /// with the system identifier resolved against the base URI of the
    /// entity that declares it.
    pub(crate) fn unparsed_entities(&self) -> Vec<crate::doctype::UnparsedEntity> {
        let mut out: Vec<crate::doctype::UnparsedEntity> = self
            .general
            .iter()
            .filter_map(|(name, e)| match &e.kind {
                EntityKind::Unparsed {
                    public_id,
                    system_id,
                    base,
                } => Some(crate::doctype::UnparsedEntity {
                    name: name.clone(),
                    system_id: match base {
                        Some(b) if !crate::uri::has_scheme(system_id) => {
                            crate::uri::resolve_reference(system_id, b)
                                .unwrap_or_else(|| system_id.clone())
                        }
                        _ => system_id.clone(),
                    },
                    public_id: public_id.clone(),
                }),
                _ => None,
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Resolves a general entity reference, raising the well-formedness
    /// errors "Entity Declared" and "Parsed Entity".
    pub(crate) fn lookup(&self, name: &str, standalone: bool) -> Result<Lookup<'_>> {
        let predefined = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "apos" => Some('\''),
            "quot" => Some('"'),
            _ => None,
        };
        if let Some(c) = predefined {
            return Ok(Lookup::Predefined(c));
        }
        let wfc_applies = !self.has_external_or_pe || standalone;
        match self.general.get(name) {
            Some(e) if e.external_decl && standalone => Err(wf(format!(
                "the standalone document refers to '{name}', which is declared in an external entity"
            ))),
            Some(e) => Ok(match &e.kind {
                EntityKind::Internal(s) => Lookup::Internal(s),
                EntityKind::External {
                    public_id,
                    system_id,
                    base,
                } => Lookup::External {
                    public_id: public_id.as_deref(),
                    system_id,
                    base: base.as_deref(),
                },
                EntityKind::Unparsed { .. } => Lookup::Unparsed,
            }),
            None if wfc_applies => Err(wf(format!("the entity '{name}' is not declared"))),
            None => Ok(Lookup::Skipped),
        }
    }

    /// Normalizes an attribute value (section 3.3.3) and appends it to
    /// `out`. `raw` is the literal between the quotes, with line ends
    /// already normalized.
    pub(crate) fn att_value(
        &self,
        raw: &str,
        standalone: bool,
        budget: &mut Budget,
        open: &mut Vec<String>,
        out: &mut String,
    ) -> Result<()> {
        let mut rest = raw;
        loop {
            // Most of a value is copied as it is, in one piece up to the
            // next character that means something here. Those are all
            // ASCII, so the piece ends between characters.
            let plain = rest
                .bytes()
                .position(|b| matches!(b, b'<' | b'&' | b'\t' | b'\n' | b'\r'))
                .unwrap_or(rest.len());
            let (copied, after) = rest.split_at(plain);
            out.push_str(copied);
            rest = after;
            let Some(c) = rest.chars().next() else {
                break;
            };
            match c {
                '<' => return Err(wf("'<' is not allowed in an attribute value")),
                '&' => {
                    let (reference, after) = split_reference(rest, self.xml11)?;
                    rest = after;
                    match reference {
                        Reference::Char(c) => out.push(c),
                        Reference::Entity(name) => match self.lookup(name, standalone)? {
                            Lookup::Predefined(c) => out.push(c),
                            Lookup::Internal(text) => {
                                if open.iter().any(|n| n == name) {
                                    return Err(wf(format!(
                                        "the entity '{name}' refers to itself"
                                    )));
                                }
                                budget.expand(text.len(), open.len() + 1, !open.is_empty())?;
                                open.push(name.to_owned());
                                self.att_value(text, standalone, budget, open, out)?;
                                open.pop();
                            }
                            Lookup::External { .. } | Lookup::Unparsed => {
                                return Err(wf(format!(
                                    "the attribute value refers to the external entity '{name}'"
                                )));
                            }
                            Lookup::Skipped => {}
                        },
                    }
                    continue;
                }
                '\t' | '\n' | '\r' => out.push(' '),
                c => out.push(c),
            }
            rest = &rest[c.len_utf8()..];
        }
        Ok(())
    }
}

/// A character or entity reference.
pub(crate) enum Reference<'a> {
    Char(char),
    Entity(&'a str),
}

/// Splits `&...;` off the start of `s`.
pub(crate) fn split_reference(s: &str, xml11: bool) -> Result<(Reference<'_>, &str)> {
    let body = &s[1..];
    let Some(end) = body.find(';') else {
        return Err(wf("a reference must end with ';'"));
    };
    let name = &body[..end];
    let rest = &body[end + 1..];
    if let Some(num) = name.strip_prefix('#') {
        return Ok((Reference::Char(char_reference(num, xml11)?), rest));
    }
    if !is_name(name) {
        return Err(wf(format!("'&{name};' is not a valid reference")));
    }
    Ok((Reference::Entity(name), rest))
}

/// The character of a character reference, without `&#` and `;`.
/// `xml11` also allows the C0 controls other than NUL.
pub(crate) fn char_reference(num: &str, xml11: bool) -> Result<char> {
    let value = if let Some(hex) = num.strip_prefix('x') {
        if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            None
        } else {
            u32::from_str_radix(hex, 16).ok()
        }
    } else if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
        None
    } else {
        num.parse().ok()
    };
    match value.and_then(char::from_u32) {
        Some(c) if is_referable(c, xml11) => Ok(c),
        _ => Err(wf(format!("'&#{num};' is not a valid character reference"))),
    }
}

/// The parsed `<!DOCTYPE ...>`.
#[derive(Debug, Clone)]
pub(crate) struct Doctype {
    pub(crate) name: String,
    pub(crate) public_id: Option<String>,
    pub(crate) system_id: Option<String>,
    pub(crate) internal_subset: Option<String>,
}

/// Reads DTD text: the doctype declaration, its internal subset, the
/// external subset and external parameter entities.
pub(crate) struct DtdReader<'p> {
    pub(crate) dtd: &'p mut Dtd,
    pub(crate) resolver: Option<&'p dyn EntityResolver>,
    pub(crate) limits: &'p Limits,
    pub(crate) budget: &'p mut Budget,
    pub(crate) standalone: bool,
    namespaces: bool,
    /// Parameter entities being read, to detect recursion.
    open: Vec<String>,
}

/// A piece of DTD text being scanned. In external text, parameter-entity
/// references inside declarations are replaced in place.
struct Src {
    chars: Vec<char>,
    pos: usize,
    external: bool,
    base: Option<String>,
    /// Where the replacement texts of parameter entities spliced in sit,
    /// as `start..end` character positions, for the PE nesting rules.
    regions: Vec<(usize, usize)>,
}

impl Src {
    fn new(text: &str, external: bool, base: Option<String>) -> Self {
        Self {
            chars: text.chars().collect(),
            pos: 0,
            external,
            base,
            regions: Vec::new(),
        }
    }

    /// The replacement texts that hold position `pos`.
    fn regions_at(&self, pos: usize) -> Vec<usize> {
        (0..self.regions.len())
            .filter(|i| (self.regions[*i].0..self.regions[*i].1).contains(&pos))
            .collect()
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn at(&self, s: &str) -> bool {
        (self.pos..)
            .zip(s.chars())
            .all(|(i, c)| self.chars.get(i) == Some(&c))
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.at(s) {
            self.pos += s.chars().count();
            true
        } else {
            false
        }
    }

    fn eof(&self) -> bool {
        self.pos >= self.chars.len()
    }

    fn skip_space(&mut self) -> bool {
        let start = self.pos;
        while self.peek().is_some_and(is_space) {
            self.pos += 1;
        }
        self.pos > start
    }

    fn name(&mut self) -> Result<String> {
        let start = self.pos;
        if !self.peek().is_some_and(is_name_start) {
            return Err(wf("a name is expected in the DTD"));
        }
        while self.peek().is_some_and(is_name_char) {
            self.pos += 1;
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn nmtoken(&mut self) -> Result<String> {
        let start = self.pos;
        while self.peek().is_some_and(is_name_char) {
            self.pos += 1;
        }
        if start == self.pos {
            return Err(wf("a name token is expected in the DTD"));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    /// A quoted literal, returned without its quotes.
    fn quoted(&mut self) -> Result<String> {
        let Some(q @ ('"' | '\'')) = self.peek() else {
            return Err(wf("a quoted literal is expected in the DTD"));
        };
        self.pos += 1;
        let start = self.pos;
        while self.peek().is_some_and(|c| c != q) {
            self.pos += 1;
        }
        if self.eof() {
            return Err(wf("a literal in the DTD is not closed"));
        }
        let s = self.chars[start..self.pos].iter().collect();
        self.pos += 1;
        Ok(s)
    }

    /// Text up to `end`, consuming `end`.
    fn until(&mut self, end: &str) -> Result<String> {
        let start = self.pos;
        while !self.at(end) {
            if self.eof() {
                return Err(wf(format!("'{end}' is missing in the DTD")));
            }
            self.pos += 1;
        }
        let s = self.chars[start..self.pos].iter().collect();
        self.pos += end.chars().count();
        Ok(s)
    }
}

impl<'p> DtdReader<'p> {
    pub(crate) fn new(
        dtd: &'p mut Dtd,
        resolver: Option<&'p dyn EntityResolver>,
        limits: &'p Limits,
        budget: &'p mut Budget,
        standalone: bool,
        namespaces: bool,
    ) -> Self {
        Self {
            dtd,
            resolver,
            limits,
            budget,
            standalone,
            namespaces,
            open: Vec::new(),
        }
    }

    /// Parses `<!DOCTYPE ...>` including the internal subset.
    pub(crate) fn doctype(&mut self, text: &str, base: Option<&str>) -> Result<Doctype> {
        let xml11 = self.dtd.xml11;
        if let Some(c) = text
            .chars()
            .find(|c| !is_char(*c) || (xml11 && is_restricted(*c)))
        {
            return Err(wf(format!(
                "character U+{:04X} is not allowed",
                u32::from(c)
            )));
        }
        let mut s = Src::new(text, false, base.map(str::to_owned));
        if !s.eat("<!DOCTYPE") {
            return Err(wf("expected '<!DOCTYPE'"));
        }
        if !s.skip_space() {
            return Err(wf("whitespace is required after '<!DOCTYPE'"));
        }
        let name = s.name()?;
        let had_space = s.skip_space();
        let (public_id, system_id) = if s.at("SYSTEM") || s.at("PUBLIC") {
            if !had_space {
                return Err(wf("whitespace is required before the external ID"));
            }
            let (p, sys) = external_id(&mut s, false)?;
            s.skip_space();
            (p, sys)
        } else {
            (None, None)
        };
        let mut internal_subset = None;
        if s.eat("[") {
            let start = s.pos;
            self.subset(&mut s, 0)?;
            if !s.at("]") {
                return Err(wf("the internal subset must end with ']'"));
            }
            internal_subset = Some(s.chars[start..s.pos].iter().collect());
            s.pos += 1;
            s.skip_space();
        }
        if !s.eat(">") || !s.eof() {
            return Err(wf("the document type declaration must end with '>'"));
        }
        Ok(Doctype {
            name,
            public_id,
            system_id,
            internal_subset,
        })
    }

    /// Reads the external subset, after the internal subset.
    pub(crate) fn external_subset(&mut self, text: &str, base: Option<String>) -> Result<()> {
        let mut s = Src::new(text, true, base);
        self.subset(&mut s, 0)?;
        if !s.eof() {
            return Err(wf("unexpected content in the external subset"));
        }
        Ok(())
    }

    /// `intSubset` or `extSubsetDecl`: declarations until the end of the
    /// text, a `]` (internal subset) or `]]>` (an included section).
    fn subset(&mut self, s: &mut Src, sections: usize) -> Result<()> {
        loop {
            s.skip_space();
            if s.eof() {
                return Ok(());
            }
            if sections > 0 && s.at("]]>") {
                return Ok(());
            }
            if !s.external && s.at("]") {
                return Ok(());
            }
            let start = s.pos;
            if s.at("%") {
                self.decl_sep_reference(s)?;
            } else if s.eat("<!--") {
                comment(s)?;
            } else if s.eat("<?") {
                pi(s)?;
            } else if s.eat("<!ELEMENT") {
                self.element_decl(s)?;
                self.nesting(s, start, s.pos - 1, "an element type declaration");
            } else if s.eat("<!ATTLIST") {
                self.attlist_decl(s)?;
                self.nesting(s, start, s.pos - 1, "an attribute-list declaration");
            } else if s.eat("<!ENTITY") {
                self.entity_decl(s)?;
                self.nesting(s, start, s.pos - 1, "an entity declaration");
            } else if s.eat("<!NOTATION") {
                self.notation_decl(s)?;
                self.nesting(s, start, s.pos - 1, "a notation declaration");
            } else if s.at("<![") {
                if !s.external {
                    return Err(wf(
                        "conditional sections are only allowed in the external subset",
                    ));
                }
                s.pos += 3;
                self.conditional(s, sections, start)?;
            } else {
                return Err(wf("a markup declaration is expected in the DTD"));
            }
        }
    }

    /// `%name;` between declarations.
    fn decl_sep_reference(&mut self, s: &mut Src) -> Result<()> {
        let name = pe_name(s)?;
        self.dtd.has_external_or_pe = true;
        // The replacement text must hold whole declarations
        // (WFC: PE Between Declarations), so it is read on its own.
        let entity = self.dtd.parameter.get(&name).cloned();
        match entity.map(|e| e.kind) {
            Some(EntityKind::Internal(text)) => {
                self.enter(&name, text.len())?;
                let mut inner = Src::new(&text, s.external, s.base.clone());
                self.subset(&mut inner, 0)?;
                if !inner.eof() {
                    return Err(wf(format!(
                        "the parameter entity '{name}' does not contain complete declarations"
                    )));
                }
                self.open.pop();
            }
            Some(EntityKind::External {
                public_id,
                system_id,
                base,
            }) => match self.load(public_id.as_deref(), &system_id, base.as_deref())? {
                Some((text, new_base)) => {
                    self.enter(&name, text.len())?;
                    let mut inner = Src::new(&text, true, Some(new_base));
                    self.subset(&mut inner, 0)?;
                    if !inner.eof() {
                        return Err(wf(format!(
                            "the parameter entity '{name}' does not contain complete declarations"
                        )));
                    }
                    self.open.pop();
                }
                None => self.dtd.skipping |= !self.standalone,
            },
            Some(EntityKind::Unparsed { .. }) => unreachable_unparsed()?,
            None => self.dtd.skipping |= !self.standalone,
        }
        Ok(())
    }

    fn enter(&mut self, name: &str, len: usize) -> Result<()> {
        if self.open.iter().any(|n| n == name) {
            return Err(wf(format!(
                "the parameter entity '{name}' refers to itself"
            )));
        }
        self.budget.expand(len, self.open.len() + 1, true)?;
        self.open.push(name.to_owned());
        Ok(())
    }

    /// Replaces the parameter-entity reference just read in external text
    /// by its replacement text, padded with spaces (section 4.4.8).
    fn splice(&mut self, s: &mut Src, name: &str) -> Result<()> {
        let end = s.pos;
        let start = end - name.chars().count() - 2;
        let text = match self.dtd.parameter.get(name).map(|e| e.kind.clone()) {
            Some(EntityKind::Internal(text)) => text,
            Some(EntityKind::External {
                public_id,
                system_id,
                base,
            }) => match self.load(public_id.as_deref(), &system_id, base.as_deref())? {
                Some((text, _)) => text,
                None => {
                    self.dtd.skipping |= !self.standalone;
                    String::new()
                }
            },
            Some(EntityKind::Unparsed { .. }) => String::new(),
            None => {
                self.dtd.skipping |= !self.standalone;
                String::new()
            }
        };
        self.budget.expand(text.len(), 1, true)?;
        let mut replacement = vec![' '];
        replacement.extend(text.chars());
        replacement.push(' ');
        let len = replacement.len();
        s.chars.splice(start..end, replacement);
        for r in &mut s.regions {
            if r.0 >= end {
                r.0 = r.0 + len - (end - start);
            }
            if r.1 >= end {
                r.1 = r.1 + len - (end - start);
            }
        }
        // The padding spaces are outside the replacement text.
        s.regions.push((start + 1, start + len - 1));
        s.pos = start;
        Ok(())
    }

    /// Skips whitespace; in external text also expands parameter-entity
    /// references. Returns whether anything was skipped.
    fn space(&mut self, s: &mut Src) -> Result<bool> {
        let mut any = false;
        loop {
            any |= s.skip_space();
            if s.external && s.at("%") && s.chars.get(s.pos + 1).copied().is_some_and(is_name_start)
            {
                let name = pe_name(s)?;
                self.splice(s, &name)?;
                continue;
            }
            return Ok(any);
        }
    }

    /// Notes a validity problem when `open` and `close` are not in the
    /// same parameter-entity replacement texts (the VCs Proper
    /// Declaration/PE Nesting, Proper Group/PE Nesting and Proper
    /// Conditional Section/PE Nesting).
    fn nesting(&mut self, s: &Src, open: usize, close: usize, what: &str) {
        if !s.regions.is_empty() && s.regions_at(open) != s.regions_at(close) {
            self.dtd.model.problems.push(format!(
                "{what} starts and ends in different parameter-entity replacement texts"
            ));
        }
    }

    fn require_space(&mut self, s: &mut Src, after: &str) -> Result<()> {
        if self.space(s)? {
            Ok(())
        } else {
            Err(wf(format!("whitespace is required after {after}")))
        }
    }

    fn end_decl(&mut self, s: &mut Src, what: &str) -> Result<()> {
        self.space(s)?;
        if s.eat(">") {
            Ok(())
        } else {
            Err(wf(format!("the {what} declaration must end with '>'")))
        }
    }

    fn element_decl(&mut self, s: &mut Src) -> Result<()> {
        let external = s.external;
        self.require_space(s, "'<!ELEMENT'")?;
        let name = s.name()?;
        self.require_space(s, "the element name")?;
        let content = if s.eat("EMPTY") {
            ContentSpec::Empty
        } else if s.eat("ANY") {
            ContentSpec::Any
        } else {
            let open = s.pos;
            if !s.eat("(") {
                return Err(wf("a content model is expected"));
            }
            self.space(s)?;
            if s.eat("#PCDATA") {
                self.space(s)?;
                let mut names = Vec::new();
                while s.eat("|") {
                    self.space(s)?;
                    names.push(s.name()?);
                    self.space(s)?;
                }
                let close = s.pos;
                if !s.eat(")") {
                    return Err(wf("a mixed content model must end with ')'"));
                }
                self.nesting(s, open, close, "a content model group");
                if names.is_empty() {
                    s.eat("*");
                } else if !s.eat("*") {
                    return Err(wf("a mixed content model with names must end with ')*'"));
                }
                ContentSpec::Mixed(names)
            } else {
                ContentSpec::Children(self.content_group(s, open)?)
            }
        };
        self.end_decl(s, "element")?;
        if !self.dtd.skipping {
            let kind = match content {
                ContentSpec::Empty => ContentKind::Empty,
                ContentSpec::Children(_) => ContentKind::Elements,
                _ => ContentKind::Other,
            };
            self.dtd.content.entry(name.clone()).or_insert(kind);
            self.dtd.model.elements.push(ElementDecl {
                name,
                content,
                external,
            });
        }
        Ok(())
    }

    /// The rest of a `choice` or `seq` after `(` and whitespace.
    fn content_group(&mut self, s: &mut Src, open: usize) -> Result<ContentParticle> {
        let mut separator = None;
        let mut items = Vec::new();
        loop {
            items.push(self.content_particle(s)?);
            self.space(s)?;
            match s.peek() {
                Some(')') => {
                    self.nesting(s, open, s.pos, "a content model group");
                    s.pos += 1;
                    break;
                }
                Some(c @ ('|' | ',')) => {
                    if separator.is_some_and(|x| x != c) {
                        return Err(wf("a content model group mixes '|' and ','"));
                    }
                    separator = Some(c);
                    s.pos += 1;
                    self.space(s)?;
                }
                _ => return Err(wf("'|', ',' or ')' is expected in a content model")),
            }
        }
        let term = if separator == Some('|') {
            ContentTerm::Choice(items)
        } else {
            ContentTerm::Sequence(items)
        };
        Ok(ContentParticle {
            term,
            occurs: occurs(s),
        })
    }

    fn content_particle(&mut self, s: &mut Src) -> Result<ContentParticle> {
        let open = s.pos;
        if s.eat("(") {
            self.space(s)?;
            self.content_group(s, open)
        } else {
            let name = s.name()?;
            Ok(ContentParticle {
                term: ContentTerm::Name(name),
                occurs: occurs(s),
            })
        }
    }

    fn attlist_decl(&mut self, s: &mut Src) -> Result<()> {
        let external = s.external;
        self.require_space(s, "'<!ATTLIST'")?;
        let element = s.name()?;
        loop {
            let had_space = self.space(s)?;
            if s.eat(">") {
                return Ok(());
            }
            if !had_space {
                return Err(wf("whitespace is required between attribute definitions"));
            }
            let name = s.name()?;
            self.require_space(s, "the attribute name")?;
            use crate::AttributeType;
            let (tokenized, ty, att_type) = if s.eat("CDATA") {
                (false, AttributeType::Cdata, AttType::Cdata)
            } else if s.eat("NOTATION") {
                self.require_space(s, "NOTATION")?;
                let names = self.enumeration(s, true)?;
                (true, AttributeType::Other, AttType::Notation(names))
            } else if s.at("(") {
                let tokens = self.enumeration(s, false)?;
                (true, AttributeType::Other, AttType::Enumeration(tokens))
            } else {
                let types = [
                    ("IDREFS", AttributeType::Idrefs, AttType::Idrefs),
                    ("IDREF", AttributeType::Idref, AttType::Idref),
                    ("ID", AttributeType::Id, AttType::Id),
                    ("ENTITY", AttributeType::Other, AttType::Entity),
                    ("ENTITIES", AttributeType::Other, AttType::Entities),
                    ("NMTOKENS", AttributeType::Other, AttType::Nmtokens),
                    ("NMTOKEN", AttributeType::Other, AttType::Nmtoken),
                ];
                // ENTITIES before ENTITY, so the longer name wins.
                let found = types
                    .iter()
                    .filter(|(t, _, _)| s.at(t))
                    .max_by_key(|(t, _, _)| t.len());
                match found {
                    Some((t, ty, att)) => {
                        s.pos += t.len();
                        (true, *ty, att.clone())
                    }
                    None => return Err(wf("an attribute type is expected")),
                }
            };
            self.require_space(s, "the attribute type")?;
            let mut decl = if s.eat("#REQUIRED") {
                DefaultDecl::Required
            } else if s.eat("#IMPLIED") {
                DefaultDecl::Implied
            } else {
                DefaultDecl::Value(String::new())
            };
            let default = if decl.value().is_none() {
                None
            } else {
                if s.eat("#FIXED") {
                    self.require_space(s, "#FIXED")?;
                    decl = DefaultDecl::Fixed(String::new());
                }
                let raw = s.quoted()?;
                let mut value = String::new();
                let mut open = Vec::new();
                self.dtd
                    .att_value(&raw, self.standalone, self.budget, &mut open, &mut value)?;
                if tokenized {
                    value = collapse(&value);
                }
                Some(value)
            };
            if self.dtd.skipping {
                continue;
            }
            let decl = match (decl, &default) {
                (DefaultDecl::Fixed(_), Some(v)) => DefaultDecl::Fixed(v.clone()),
                (DefaultDecl::Value(_), Some(v)) => DefaultDecl::Value(v.clone()),
                (d, _) => d,
            };
            self.dtd.model.attributes.push(AttributeDecl {
                element: element.clone(),
                name: name.clone(),
                ty: att_type,
                default: decl,
                external,
            });
            let defs = self.dtd.attlists.entry(element.clone()).or_default();
            if !defs.iter().any(|d| d.name == name) {
                if defs.len() >= self.limits.max_attributes {
                    return Err(limit("too many attribute declarations"));
                }
                defs.push(AttDef {
                    name,
                    tokenized,
                    default,
                    ty,
                    external,
                });
            }
        }
    }

    /// `(a|b|c)` after `NOTATION S` or at `(`.
    fn enumeration(&mut self, s: &mut Src, names: bool) -> Result<Vec<String>> {
        if !s.eat("(") {
            return Err(wf("'(' is expected"));
        }
        let mut out = Vec::new();
        loop {
            self.space(s)?;
            out.push(if names { s.name()? } else { s.nmtoken()? });
            self.space(s)?;
            if s.eat(")") {
                return Ok(out);
            }
            if !s.eat("|") {
                return Err(wf("'|' or ')' is expected in an enumeration"));
            }
        }
    }

    fn entity_decl(&mut self, s: &mut Src) -> Result<()> {
        let external = s.external;
        self.require_space(s, "'<!ENTITY'")?;
        let parameter = if s.at("%") {
            s.pos += 1;
            if !s.skip_space() {
                return Err(wf("whitespace is required after '%'"));
            }
            true
        } else {
            false
        };
        let name = s.name()?;
        if self.namespaces && name.contains(':') {
            // Namespaces in XML: entity names must not contain a colon.
            return Err(crate::error::ns(format!(
                "the entity name '{name}' contains ':'"
            )));
        }
        self.require_space(s, "the entity name")?;
        let mut notation = None;
        let kind = if matches!(s.peek(), Some('"' | '\'')) {
            EntityKind::Internal(self.entity_value(s)?)
        } else {
            let (public_id, system_id) = external_id(s, false)?;
            let Some(system_id) = system_id else {
                return Err(wf("an external entity needs a system identifier"));
            };
            let had_space = self.space(s)?;
            if s.at("NDATA") {
                if parameter {
                    return Err(wf("a parameter entity cannot be unparsed"));
                }
                if !had_space {
                    return Err(wf("whitespace is required before NDATA"));
                }
                s.pos += 5;
                self.require_space(s, "NDATA")?;
                notation = Some(s.name()?);
                EntityKind::Unparsed {
                    public_id,
                    system_id,
                    base: s.base.clone(),
                }
            } else {
                EntityKind::External {
                    public_id,
                    system_id,
                    base: s.base.clone(),
                }
            }
        };
        self.end_decl(s, "entity")?;
        if self.dtd.skipping {
            return Ok(());
        }
        if !parameter {
            self.dtd.model.entities.push(EntityDecl {
                name: name.clone(),
                notation,
                external,
            });
        }
        let map = if parameter {
            &mut self.dtd.parameter
        } else {
            &mut self.dtd.general
        };
        map.entry(name).or_insert(Entity {
            kind,
            external_decl: external,
        });
        Ok(())
    }

    /// An `EntityValue` literal: character references and parameter
    /// entities are expanded, general entity references are kept.
    fn entity_value(&mut self, s: &mut Src) -> Result<String> {
        let Some(q) = s.peek() else {
            return Err(wf("an entity value is expected"));
        };
        s.pos += 1;
        let mut out = String::new();
        loop {
            let Some(c) = s.peek() else {
                return Err(wf("an entity value is not closed"));
            };
            if c == q {
                s.pos += 1;
                break;
            }
            match c {
                '%' => {
                    if !s.external {
                        return Err(wf(
                            "a parameter-entity reference cannot appear inside a declaration in the internal subset",
                        ));
                    }
                    let name = pe_name(s)?;
                    let text = match self.dtd.parameter.get(&name).map(|e| e.kind.clone()) {
                        Some(EntityKind::Internal(t)) => t,
                        Some(EntityKind::External {
                            public_id,
                            system_id,
                            base,
                        }) => self
                            .load(public_id.as_deref(), &system_id, base.as_deref())?
                            .map(|(t, _)| t)
                            .unwrap_or_default(),
                        _ => String::new(),
                    };
                    if self.open.contains(&name) {
                        return Err(wf(format!(
                            "the parameter entity '{name}' refers to itself"
                        )));
                    }
                    self.budget.expand(text.len(), 1, true)?;
                    out.push_str(&text);
                }
                '&' => {
                    let rest: String = s.chars[s.pos..].iter().take_while(|c| **c != q).collect();
                    let end = rest
                        .find(';')
                        .ok_or_else(|| wf("a reference must end with ';'"))?;
                    let reference = &rest[..=end];
                    match split_reference(reference, self.dtd.xml11)? {
                        (Reference::Char(c), _) => out.push(c),
                        (Reference::Entity(_), _) => out.push_str(reference),
                    }
                    s.pos += reference.chars().count();
                    continue;
                }
                c => out.push(c),
            }
            if c != '%' {
                s.pos += 1;
            }
        }
        if out.len() > self.limits.max_expanded_bytes {
            return Err(limit("an entity value is too long"));
        }
        Ok(out)
    }

    fn notation_decl(&mut self, s: &mut Src) -> Result<()> {
        self.require_space(s, "'<!NOTATION'")?;
        let name = s.name()?;
        if self.namespaces && name.contains(':') {
            return Err(crate::error::ns(format!(
                "the notation name '{name}' contains ':'"
            )));
        }
        self.require_space(s, "the notation name")?;
        let (public_id, system_id) = external_id(s, true)?;
        self.end_decl(s, "notation")?;
        if !self.dtd.skipping {
            self.dtd.model.notations.push(NotationDecl {
                name,
                public_id,
                system_id,
            });
        }
        Ok(())
    }

    /// After `<![`.
    fn conditional(&mut self, s: &mut Src, sections: usize, start: usize) -> Result<()> {
        self.space(s)?;
        if s.eat("INCLUDE") {
            self.space(s)?;
            let bracket = s.pos;
            if !s.eat("[") {
                return Err(wf("'[' is expected after INCLUDE"));
            }
            self.nesting(s, start, bracket, "a conditional section");
            self.subset(s, sections + 1)?;
            let end = s.pos;
            if !s.eat("]]>") {
                return Err(wf("an INCLUDE section is not closed"));
            }
            self.nesting(s, start, end, "a conditional section");
        } else if s.eat("IGNORE") {
            self.space(s)?;
            let bracket = s.pos;
            if !s.eat("[") {
                return Err(wf("'[' is expected after IGNORE"));
            }
            self.nesting(s, start, bracket, "a conditional section");
            let mut depth = 1;
            while depth > 0 {
                if s.eof() {
                    return Err(wf("an IGNORE section is not closed"));
                }
                if s.eat("<![") {
                    depth += 1;
                } else if s.eat("]]>") {
                    depth -= 1;
                } else {
                    s.pos += 1;
                }
            }
        } else {
            return Err(wf("INCLUDE or IGNORE is expected"));
        }
        Ok(())
    }

    /// Loads an external entity's text, or `None` without a resolver.
    fn load(
        &mut self,
        public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> Result<Option<(String, String)>> {
        let Some(resolver) = self.resolver else {
            return Ok(None);
        };
        let (text, base) =
            crate::load_external(resolver, public_id, system_id, base, self.dtd.xml11)?;
        if text.len() > self.limits.max_expanded_bytes {
            return Err(limit("an external entity is too large"));
        }
        Ok(Some((text, base)))
    }
}

/// `?`, `*` or `+` after a content particle, if there is one.
fn occurs(s: &mut Src) -> Occurs {
    let o = match s.peek() {
        Some('?') => Occurs::Optional,
        Some('*') => Occurs::ZeroOrMore,
        Some('+') => Occurs::OneOrMore,
        _ => return Occurs::Once,
    };
    s.pos += 1;
    o
}

fn unreachable_unparsed() -> Result<()> {
    Err(wf("a parameter entity cannot be unparsed"))
}

/// `%name;`, at the `%`.
fn pe_name(s: &mut Src) -> Result<String> {
    s.pos += 1;
    let name = s.name()?;
    if !s.eat(";") {
        return Err(wf("a parameter-entity reference must end with ';'"));
    }
    Ok(name)
}

/// After `<!--`.
fn comment(s: &mut Src) -> Result<()> {
    let body = s.until("-->")?;
    if body.contains("--") || body.ends_with('-') {
        return Err(wf("'--' is not allowed in a comment"));
    }
    Ok(())
}

/// After `<?`.
fn pi(s: &mut Src) -> Result<()> {
    let body = s.until("?>")?;
    crate::check_pi(&body)?;
    Ok(())
}

/// `ExternalID`, or with `public_only` also `PublicID` (for notations).
fn external_id(s: &mut Src, public_only: bool) -> Result<(Option<String>, Option<String>)> {
    if s.eat("SYSTEM") {
        if !s.skip_space() {
            return Err(wf("whitespace is required after SYSTEM"));
        }
        Ok((None, Some(s.quoted()?)))
    } else if s.eat("PUBLIC") {
        if !s.skip_space() {
            return Err(wf("whitespace is required after PUBLIC"));
        }
        let public = s.quoted()?;
        if let Some(c) = public.chars().find(|c| !is_pubid_char(*c)) {
            return Err(wf(format!("'{c}' is not allowed in a public identifier")));
        }
        let save = s.pos;
        let had_space = s.skip_space();
        if matches!(s.peek(), Some('"' | '\'')) {
            if !had_space {
                return Err(wf("whitespace is required before the system literal"));
            }
            Ok((Some(public), Some(s.quoted()?)))
        } else if public_only {
            s.pos = save;
            Ok((Some(public), None))
        } else {
            Err(wf(
                "a system literal is required after the public identifier",
            ))
        }
    } else {
        Err(wf("SYSTEM or PUBLIC is expected"))
    }
}

/// Trims and collapses spaces, for attributes that are not `CDATA`.
pub(crate) fn collapse(value: &str) -> String {
    value
        .split(' ')
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
