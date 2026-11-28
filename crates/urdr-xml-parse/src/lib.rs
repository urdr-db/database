//! Streaming XML 1.0 parser layer: well-formedness, namespaces, DTD
//! entities and attribute defaults, on top of the `quick-xml` tokenizer.
//!
//! Layer: 2. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! [`Parser`] reads a document and returns [`Event`]s one at a time, or
//! hands each piece to a [`Handler`] where it lies ([`Parser::read`]). It
//! checks every well-formedness rule of XML 1.0 (fifth edition) and of
//! Namespaces in XML 1.0, reads the internal DTD subset for entities and
//! attribute defaults, and expands entity references. Following invariant
//! 21 and decision D16 it reports what an author wrote by hand, not only
//! what a query sees: entity references appear as [`Event::StartEntity`] /
//! [`Event::EndEntity`] around their expansion, CDATA sections as
//! [`Event::CData`], and the document type declaration with its text.
//!
//! Hostile input is bounded by [`Limits`]: nesting depth, the number and
//! total size of entity expansions ("billion laughs"), attributes per
//! element and name length. External entities and the external DTD subset
//! are never loaded unless an [`EntityResolver`] is given (no XXE by
//! default); without one, a reference to an external entity is reported as
//! [`Event::SkippedEntity`].
//!
//! The parser does not validate, but it keeps the DTD's declarations as a
//! [`doctype::DocumentType`] ([`Parser::document_type`],
//! [`parse_document`]) for the validator in `urdr-xml-validate`.
//!
//! Documents are read as XML 1.0 unless [`ParseOptions::xml11`] is set;
//! then one that declares `version="1.1"` is read by the XML 1.1 rules.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod chars;
pub mod divide;
pub mod doctype;
mod dtd;
mod encoding;
mod error;
mod parser;
mod tokenize;
pub mod tree;
pub mod uri;

use std::borrow::Cow;
use std::io::Read;
use std::path::{Path, PathBuf};

pub use encoding::declared_encoding;
pub use error::{ErrorKind, XmlError};
pub use parser::Parser;
pub use tree::{Tree, TreeBuilder, parse_document, parse_tree};

use error::{Result, limit, wf};

/// An expanded name: prefix as written, local name and namespace URI.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QName {
    /// The prefix as written, if any.
    pub prefix: Option<String>,
    /// The local part. Without namespace processing, the whole name.
    pub local: String,
    /// The namespace URI; `None` for no namespace or without namespace
    /// processing.
    pub uri: Option<String>,
}

impl QName {
    /// The name as written: `prefix:local` or `local`.
    #[must_use]
    pub fn lexical(&self) -> String {
        match &self.prefix {
            Some(p) => format!("{p}:{}", self.local),
            None => self.local.clone(),
        }
    }
}

/// An attribute of a start tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    /// The attribute name.
    pub name: QName,
    /// The normalized value (section 3.3.3), with references expanded.
    pub value: String,
    /// The value as written between the quotes (line ends normalized),
    /// when it contains an entity or character reference.
    pub raw: Option<String>,
    /// `false` for a default value taken from the DTD.
    pub specified: bool,
    /// The type the DTD declares for the attribute; `xml:id` is always
    /// [`AttributeType::Id`]. `fn:id` and `fn:idref` read it.
    pub declared: AttributeType,
}

/// The type of an attribute, as far as identifiers are concerned: what an
/// attribute-list declaration says, or [`AttributeType::Id`] for `xml:id`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum AttributeType {
    /// `CDATA`, or not declared.
    #[default]
    Cdata,
    /// `ID`: the value identifies its element.
    Id,
    /// `IDREF`: the value refers to one `ID`.
    Idref,
    /// `IDREFS`: the value refers to several, separated by spaces.
    Idrefs,
    /// Any other type (`NMTOKEN`, `ENTITY`, an enumeration, ...).
    Other,
}

/// A namespace declaration (`xmlns` or `xmlns:p` attribute).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceDecl {
    /// The declared prefix; `None` for the default namespace.
    pub prefix: Option<String>,
    /// The URI; empty to undeclare the default namespace.
    pub uri: String,
}

