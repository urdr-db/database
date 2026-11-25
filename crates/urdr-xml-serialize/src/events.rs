//! Writing parser events back as markup, the way the author wrote it.

use urdr_xml_parse::Event;

/// Escapes character data. `>` is written as is, as most authors write
/// it, except where it would close `]]>`.
fn escape_text(s: &str, out: &mut String) {
    // The characters to escape are ASCII, so `s` is cut at character
    // boundaries and what lies between them is copied in one piece.
    let mut from = 0;
    for (i, b) in s.bytes().enumerate() {
        let escaped = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'\r' => "&#xD;",
            b'>' => {
                out.push_str(&s[from..i]);
                from = i;
                if !out.ends_with("]]") {
                    continue;
                }
                "&gt;"
            }
            _ => continue,
        };
        out.push_str(&s[from..i]);
        out.push_str(escaped);
        from = i + 1;
    }
    out.push_str(&s[from..]);
}

fn escape_attribute(s: &str, out: &mut String) {
    let mut from = 0;
    for (i, b) in s.bytes().enumerate() {
        let escaped = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'"' => "&quot;",
            b'\t' => "&#x9;",
            b'\n' => "&#xA;",
            b'\r' => "&#xD;",
            _ => continue,
        };
        out.push_str(&s[from..i]);
        out.push_str(escaped);
        from = i + 1;
    }
    out.push_str(&s[from..]);
}

/// An attribute value as written: only a double quote needs escaping
/// inside our double-quoted value.
fn escape_raw(s: &str, out: &mut String) {
    let mut parts = s.split('"');
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for part in parts {
        out.push_str("&quot;");
        out.push_str(part);
    }
}

fn push_name(prefix: Option<&str>, local: &str, out: &mut String) {
    if let Some(p) = prefix {
        out.push_str(p);
        out.push(':');
    }
    out.push_str(local);
}

/// Writes the events of one document as XML text, one event at a time and
/// from borrowed strings: what [`write_events`] writes, for a caller that
/// holds the document in another form than a list of [`Event`]s (the node
/// store's records) and would copy every string to make that list.
///
/// The calls are the events in document order. A start tag is several
/// calls: [`start_element`](Self::start_element), then
/// [`namespace`](Self::namespace) for each declaration, then
/// [`attribute`](Self::attribute) for each attribute, then
/// [`start_end`](Self::start_end). Every element also gets its
/// [`end_element`](Self::end_element), an empty one right after its start
/// tag, as the parser reports it.
#[derive(Debug, Default)]
pub struct EventWriter {
    out: String,
    /// How many entity expansions are open: what lies inside one is not
    /// written, as the reference was.
    entity_depth: usize,
    /// The start tag just written was an empty-element tag, so its end
    /// tag is not written.
    skip_end: bool,
    /// Open elements, and whether the document element has started: the
    /// parser drops whitespace outside it, so a line feed separates the
    /// nodes there.
    depth: usize,
    seen_root: bool,
}

impl EventWriter {
    /// A writer with room for `bytes` bytes of text.
    #[must_use]
    pub fn with_capacity(bytes: usize) -> Self {
        Self {
            out: String::with_capacity(bytes),
            ..Self::default()
        }
    }

    /// The text written.
    #[must_use]
    pub fn finish(self) -> String {
        self.out
    }

    /// Whether what comes now is written: `false` inside an entity's
    /// expansion.
    fn writes(&mut self) -> bool {
        self.skip_end = false;
        self.entity_depth == 0
    }

