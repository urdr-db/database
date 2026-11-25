//! Writes result items as XML (or text) while the transformation runs,
//! stopping at the markers the generated module leaves for the streaming
//! executor (see [`crate::generate::StreamGen`]).

use std::io::Write;

use urdr_xdm::{Item, NodeHandle, NodeKind, Sequence};

use crate::error::{Result, XsltError};
use crate::generate::STREAM_NS;

/// What a write stopped at.
#[derive(Debug)]
pub(crate) enum Found {
    /// The result was written whole.
    Nothing,
    /// A `hole`: the children of the streamed node go here, in mode
    /// `mode`, elements only when `elements`; then the rest of the
    /// result, kept in `rest`.
    Hole {
        mode: usize,
        elements: bool,
        rest: Rest,
    },
    /// A `burst`: the streamed node must be read whole.
    Burst,
}

/// The part of a result after a hole: for each open element, the nodes
/// still to write in it and the end tag to write after them.
#[derive(Debug, Default)]
pub(crate) struct Rest {
    levels: Vec<Level>,
}

#[derive(Debug)]
struct Level {
    nodes: Vec<Unit>,
    next: usize,
    /// The end tag, for an element; `None` for a document node or the
    /// top of a result.
    close: Option<String>,
}

/// One thing to write: a node, or the string of an atomic value.
#[derive(Debug)]
enum Unit {
    Node(NodeHandle),
    Atomic(String),
}

/// The output method, as far as the executor writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Xml,
    Text,
}

pub(crate) struct Writer<'w> {
    out: &'w mut dyn Write,
    method: Method,
    /// The XML declaration still to write before the first output.
    declaration: Option<String>,
    /// Namespace bindings declared by the open output elements, innermost
    /// last; each element's bindings start at its mark.
    bindings: Vec<(String, String)>,
    marks: Vec<usize>,
    /// The last thing written was an atomic value (the next one is
    /// separated by a space).
    after_atomic: bool,
    /// A start tag is written up to its `>`: the next content ends it
    /// with `>`, its end tag with `/>`.
    open: bool,
}

impl std::fmt::Debug for Writer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Writer")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

fn io(e: &std::io::Error) -> XsltError {
    XsltError::new("SERE0001", format!("cannot write the result: {e}"))
}

/// Escapes text or an attribute value as the serializer does
/// (`urdr_xml_serialize`), so that streamed output is the output of the
/// run on the whole document.
fn escape(s: &str, attribute: bool, out: &mut String) {
    for c in s.chars() {
        let n = u32::from(c);
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&#34;"),
            '\t' if attribute => out.push_str("&#x9;"),
            '\n' if attribute => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            '\t' | '\n' => out.push(c),
            _ if n < 0x20 || (0x7F..=0x9F).contains(&n) || n == 0x2028 => {
                out.push_str(&format!("&#x{n:X};"));
            }
            c => out.push(c),
        }
    }
}

/// Whether `node` is or holds a `burst` marker.
fn has_burst(node: &NodeHandle) -> bool {
    let mut stack = vec![node.clone()];
    while let Some(n) = stack.pop() {
        match n.kind() {
            NodeKind::Element => {
                if n.name()
                    .is_some_and(|q| q.namespace() == Some(STREAM_NS) && q.local_name() == "burst")
                {
                    return true;
                }
                stack.extend(n.children());
            }
            NodeKind::Document => stack.extend(n.children()),
            _ => {}
        }
    }
    false
}

fn lexical(name: &urdr_xdm::QName) -> String {
    match name.prefix() {
        Some(p) if !p.is_empty() => format!("{p}:{}", name.local_name()),
        _ => name.local_name().to_owned(),
    }
}

impl<'w> Writer<'w> {
    pub(crate) fn new(out: &'w mut dyn Write, method: Method, declaration: Option<String>) -> Self {
        Self {
            out,
            method,
            declaration,
            bindings: Vec::new(),
            marks: Vec::new(),
            after_atomic: false,
            open: false,
        }
    }

    fn put(&mut self, s: &str) -> Result<()> {
        if let Some(d) = self.declaration.take() {
            self.out.write_all(d.as_bytes()).map_err(|e| io(&e))?;
        }
        if s.is_empty() {
            return Ok(());
        }
        if std::mem::take(&mut self.open) {
            self.out.write_all(b">").map_err(|e| io(&e))?;
        }
        self.out.write_all(s.as_bytes()).map_err(|e| io(&e))
    }