/// A start tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartElement {
    /// The element name.
    pub name: QName,
    /// Attributes in document order, then DTD defaults.
    pub attributes: Vec<Attribute>,
    /// Namespace declarations on this element, in document order. With
    /// namespace processing off they stay in `attributes`.
    pub namespaces: Vec<NamespaceDecl>,
    /// Written as an empty-element tag `<a/>`. An [`Event::EndElement`]
    /// follows either way.
    pub empty: bool,
}

/// An expanded name as the parser has it: borrowed from the document or
/// from the namespace bindings in scope, so that looking at it copies
/// nothing. [`NameRef::to_qname`] makes an owned [`QName`] of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NameRef<'a> {
    /// The prefix as written, if any.
    pub prefix: Option<&'a str>,
    /// The local part. Without namespace processing, the whole name.
    pub local: &'a str,
    /// The namespace URI; `None` for no namespace or without namespace
    /// processing.
    pub uri: Option<&'a str>,
}

impl NameRef<'_> {
    /// An owned copy.
    #[must_use]
    pub fn to_qname(&self) -> QName {
        QName {
            prefix: self.prefix.map(str::to_owned),
            local: self.local.to_owned(),
            uri: self.uri.map(str::to_owned),
        }
    }

    /// The name as written: `prefix:local` or `local`.
    #[must_use]
    pub fn lexical(&self) -> String {
        match self.prefix {
            Some(p) => format!("{p}:{}", self.local),
            None => self.local.to_owned(),
        }
    }
}

impl QName {
    /// A borrowed view of the name.
    #[must_use]
    pub fn as_name_ref(&self) -> NameRef<'_> {
        NameRef {
            prefix: self.prefix.as_deref(),
            local: &self.local,
            uri: self.uri.as_deref(),
        }
    }
}

/// An attribute of a [`StartTag`], borrowed as [`NameRef`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeRef<'a> {
    /// The attribute name.
    pub name: NameRef<'a>,
    /// The normalized value (section 3.3.3), with references expanded.
    /// Borrowed from the document when it needed no change.
    pub value: Cow<'a, str>,
    /// The value as written between the quotes (line ends normalized),
    /// when it contains an entity or character reference.
    pub raw: Option<Cow<'a, str>>,
    /// `false` for a default value taken from the DTD.
    pub specified: bool,
    /// The type the DTD declares for the attribute; `xml:id` is always
    /// [`AttributeType::Id`].
    pub declared: AttributeType,
}

impl AttributeRef<'_> {
    /// An owned copy.
    #[must_use]
    pub fn to_attribute(&self) -> Attribute {
        Attribute {
            name: self.name.to_qname(),
            value: self.value.clone().into_owned(),
            raw: self.raw.as_ref().map(|r| r.clone().into_owned()),
            specified: self.specified,
            declared: self.declared,
        }
    }
}

impl Attribute {
    /// A borrowed view of the attribute.
    #[must_use]
    pub fn as_attribute_ref(&self) -> AttributeRef<'_> {
        AttributeRef {
            name: self.name.as_name_ref(),
            value: Cow::Borrowed(&self.value),
            raw: self.raw.as_deref().map(Cow::Borrowed),
            specified: self.specified,
            declared: self.declared,
        }
    }
}

/// A namespace declaration of a [`StartTag`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamespaceRef<'a> {
    /// The declared prefix; `None` for the default namespace.
    pub prefix: Option<&'a str>,
    /// The URI; empty to undeclare the default namespace.
    pub uri: &'a str,
}

/// A start tag as [`Parser::read`] hands it to a [`Handler`]: what
/// [`StartElement`] holds, borrowed where the parser has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartTag<'a> {
    /// The element name.
    pub name: NameRef<'a>,
    /// Attributes in document order, then DTD defaults.
    pub attributes: &'a [AttributeRef<'a>],
    /// Namespace declarations on this element, in document order. With
    /// namespace processing off they stay in `attributes`.
    pub namespaces: &'a [NamespaceRef<'a>],
    /// Written as an empty-element tag `<a/>`.
    pub empty: bool,
}