    /// Writes one event.
    pub fn event(&mut self, e: &Event) {
        match e {
            Event::XmlDeclaration {
                version,
                encoding,
                standalone,
            } => self.xml_declaration(version, encoding.as_deref(), *standalone),
            Event::Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            } => self.doctype(
                name,
                public_id.as_deref(),
                system_id.as_deref(),
                internal_subset.as_deref(),
            ),
            Event::StartElement(s) => {
                self.start_element(s.name.prefix.as_deref(), &s.name.local);
                for n in &s.namespaces {
                    self.namespace(n.prefix.as_deref(), &n.uri);
                }
                for a in &s.attributes {
                    self.attribute(
                        a.name.prefix.as_deref(),
                        &a.name.local,
                        &a.value,
                        a.raw.as_deref(),
                        a.specified,
                    );
                }
                self.start_end(s.empty);
            }
            Event::EndElement(n) => self.end_element(n.prefix.as_deref(), &n.local),
            Event::Text(t) => self.text(t),
            Event::CData(t) => self.cdata(t),
            Event::Comment(c) => self.comment(c),
            Event::ProcessingInstruction { target, data } => {
                self.processing_instruction(target, data);
            }
            Event::StartEntity(name) => self.start_entity(name),
            Event::SkippedEntity(name) => self.skipped_entity(name),
            Event::EndEntity(_) => self.end_entity(),
        }
    }

    /// The XML declaration. The text is UTF-8 whatever the stored document
    /// was written in, so the declaration says so; a parser would
    /// otherwise misread every non-ASCII character.
    pub fn xml_declaration(
        &mut self,
        version: &str,
        encoding: Option<&str>,
        standalone: Option<bool>,
    ) {
        if !self.writes() {
            return;
        }
        let out = &mut self.out;
        out.push_str("<?xml version=\"");
        out.push_str(version);
        out.push('"');
        if let Some(enc) = encoding {
            out.push_str(" encoding=\"");
            out.push_str(if enc.eq_ignore_ascii_case("UTF-8") {
                enc
            } else {
                "UTF-8"
            });
            out.push('"');
        }
        if let Some(s) = standalone {
            out.push_str(if s {
                " standalone=\"yes\""
            } else {
                " standalone=\"no\""
            });
        }
        out.push_str("?>\n");
    }

    /// The document type declaration, as written.
    pub fn doctype(
        &mut self,
        name: &str,
        public_id: Option<&str>,
        system_id: Option<&str>,
        internal_subset: Option<&str>,
    ) {
        if !self.writes() {
            return;
        }
        let out = &mut self.out;
        out.push_str("<!DOCTYPE ");
        out.push_str(name);
        let quoted = |s: &str| {
            if s.contains('"') {
                format!("'{s}'")
            } else {
                format!("\"{s}\"")
            }
        };
        match (public_id, system_id) {
            (Some(p), Some(s)) => {
                out.push_str(&format!(" PUBLIC {} {}", quoted(p), quoted(s)));
            }
            (None, Some(s)) => out.push_str(&format!(" SYSTEM {}", quoted(s))),
            _ => {}
        }
        if let Some(subset) = internal_subset {
            out.push_str(" [");
            out.push_str(subset);
            out.push(']');
        }
        out.push_str(">\n");
    }

    /// The start of a start tag: `<name`.
    pub fn start_element(&mut self, prefix: Option<&str>, local: &str) {
        if !self.writes() {
            return;
        }
        self.depth += 1;
        self.seen_root = true;
        self.out.push('<');
        push_name(prefix, local, &mut self.out);
    }

    /// A namespace declaration of the start tag being written.
    pub fn namespace(&mut self, prefix: Option<&str>, uri: &str) {
        if self.entity_depth > 0 {
            return;
        }
        let out = &mut self.out;
        out.push_str(" xmlns");
        if let Some(p) = prefix {
            out.push(':');
            out.push_str(p);
        }
        out.push_str("=\"");
        escape_attribute(uri, out);
        out.push('"');
    }

    /// An attribute of the start tag being written: `raw` as written when
    /// the value held references, else `value` escaped. An attribute that
    /// is not `specified` (a default from the DTD) is left out.
    pub fn attribute(
        &mut self,
        prefix: Option<&str>,
        local: &str,
        value: &str,
        raw: Option<&str>,
        specified: bool,
    ) {
        if self.entity_depth > 0 || !specified {
            return;
        }
        let out = &mut self.out;
        out.push(' ');
        push_name(prefix, local, out);
        out.push_str("=\"");
        match raw {
            Some(raw) => escape_raw(raw, out),
            None => escape_attribute(value, out),
        }
        out.push('"');
    }

    /// The end of the start tag being written: `/>` for an empty-element
    /// tag, whose [`end_element`](Self::end_element) then writes nothing.
    pub fn start_end(&mut self, empty: bool) {
        if self.entity_depth > 0 {
            return;
        }
        if empty {
            self.out.push_str("/>");
            self.skip_end = true;
        } else {
            self.out.push('>');
        }
    }

    /// An end tag.
    pub fn end_element(&mut self, prefix: Option<&str>, local: &str) {
        if self.entity_depth > 0 {
            return;
        }
        self.depth = self.depth.saturating_sub(1);
        if std::mem::take(&mut self.skip_end) {
            return;
        }
        self.out.push_str("</");
        push_name(prefix, local, &mut self.out);
        self.out.push('>');
    }

    /// Character data.
    pub fn text(&mut self, text: &str) {
        if self.writes() {
            escape_text(text, &mut self.out);
        }
    }

    /// A CDATA section.
    pub fn cdata(&mut self, text: &str) {
        if self.writes() {
            self.out.push_str("<![CDATA[");
            self.out.push_str(text);
            self.out.push_str("]]>");
        }
    }

    /// A comment.
    pub fn comment(&mut self, text: &str) {
        if !self.writes() {
            return;
        }
        self.outside(|out| {
            out.push_str("<!--");
            out.push_str(text);
            out.push_str("-->");
        });
    }

    /// A processing instruction.
    pub fn processing_instruction(&mut self, target: &str, data: &str) {
        if !self.writes() {
            return;
        }
        self.outside(|out| {
            out.push_str("<?");
            out.push_str(target);
            if !data.is_empty() {
                out.push(' ');
                out.push_str(data);
            }
            out.push_str("?>");
        });
    }

    /// Writes a comment or processing instruction, on a line of its own
    /// when it stands outside the document element.
    fn outside(&mut self, write: impl FnOnce(&mut String)) {
        let outside = self.depth == 0;
        if outside && self.seen_root {
            self.out.push('\n');
        }
        write(&mut self.out);
        if outside && !self.seen_root {
            self.out.push('\n');
        }
    }

    /// The start of an entity reference's expansion: the reference is
    /// written, and nothing up to the matching
    /// [`end_entity`](Self::end_entity).
    pub fn start_entity(&mut self, name: &str) {
        if !self.writes() {
            self.entity_depth += 1;
            return;
        }
        self.reference(name);
        self.entity_depth = 1;
    }

    /// The end of an entity reference's expansion.
    pub fn end_entity(&mut self) {
        self.skip_end = false;
        self.entity_depth = self.entity_depth.saturating_sub(1);
    }

    /// A reference to an entity that was not read.
    pub fn skipped_entity(&mut self, name: &str) {
        if self.writes() {
            self.reference(name);
        }
    }

    fn reference(&mut self, name: &str) {
        self.out.push('&');
        self.out.push_str(name);
        self.out.push(';');
    }
}

/// Writes the events of one document (as `urdr_xml_parse::Parser`
/// reports them, or as the node store gives them back) as XML text.
///
/// What the author wrote by hand comes back as written (invariant 21,
/// decision D16): entity references stay references (the expansion between
/// [`Event::StartEntity`] and [`Event::EndEntity`] is not written), CDATA
/// sections stay CDATA sections, attribute values with references keep
/// their written form, attributes defaulted from the DTD are left out, and
/// the XML declaration, document type declaration, comments and processing
/// instructions are kept. `<a/>` stays an empty-element tag.
///
/// The text is UTF-8, so a declared encoding other than UTF-8 (such as
/// `ISO-8859-1`) is written as `encoding="UTF-8"`: the declaration then
/// describes the bytes it heads.
///
/// Whitespace outside the document element is not reported by the parser;
/// a line feed is written after each declaration and between the document
/// element and the comments and processing instructions around it. The result is canonical-equal to the
/// original document.
#[must_use]
pub fn write_events(events: &[Event]) -> String {
    let mut writer = EventWriter::default();
    for e in events {
        writer.event(e);
    }
    writer.finish()
}