    /// Writes the declaration if nothing was written, and flushes.
    pub(crate) fn finish(&mut self) -> Result<()> {
        self.put("")?;
        self.out.flush().map_err(|e| io(&e))
    }

    fn bound(&self, prefix: &str) -> Option<&str> {
        self.bindings
            .iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.as_str())
    }

    /// Writes `value` up to its first marker. A value with a `burst`
    /// marker anywhere is not written at all: the node is run again whole.
    pub(crate) fn write(&mut self, value: &Sequence) -> Result<Found> {
        if value
            .iter()
            .any(|i| matches!(i, Item::Node(n) if has_burst(n)))
        {
            return Ok(Found::Burst);
        }
        let nodes = value
            .iter()
            .filter_map(|i| match i {
                Item::Node(n) => Some(Unit::Node(n.clone())),
                Item::Atomic(a) => Some(Unit::Atomic(urdr_xsd_types::to_string(a))),
                _ => None,
            })
            .collect();
        let rest = Rest {
            levels: vec![Level {
                nodes,
                next: 0,
                close: None,
            }],
        };
        self.resume(rest)
    }

    /// Writes what follows a hole.
    pub(crate) fn resume(&mut self, mut rest: Rest) -> Result<Found> {
        while let Some(level) = rest.levels.last_mut() {
            let Some(unit) = level.nodes.get(level.next) else {
                if let Some(close) = level.close.take() {
                    self.close(&close)?;
                }
                rest.levels.pop();
                continue;
            };
            level.next += 1;
            let node = match unit {
                Unit::Atomic(s) => {
                    let s = s.clone();
                    self.text(&s, true)?;
                    continue;
                }
                Unit::Node(n) => n.clone(),
            };
            match node.kind() {
                NodeKind::Element => {
                    let name = node.name();
                    if let Some(n) = name.as_ref().filter(|n| n.namespace() == Some(STREAM_NS)) {
                        match n.local_name() {
                            "hole" => {
                                let attr = |a: &str| {
                                    node.attributes()
                                        .find(|x| x.name().is_some_and(|q| q.local_name() == a))
                                        .map(|x| x.string_value())
                                        .unwrap_or_default()
                                };
                                let mode = attr("m").parse().unwrap_or(0);
                                let elements = attr("f") == "elements";
                                return Ok(Found::Hole {
                                    mode,
                                    elements,
                                    rest,
                                });
                            }
                            _ => return Ok(Found::Burst),
                        }
                    }
                    let children: Vec<Unit> = node.children().map(Unit::Node).collect();
                    let tag = self.start(&node)?;
                    rest.levels.push(Level {
                        nodes: children,
                        next: 0,
                        close: Some(tag),
                    });
                }
                NodeKind::Document => {
                    let children: Vec<Unit> = node.children().map(Unit::Node).collect();
                    rest.levels.push(Level {
                        nodes: children,
                        next: 0,
                        close: None,
                    });
                }
                // Text marked by `disable-output-escaping` is written as
                // it is.
                NodeKind::Text if node.escaping_disabled() => {
                    self.after_atomic = false;
                    self.put(&node.string_value())?;
                }
                NodeKind::Text => self.text(&node.string_value(), false)?,
                NodeKind::Comment if self.method == Method::Xml => {
                    self.after_atomic = false;
                    self.put(&format!("<!--{}-->", node.string_value()))?;
                }
                NodeKind::ProcessingInstruction if self.method == Method::Xml => {
                    self.after_atomic = false;
                    let target = node
                        .name()
                        .map(|n| n.local_name().to_owned())
                        .unwrap_or_default();
                    let data = node.string_value();
                    if data.is_empty() {
                        self.put(&format!("<?{target}?>"))?;
                    } else {
                        self.put(&format!("<?{target} {data}?>"))?;
                    }
                }
                NodeKind::Attribute => {
                    return Err(XsltError::new(
                        "XTDE0420",
                        "an attribute cannot be added to the result here",
                    ));
                }
                _ => {}
            }
        }
        Ok(Found::Nothing)
    }

    fn text(&mut self, s: &str, atomic: bool) -> Result<()> {
        let mut out = String::new();
        if atomic && self.after_atomic {
            out.push(' ');
        }
        self.after_atomic = atomic;
        match self.method {
            Method::Xml => escape(s, false, &mut out),
            Method::Text => out.push_str(s),
        }
        self.put(&out)
    }

    /// Writes the start tag of `node` without its `>`, and returns its
    /// end tag.
    fn start(&mut self, node: &NodeHandle) -> Result<String> {
        self.after_atomic = false;
        self.marks.push(self.bindings.len());
        let name = node.name().map(|n| lexical(&n)).unwrap_or_default();
        if self.method == Method::Text {
            return Ok(name);
        }
        let mut out = format!("<{name}");
        let declare = |prefix: &str, uri: &str, out: &mut String, w: &mut Self| {
            if prefix == "xml" || w.bound(prefix).unwrap_or("") == uri {
                return;
            }
            if prefix.is_empty() {
                out.push_str(" xmlns=\"");
            } else {
                out.push_str(" xmlns:");
                out.push_str(prefix);
                out.push_str("=\"");
            }
            escape(uri, true, out);
            out.push('"');
            w.bindings.push((prefix.to_owned(), uri.to_owned()));
        };
        for (p, u) in node.tree().in_scope_namespaces(node.key()) {
            declare(&p, &u, &mut out, self);
        }
        // An element in no namespace undeclares an inherited default.
        if let Some(n) = node.name()
            && n.namespace().is_none_or(str::is_empty)
            && n.prefix().is_none_or(str::is_empty)
        {
            declare("", "", &mut out, self);
        }
        for a in node.attributes() {
            if let Some(n) = a.name() {
                out.push(' ');
                out.push_str(&lexical(&n));
                out.push_str("=\"");
                escape(&a.string_value(), true, &mut out);
                out.push('"');
            }
        }
        self.put(&out)?;
        self.open = true;
        Ok(name)
    }

    /// Writes the start tag of an input element as it is, with the
    /// namespaces in scope on it (`bindings`, outermost first) that the
    /// output does not have yet.
    pub(crate) fn start_event(
        &mut self,
        s: &urdr_xml_parse::StartElement,
        bindings: &[(String, String)],
    ) -> Result<()> {
        self.after_atomic = false;
        self.marks.push(self.bindings.len());
        if self.method == Method::Text {
            return Ok(());
        }
        let mut out = format!("<{}", s.name.lexical());
        // The innermost binding of each prefix, in the order declared.
        for (i, (p, u)) in bindings.iter().enumerate() {
            if bindings[i + 1..].iter().any(|(q, _)| q == p) {
                continue;
            }
            if p == "xml" || self.bound(p).unwrap_or("") == u {
                continue;
            }
            if p.is_empty() {
                out.push_str(" xmlns=\"");
            } else {
                out.push_str(" xmlns:");
                out.push_str(p);
                out.push_str("=\"");
            }
            escape(u, true, &mut out);
            out.push('"');
            self.bindings.push((p.clone(), u.clone()));
        }
        for a in &s.attributes {
            out.push(' ');
            out.push_str(&a.name.lexical());
            out.push_str("=\"");
            escape(&a.value, true, &mut out);
            out.push('"');
        }
        self.put(&out)?;
        self.open = true;
        Ok(())
    }

    /// Writes the end tag of an element [`Writer::start_event`] started.
    pub(crate) fn end_event(&mut self, s: &urdr_xml_parse::StartElement) -> Result<()> {
        self.close(&s.name.lexical())
    }

    /// Writes text, a comment or a processing instruction of the input.
    pub(crate) fn leaf_event(&mut self, e: &urdr_xml_parse::Event) -> Result<()> {
        use urdr_xml_parse::Event;
        match e {
            Event::Text(t) | Event::CData(t) => self.text(t, false),
            Event::Comment(c) if self.method == Method::Xml => {
                self.after_atomic = false;
                self.put(&format!("<!--{c}-->"))
            }
            Event::ProcessingInstruction { target, data } if self.method == Method::Xml => {
                self.after_atomic = false;
                if data.is_empty() {
                    self.put(&format!("<?{target}?>"))
                } else {
                    self.put(&format!("<?{target} {data}?>"))
                }
            }
            _ => Ok(()),
        }
    }

    fn close(&mut self, name: &str) -> Result<()> {
        self.after_atomic = false;
        self.pop_bindings();
        if self.method == Method::Xml {
            if std::mem::take(&mut self.open) {
                self.put("/>")?;
            } else {
                self.put(&format!("</{name}>"))?;
            }
        }
        Ok(())
    }

    fn pop_bindings(&mut self) {
        if let Some(m) = self.marks.pop() {
            self.bindings.truncate(m);
        }
    }
}