impl StartTag<'_> {
    /// An owned copy.
    #[must_use]
    pub fn to_start_element(&self) -> StartElement {
        StartElement {
            name: self.name.to_qname(),
            attributes: self
                .attributes
                .iter()
                .map(AttributeRef::to_attribute)
                .collect(),
            namespaces: self
                .namespaces
                .iter()
                .map(|n| NamespaceDecl {
                    prefix: n.prefix.map(str::to_owned),
                    uri: n.uri.to_owned(),
                })
                .collect(),
            empty: self.empty,
        }
    }
}

/// One piece of a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The XML declaration.
    XmlDeclaration {
        /// `version`.
        version: String,
        /// `encoding`, as written.
        encoding: Option<String>,
        /// `standalone`.
        standalone: Option<bool>,
    },
    /// The document type declaration.
    Doctype {
        /// The root element name it names.
        name: String,
        /// Public identifier of the external subset.
        public_id: Option<String>,
        /// System identifier of the external subset.
        system_id: Option<String>,
        /// The internal subset as written, without `[` and `]`.
        internal_subset: Option<String>,
    },
    /// A start tag.
    StartElement(StartElement),
    /// An end tag, or the end of an empty-element tag.
    EndElement(QName),
    /// Character data, with line ends normalized and character references
    /// and predefined entities replaced.
    Text(String),
    /// The content of a CDATA section.
    CData(String),
    /// A comment's text.
    Comment(String),
    /// A processing instruction.
    ProcessingInstruction {
        /// The target.
        target: String,
        /// The data after the target and its whitespace.
        data: String,
    },
    /// An entity reference `&name;` in content; its expansion follows,
    /// then [`Event::EndEntity`].
    StartEntity(String),
    /// The end of an entity's expansion.
    EndEntity(String),
    /// A reference to an entity that was not read: an external entity
    /// without a resolver, or one declared where the parser did not look.
    SkippedEntity(String),
}

/// Takes a document piece by piece as [`Parser::read`] reads it: what
/// [`Parser::next_event`] gives as [`Event`]s, but with text and tags
/// looked at where the parser has them, so that nothing is copied that
/// the handler does not keep. A [`TreeBuilder`] is one.
///
/// What differs from the events: a run of text may come in several
/// calls of [`Handler::text`] (where a character or entity reference
/// splits it), which a handler joins as it needs; and when the document
/// has an error, the handler may have been given text that
/// [`Parser::next_event`] would not have returned before the error.
pub trait Handler {
    /// A start tag: [`Event::StartElement`].
    ///
    /// # Errors
    /// Whatever stops the handler; [`Parser::read`] returns it.
    fn start_element(&mut self, start: &StartTag<'_>) -> std::result::Result<(), XmlError>;

    /// An end tag, or the end of an empty-element tag:
    /// [`Event::EndElement`].
    ///
    /// # Errors
    /// As [`Handler::start_element`].
    fn end_element(&mut self, name: &NameRef<'_>) -> std::result::Result<(), XmlError>;

    /// Character data, as in [`Event::Text`]; calls that follow each
    /// other give the pieces of one text.
    ///
    /// # Errors
    /// As [`Handler::start_element`].
    fn text(&mut self, text: &str) -> std::result::Result<(), XmlError>;

    /// Any other event. With [`Event::StartEntity`], `location` is where
    /// the entity was loaded from when it is an external one: what
    /// [`Parser::entity_location`] answers after that event.
    ///
    /// # Errors
    /// As [`Handler::start_element`].
    fn event(&mut self, event: Event, location: Option<&str>) -> std::result::Result<(), XmlError>;
}

/// Bounds on resource use, against hostile documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum element nesting depth.
    pub max_depth: usize,
    /// Maximum number of entity expansions inside other entities (and in
    /// the DTD) in one document. References written in the document itself
    /// are not counted: each costs input bytes, so they cannot amplify.
    pub max_entity_expansions: usize,
    /// Total bytes entity expansion may produce in one document, at least.
    pub max_expanded_bytes: usize,
    /// Above `max_expanded_bytes`, expansion may produce up to this many
    /// times the bytes of the document read so far.
    pub max_amplification: usize,
    /// Maximum nesting of entity references inside entities.
    pub max_entity_depth: usize,
    /// Maximum attributes on one element.
    pub max_attributes: usize,
    /// Maximum length of a name, in bytes.
    pub max_name_length: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_depth: 1024,
            max_entity_expansions: 100_000,
            max_expanded_bytes: 64 << 20,
            max_amplification: 10,
            max_entity_depth: 40,
            max_attributes: 10_000,
            max_name_length: 64 << 10,
        }
    }
}

/// Loads external entities and the external DTD subset.
pub trait EntityResolver {
    /// Opens the entity with these identifiers. `base` is the location of
    /// the entity that declared it (the document's base URI for the
    /// document entity). Returns the bytes and the entity's own location,
    /// which becomes the base for entities it declares.
    ///
    /// # Errors
    /// Any I/O error; the parse fails with [`ErrorKind::External`].
    fn resolve(
        &self,
        public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> std::io::Result<(Box<dyn Read>, String)>;
}

/// Resolves relative system identifiers as files inside one directory
/// tree, and refuses everything else (absolute paths, `..` out of the
/// tree, URLs).
#[derive(Debug, Clone)]
pub struct FileResolver {
    root: PathBuf,
}

impl FileResolver {
    /// A resolver for files under `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl EntityResolver for FileResolver {
    fn resolve(
        &self,
        _public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> std::io::Result<(Box<dyn Read>, String)> {
        let denied =
            |m: &str| std::io::Error::new(std::io::ErrorKind::PermissionDenied, m.to_owned());
        if system_id.contains("://") || system_id.starts_with('/') || system_id.contains('\\') {
            return Err(denied("only relative file names can be resolved"));
        }
        let dir = base
            .map(Path::new)
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut path = PathBuf::new();
        for part in dir.join(system_id).components() {
            match part {
                std::path::Component::Normal(p) => path.push(p),
                std::path::Component::ParentDir => {
                    if !path.pop() {
                        return Err(denied("the path leaves the resolver's directory"));
                    }
                }
                std::path::Component::CurDir => {}
                _ => return Err(denied("only relative file names can be resolved")),
            }
        }
        let file = std::fs::File::open(self.root.join(&path))?;
        Ok((Box::new(file), path.to_string_lossy().into_owned()))
    }
}

/// Parser settings.
#[derive(Clone, Copy)]
pub struct ParseOptions<'r> {
    /// Apply Namespaces in XML 1.0 (default `true`).
    pub namespaces: bool,
    /// Resource limits.
    pub limits: Limits,
    /// Loads external entities and the external subset; `None` (the
    /// default) loads nothing.
    pub resolver: Option<&'r dyn EntityResolver>,
    /// The document's location, the base for its external entities.
    pub base_uri: Option<&'r str>,
    /// Read a document that declares `version="1.1"` by the XML 1.1 rules
    /// (line ends, character references to C0 controls, restricted
    /// characters, namespace undeclarations). Off by default: every
    /// document is read as XML 1.0, which is what XML 1.0 asks of a 1.0
    /// processor.
    pub xml11: bool,
    /// A tree built from the document has `base_uri` as its base URI but
    /// no document URI: the document was sent, not read from that place,
    /// so `fn:doc` of that URI would not give it. Off by default.
    pub unnamed: bool,
}

impl Default for ParseOptions<'_> {
    fn default() -> Self {
        Self {
            namespaces: true,
            limits: Limits::default(),
            resolver: None,
            base_uri: None,
            xml11: false,
            unnamed: false,
        }
    }
}

impl std::fmt::Debug for ParseOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParseOptions")
            .field("namespaces", &self.namespaces)
            .field("limits", &self.limits)
            .field("resolver", &self.resolver.is_some())
            .field("base_uri", &self.base_uri)
            .field("xml11", &self.xml11)
            .field("unnamed", &self.unnamed)
            .finish()
    }
}

/// Parses a whole document into events.
///
/// # Errors
/// The first error found.
pub fn parse_to_events(
    input: &[u8],
    options: ParseOptions<'_>,
) -> std::result::Result<Vec<Event>, XmlError> {
    let mut parser = Parser::from_bytes(input, options)?;
    let mut events = Vec::new();
    while let Some(e) = parser.next_event()? {
        events.push(e);
    }
    Ok(events)
}

/// Counts entity expansions against the limits.
#[derive(Debug)]
pub(crate) struct Budget {
    limits: Limits,
    expansions: usize,
    bytes: usize,
    /// Bytes of the document entity read so far.
    pub(crate) input: u64,
}

impl Budget {
    pub(crate) fn new(limits: Limits) -> Self {
        Self {
            limits,
            expansions: 0,
            bytes: 0,
            input: 0,
        }
    }

    /// Records one expansion of `len` bytes at entity nesting `depth`
    /// (1 for a reference written in the document or the internal
    /// subset). `counted` expansions count against
    /// [`Limits::max_entity_expansions`].
    pub(crate) fn expand(&mut self, len: usize, depth: usize, counted: bool) -> Result<()> {
        if counted {
            self.expansions += 1;
        }
        self.bytes = self.bytes.saturating_add(len);
        if depth > self.limits.max_entity_depth {
            return Err(limit("entity references are nested too deeply"));
        }
        if self.expansions > self.limits.max_entity_expansions {
            return Err(limit("too many entity expansions"));
        }
        let input = usize::try_from(self.input).unwrap_or(usize::MAX);
        let allowed = self
            .limits
            .max_expanded_bytes
            .max(input.saturating_mul(self.limits.max_amplification));
        if self.bytes > allowed {
            return Err(limit("entity expansion produces too much text"));
        }
        Ok(())
    }
}

/// Checks a processing instruction's body (without `<?` and `?>`) and
/// splits it into target and data.
pub(crate) fn check_pi(body: &str) -> Result<(String, String)> {
    let end = body.find(chars::is_space).unwrap_or(body.len());
    let target = &body[..end];
    if !chars::is_name(target) {
        return Err(wf(format!(
            "'{target}' is not a valid processing-instruction target"
        )));
    }
    if target.eq_ignore_ascii_case("xml") {
        return Err(wf("the processing-instruction target 'xml' is reserved"));
    }
    if let Some(c) = body.chars().find(|c| !chars::is_char(*c)) {
        return Err(wf(format!(
            "character U+{:04X} is not allowed",
            u32::from(c)
        )));
    }
    let data = body[end..].trim_start_matches(chars::is_space);
    Ok((
        target.to_owned(),
        chars::normalize_newlines(data).into_owned(),
    ))
}

/// What an XML declaration or text declaration says.
#[derive(Debug, Default)]
pub(crate) struct Declaration {
    pub(crate) version: Option<String>,
    pub(crate) encoding: Option<String>,
    pub(crate) standalone: Option<bool>,
}

/// Parses the body of `<?xml ...?>` (without `<?` and `?>`). A text
/// declaration (external entity) needs `encoding` and has no `standalone`.
pub(crate) fn parse_declaration(body: &str, text_decl: bool) -> Result<Declaration> {
    let mut rest = body
        .strip_prefix("xml")
        .ok_or_else(|| wf("expected an XML declaration"))?;
    let mut decl = Declaration::default();
    let mut seen = 0;
    loop {
        let trimmed = rest.trim_start_matches(chars::is_space);
        let had_space = trimmed.len() < rest.len();
        rest = trimmed;
        if rest.is_empty() {
            break;
        }
        if !had_space {
            return Err(wf("whitespace is required in the XML declaration"));
        }
        let name_end = rest
            .find(|c: char| chars::is_space(c) || c == '=')
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start_matches(chars::is_space);
        rest = rest
            .strip_prefix('=')
            .ok_or_else(|| wf("'=' is expected in the XML declaration"))?
            .trim_start_matches(chars::is_space);
        let quote = rest
            .chars()
            .next()
            .filter(|q| *q == '"' || *q == '\'')
            .ok_or_else(|| wf("a quoted value is expected in the XML declaration"))?;
        let close = rest[1..]
            .find(quote)
            .ok_or_else(|| wf("a value in the XML declaration is not closed"))?;
        let value = &rest[1..=close];
        rest = &rest[close + 2..];
        let order = match name {
            "version" => 1,
            "encoding" => 2,
            "standalone" => 3,
            _ => {
                return Err(wf(format!(
                    "'{name}' is not allowed in the XML declaration"
                )));
            }
        };
        if order <= seen {
            return Err(wf("the XML declaration's attributes are out of order"));
        }
        seen = order;
        match name {
            "version" => {
                let ok = value
                    .strip_prefix("1.")
                    .is_some_and(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()));
                if !ok {
                    return Err(wf(format!("'{value}' is not a valid XML version")));
                }
                decl.version = Some(value.to_owned());
            }
            "encoding" => decl.encoding = Some(value.to_owned()),
            _ => {
                if text_decl {
                    return Err(wf("a text declaration cannot have 'standalone'"));
                }
                decl.standalone = Some(match value {
                    "yes" => true,
                    "no" => false,
                    _ => return Err(wf("'standalone' must be 'yes' or 'no'")),
                });
            }
        }
    }
    if text_decl {
        if decl.encoding.is_none() {
            return Err(wf("a text declaration needs 'encoding'"));
        }
    } else if decl.version.is_none() {
        return Err(wf("the XML declaration needs 'version'"));
    }
    Ok(decl)
}

/// Loads an external parsed entity: decodes it, removes its text
/// declaration, checks its characters and normalizes line ends. In an XML
/// 1.1 document (`xml11`) the entity may be 1.0 or 1.1 and is read by the
/// 1.1 rules.
pub(crate) fn load_external(
    resolver: &dyn EntityResolver,
    public_id: Option<&str>,
    system_id: &str,
    base: Option<&str>,
    xml11: bool,
) -> Result<(String, String)> {
    let external = |e: std::io::Error| {
        XmlError::new(
            ErrorKind::External,
            format!("cannot load the external entity '{system_id}': {e}"),
        )
    };
    let (reader, location) = resolver
        .resolve(public_id, system_id, base)
        .map_err(external)?;
    let opened = encoding::open(reader)?;
    let mut bytes = Vec::new();
    let mut r = opened.reader;
    r.read_to_end(&mut bytes).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidData {
            error::encoding(e.to_string())
        } else {
            external(e)
        }
    })?;
    let text =
        String::from_utf8(bytes).map_err(|_| error::encoding("the entity is not valid UTF-8"))?;
    let mut body = text.as_str();
    if body.starts_with("<?xml") && body[5..].starts_with(chars::is_space) {
        let end = body
            .find("?>")
            .ok_or_else(|| wf("the text declaration is not closed"))?;
        let decl = parse_declaration(&body[2..end], true)?;
        let allowed = |v: &str| v == "1.0" || (xml11 && v == "1.1");
        if decl.version.as_deref().is_some_and(|v| !allowed(v)) {
            return Err(wf(
                "an XML 1.0 document cannot use an entity of another XML version",
            ));
        }
        if let Some(enc) = &decl.encoding {
            encoding::check_declared(enc, opened.detected, opened.encoding)?;
        }
        body = &body[end + 2..];
    } else if opened.detected == encoding::Detected::AsciiCompatible && opened.encoding != "UTF-8" {
        return Err(error::encoding(
            "an entity not in UTF-8 needs an encoding declaration",
        ));
    }
    if let Some(c) = body
        .chars()
        .find(|c| !chars::is_char(*c) || (xml11 && chars::is_restricted(*c)))
    {
        return Err(wf(format!(
            "character U+{:04X} is not allowed",
            u32::from(c)
        )));
    }
    Ok((
        chars::normalize_line_ends(body, xml11).into_owned(),
        location,
    ))
}
