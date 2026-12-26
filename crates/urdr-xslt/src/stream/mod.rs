//! The streaming executor (X-05, decision `xslt-streaming-executor`):
//! applies the streamable modes of a stylesheet to a document as it is
//! read, and writes the result as it is made, in memory bounded by the
//! depth of the document and the largest node a rule needs whole.
//!
//! The executor reads parser events. For each node it builds a *spine*:
//! the node without its children, below its ancestors with their
//! attributes. It runs the node's mode on the spine with the shared engine,
//! from a module generated for it ([`crate::generate::StreamGen`]), and
//! writes the result. Where that result holds a `hole` marker, the rule
//! applied templates to the children: the executor writes what came
//! before, streams the children in the hole's mode, then writes the rest.
//! A rule that needs its node whole (one that is not *hole-shaped*, see
//! `streamability::stream_gen`) answers with a `burst` marker: the
//! executor reads the node into a tree, below its ancestors, and runs the
//! mode on it as usual.
//!
//! [`Streamer::new`] answers `None` for stylesheets the executor cannot
//! stream; they run on the whole document as before.

mod matcher;
mod writer;

use std::io::{Read, Write};
use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, Sequence, TreeSource};
use urdr_xml_parse::tree::TreeBuilder;
use urdr_xml_parse::{
    ErrorKind, Event, Handler, NameRef, ParseOptions, Parser, StartElement, StartTag, XmlError,
};

use crate::compile::{Instr, Stylesheet};
use crate::error::{Result, XsltError};
use crate::generate::{Entry, QName, StreamGen};
use crate::space::{ElementContent, SpaceRules};
use crate::transform::{Prepared, TransformOptions};
use matcher::Matcher;
use writer::{Found, Method, Rest, Writer};

/// A stylesheet made ready to stream from one mode.
pub struct Streamer {
    prepared: Prepared,
    /// The index of the initial mode in the generated module.
    initial: usize,
    method: Method,
    declaration: Option<String>,
    space: SpaceRules,
    /// For each mode of the generated module: which nodes its rules might
    /// match, and its built-in rule.
    matchers: Vec<Matcher>,
    on_no_match: Vec<String>,
}

impl std::fmt::Debug for Streamer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Streamer")
            .field("initial", &self.initial)
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

/// The options of one run of the generated module, from the options of
/// the streamed transformation.
fn node_options(o: &TransformOptions, node: NodeHandle) -> TransformOptions {
    TransformOptions {
        select: Some(Sequence::one(Item::Node(node))),
        params: o.params.clone(),
        raw: o.raw,
        documents: o.documents.clone(),
        package_documents: o.package_documents.clone(),
        max_call_depth: o.max_call_depth,
        interrupt: o.interrupt.clone(),
        current_datetime: o.current_datetime,
        messages: o.messages.clone(),
        assertions: o.assertions,
        base_output_uri: o.base_output_uri.clone(),
        transformer: o.transformer.clone(),
        modules: o.modules.clone(),
        validation_schemas: o.validation_schemas.clone(),
        // One run for each node, on one thread
        // ([`TransformOptions::cores`]).
        ..TransformOptions::default()
    }
}

/// What a streamed transformation gives besides its output.
#[derive(Debug, Clone, Default)]
pub struct StreamStats {
    /// Nodes the executor read whole for a rule (bursts).
    pub bursts: u64,
    /// Nodes run on their spine.
    pub spines: u64,
}

/// Why the executor cannot stream a stylesheet, for a host that wants to
/// say so.
fn unsupported(_why: &str) -> Option<Streamer> {
    None
}

impl Streamer {
    /// Prepares `stylesheet` to stream from `mode` (`None`: the default
    /// mode), or `None` when the executor cannot stream it: the mode is
    /// not streamable, or the stylesheet uses what the executor does not
    /// stream yet (accumulators, result documents, `position()` in a
    /// streamed rule, serialization parameters other than the method,
    /// encoding UTF-8, `omit-xml-declaration` and `standalone`).
    ///
    /// # Errors
    /// Static errors found while preparing the stylesheet.
    pub fn new(stylesheet: &Stylesheet, mode: Option<&QName>) -> Result<Option<Streamer>> {
        let stream = crate::streamability::stream_gen(stylesheet);
        let mode = mode.cloned().or_else(|| {
            stylesheet
                .settings
                .default_mode
                .as_ref()
                .map(|n| (n.uri.clone(), n.local.clone()))
        });
        if !stream.modes.contains(&mode) {
            return Ok(unsupported("the initial mode is not streamable"));
        }
        if let Some(why) = blockers(stylesheet, &stream) {
            return Ok(unsupported(why));
        }
        let Some((method, declaration)) = output_method(stylesheet)? else {
            return Ok(unsupported("serialization parameters"));
        };
        let prepared = crate::transform::prepare_with(
            stylesheet,
            Some(&Entry::Mode(mode.clone())),
            Some(&stream),
        )?;
        let initial = prepared
            .mode_names
            .iter()
            .position(|n| *n == mode)
            .ok_or_else(|| XsltError::new("XTDE0045", "the initial mode is not declared"))?;
        let mut matchers = vec![Matcher::default(); prepared.mode_names.len()];
        for (m, p) in &stream.patterns {
            for (i, n) in prepared.mode_names.iter().enumerate() {
                if m.as_ref().is_none_or(|m| m == n) {
                    matchers[i].add(p);
                }
            }
        }
        // No `on-no-match` is `text-only-copy`.
        let on_no_match = prepared
            .mode_on_no_match
            .iter()
            .map(|m| match m.as_str() {
                "" => "text-only-copy".to_owned(),
                m => m.to_owned(),
            })
            .collect();
        Ok(Some(Streamer {
            prepared,
            initial,
            method,
            declaration,
            space: SpaceRules::of(stylesheet),
            matchers,
            on_no_match,
        }))
    }

    /// Streams the document `input`, read with `parse` (its base URI,
    /// XML 1.1, a resolver for external entities), through the stylesheet
    /// and writes the principal result to `out`. `options` gives the
    /// stylesheet parameters, the interrupt and the other run settings;
    /// its context item and selection are ignored.
    ///
    /// # Errors
    /// Parse errors of the input (`FODC0002`), and the dynamic errors of
    /// the transformation.
    pub fn run(
        &self,
        stylesheet: &Stylesheet,
        input: &mut dyn Read,
        parse: ParseOptions<'_>,
        out: &mut dyn Write,
        options: &TransformOptions,
    ) -> Result<StreamStats> {
        let mut run = self.start(stylesheet, parse.base_uri, out, options);
        run.run.unnamed = parse.unnamed;
        let mut parser = Parser::new(input, parse).map_err(|e| parse_error(&e))?;
        let mut reading = Reading {
            run,
            doctype: false,
            failed: None,
        };
        loop {
            match parser.read(&mut reading) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => return Err(reading.failed.unwrap_or_else(|| parse_error(&e))),
            }
            if std::mem::take(&mut reading.doctype) {
                // The trees made for the nodes keep the unparsed entities
                // of the document type declaration.
                reading.run.run.unparsed = parser.unparsed_entities();
                reading.run.run.element_content = ElementContent::of(parser.document_type());
            }
        }
        reading.run.finish()
    }

    /// Starts streaming a document whose parser events the host gives
    /// one by one ([`StreamRun::event`]), as a document stored in the
    /// database is read: `base_uri` is the document's URI, and the rest
    /// is as for [`Streamer::run`].
    pub fn start<'a, 'w>(
        &'a self,
        stylesheet: &'a Stylesheet,
        base_uri: Option<&'a str>,
        out: &'w mut dyn Write,
        options: &'a TransformOptions,
    ) -> StreamRun<'a, 'w> {
        StreamRun {
            run: Run {
                streamer: self,
                stylesheet,
                options,
                base_uri,
                unnamed: false,
                unparsed: Vec::new(),
                element_content: ElementContent::default(),
                writer: Writer::new(out, self.method, self.declaration.clone()),
                frames: Vec::new(),
                stats: StreamStats::default(),
            },
            started: false,
            text: String::new(),
        }
    }
}

/// Whether `e` is a node of the document, not a declaration or an
/// entity boundary.
fn is_node(e: &Event) -> bool {
    !matches!(
        e,
        Event::StartEntity(_)
            | Event::EndEntity(_)
            | Event::SkippedEntity(_)
            | Event::XmlDeclaration { .. }
            | Event::Doctype { .. }
    )
}

/// A streamed transformation in progress, fed the parser events of its
/// document ([`Streamer::start`]).
pub struct StreamRun<'a, 'w> {
    run: Run<'a, 'w>,
    /// The document node was dispatched.
    started: bool,
    /// Character data since the last other event.
    text: String,
}

impl std::fmt::Debug for StreamRun<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamRun")
            .field("started", &self.started)
            .field("stats", &self.run.stats)
            .finish_non_exhaustive()
    }
}

/// Hands what the parser reads to a [`StreamRun`]. Text and end tags are
/// looked at where they are, without an owned event for each.
struct Reading<'a, 'w> {
    run: StreamRun<'a, 'w>,
    /// The document type declaration was just read.
    doctype: bool,
    /// The error of the transformation that made the parser stop.
    failed: Option<XsltError>,
}

impl Reading<'_, '_> {
    /// Stops the parser when the transformation failed, keeping the error.
    fn note(&mut self, done: Result<()>) -> std::result::Result<(), XmlError> {
        done.map_err(|e| {
            let stop = XmlError::new(ErrorKind::External, e.to_string());
            self.failed = Some(e);
            stop
        })
    }
}

impl Handler for Reading<'_, '_> {
    fn start_element(&mut self, start: &StartTag<'_>) -> std::result::Result<(), XmlError> {
        let done = self.run.before_node();
        let done = done.and_then(|()| self.run.run.start(start.to_start_element()));
        self.note(done)
    }

    fn end_element(&mut self, _name: &NameRef<'_>) -> std::result::Result<(), XmlError> {
        let done = self.run.before_node().and_then(|()| self.run.run.end());
        self.note(done)
    }

    fn text(&mut self, text: &str) -> std::result::Result<(), XmlError> {
        self.run.text.push_str(text);
        Ok(())
    }

    fn event(
        &mut self,
        event: Event,
        _location: Option<&str>,
    ) -> std::result::Result<(), XmlError> {
        self.doctype |= matches!(event, Event::Doctype { .. });
        let done = self.run.event(event);
        self.note(done)
    }
}

impl StreamRun<'_, '_> {
    /// Does what is due before a node other than text: starts the
    /// document, and hands on the text read since the last node.
    fn before_node(&mut self) -> Result<()> {
        if !self.started {
            self.started = true;
            self.run.document()?;
        }
        if !self.text.is_empty() {
            let t = std::mem::take(&mut self.text);
            self.run.text(t)?;
        }
        Ok(())
    }

    /// Takes the next event of the document, in the order a parser
    /// reports them; entity boundaries and declarations are passed over.
    ///
    /// # Errors
    /// The dynamic errors of the transformation, and `FODC0002` for
    /// events that do not make a well-formed document.
    pub fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Text(t) | Event::CData(t) => {
                self.text.push_str(&t);
                return Ok(());
            }
            ref e if !is_node(e) => return Ok(()),
            _ => {}
        }
        self.before_node()?;
        match event {
            Event::StartElement(s) => self.run.start(s),
            Event::EndElement(_) => self.run.end(),
            other => self.run.leaf(other),
        }
    }

    /// Ends the document: runs what is left and writes the rest of the
    /// result.
    ///
    /// # Errors
    /// As for [`StreamRun::event`], and `SERE0001` when the output cannot
    /// be written.
    pub fn finish(mut self) -> Result<StreamStats> {
        if !self.started {
            self.run.document()?;
        }
        if !self.text.is_empty() {
            let t = std::mem::take(&mut self.text);
            self.run.text(t)?;
        }
        self.run.end()?;
        if self.run.frames.iter().any(|f| f.start.is_some()) {
            return Err(XsltError::new(
                "FODC0002",
                "the streamed document ends inside an element",
            ));
        }
        self.run.writer.finish()?;
        Ok(self.run.stats)
    }
}

fn parse_error(e: &urdr_xml_parse::XmlError) -> XsltError {
    XsltError::new(
        "FODC0002",
        format!("the streamed document cannot be read: {e}"),
    )
}

/// What keeps the executor from streaming `s`, if anything.
fn blockers(s: &Stylesheet, stream: &StreamGen) -> Option<&'static str> {
    fn walk(instrs: &[Instr], f: &mut dyn FnMut(&crate::compile::XslElement) -> bool) -> bool {
        instrs.iter().any(|i| match i {
            Instr::Xsl(x) => f(x) || walk(&x.children, f),
            Instr::Literal(l) => walk(&l.children, f),
            Instr::Unknown(u) => walk(&u.fallbacks, f),
            _ => false,
        })
    }
    let uses = |names: &[&str]| {
        s.declarations.iter().any(|d| {
            names.contains(&d.element.name)
                || walk(&d.element.children, &mut |x| names.contains(&x.name))
        })
    };
    if uses(&["accumulator"]) {
        return Some("accumulators");
    }
    if uses(&["result-document"]) {
        return Some("result documents");
    }
    if uses(&["merge", "fork"]) {
        return Some("xsl:merge and xsl:fork");
    }
    if s.strip_input_types || s.schema.is_some() {
        return Some("schema awareness");
    }
    let positional = s.declarations.iter().any(|d| {
        d.element.name == "template"
            && d.element.attr("match").is_some()
            && crate::streamability::calls_position(&d.element)
    });
    if positional && !stream.modes.is_empty() {
        return Some("position() or last() in a template rule");
    }
    None
}

/// The output method of the principal result and its XML declaration,
/// or `None` for serialization parameters the executor does not write.
fn output_method(s: &Stylesheet) -> Result<Option<(Method, Option<String>)>> {
    let settings = crate::output::output_settings(s, None)?;
    let params = settings.params(&Sequence::default())?;
    use urdr_xml_serialize::Method as M;
    let method = match params.method {
        M::Xml => Method::Xml,
        M::Text => Method::Text,
        _ => return Ok(None),
    };
    let default = urdr_xml_serialize::Params::for_method(params.method);
    let same = params.indent == default.indent
        && params.doctype_system.is_none()
        && params.doctype_public.is_none()
        && params.character_maps.is_empty()
        && params.cdata_section_elements.is_empty()
        && params.encoding.eq_ignore_ascii_case("utf-8")
        && !params.byte_order_mark
        && params.item_separator.is_none()
        && settings.build_tree();
    if !same {
        return Ok(None);
    }
    let declaration = (method == Method::Xml && !params.omit_xml_declaration).then(|| {
        let standalone = match params.standalone {
            Some(true) => " standalone=\"yes\"",
            Some(false) => " standalone=\"no\"",
            None => "",
        };
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"{standalone}?>")
    });
    Ok(Some((method, declaration)))
}

/// An open node of the input.
#[derive(Debug)]
struct Frame {
    /// The start tag; `None` for the document node.
    start: Option<StartElement>,
    /// Whether whitespace text in it is stripped, and whether
    /// `xml:space="preserve"` is in force.
    strip: bool,
    preserve: bool,
    action: Action,
}

#[derive(Debug)]
enum Action {
    /// Stream the children in `mode` (elements only when `elements`),
    /// then write `rest`, then the end tag of the node when `close` (a
    /// built-in rule copied it).
    Hole {
        mode: usize,
        elements: bool,
        rest: Rest,
        close: bool,
    },
    /// Copy the node and all below it (the `deep-copy` built-in rule).
    Deep,
    /// The children are not needed.
    Skip,
    /// Read the node whole: its events go to `builder` until the end
    /// tag at `depth` 0, then the mode runs on it.
    Burst {
        mode: usize,
        builder: Box<TreeBuilder>,
        depth: usize,
        /// Whitespace stripping and `xml:space` of the open elements
        /// inside the node.
        space: Vec<(bool, bool)>,
    },
}

/// The builder, depth and whitespace rules of a burst in progress.
type Bursting<'b> = (
    &'b mut TreeBuilder,
    &'b mut usize,
    &'b mut Vec<(bool, bool)>,
);

struct Run<'a, 'w> {
    streamer: &'a Streamer,
    stylesheet: &'a Stylesheet,
    options: &'a TransformOptions,
    base_uri: Option<&'a str>,
    /// `base_uri` is not the document URI as well (a document that was
    /// sent, [`ParseOptions::unnamed`]).
    unnamed: bool,
    /// The unparsed entities the document declares.
    unparsed: Vec<urdr_xml_parse::doctype::UnparsedEntity>,
    /// The element types the document's DTD declares with element
    /// content, whose whitespace is left out.
    element_content: ElementContent,
    writer: Writer<'w>,
    frames: Vec<Frame>,
    stats: StreamStats,
}

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

impl Run<'_, '_> {
    /// The burst in progress, if any: events go there.
    fn bursting(&mut self) -> Option<Bursting<'_>> {
        match self.frames.last_mut().map(|f| &mut f.action) {
            Some(Action::Burst {
                builder,
                depth,
                space,
                ..
            }) => Some((builder.as_mut(), depth, space)),
            _ => None,
        }
    }

    /// Whether whitespace text in `s` is stripped, and whether
    /// `xml:space="preserve"` is in force in it, below a parent where it
    /// is `inherited`.
    fn space_of(&self, s: &StartElement, inherited: bool) -> (bool, bool) {
        let preserve = s
            .attributes
            .iter()
            .find(|a| a.name.local == "space" && a.name.uri.as_deref() == Some(XML_NS))
            .map_or(inherited, |a| match a.value.trim() {
                "preserve" => true,
                "default" => false,
                _ => inherited,
            });
        let uri = s.name.uri.as_deref().unwrap_or("");
        let strip = self.streamer.space.strips(uri, &s.name.local)
            || self.element_content.holds(&s.name.as_name_ref());
        (strip, preserve)
    }

    /// The mode the children of the innermost open node are streamed in,
    /// and whether only elements are; `None` when they are skipped.
    fn child_mode(&self) -> Option<(usize, bool)> {
        match self.frames.last().map(|f| &f.action) {
            Some(Action::Hole { mode, elements, .. }) => Some((*mode, *elements)),
            _ => None,
        }
    }

    /// A tree of the open ancestors, each with its attributes and no
    /// other children, around what `inner` adds; and the node `inner`
    /// added, found below them.
    fn spine(&self, inner: &mut dyn FnMut(&mut TreeBuilder) -> Result<()>) -> Result<NodeHandle> {
        let mut b = self.builder();
        let depth = self.open_elements(&mut b)?;
        inner(&mut b)?;
        self.close_elements(&mut b, depth)?;
        let tree = b.finish().map_err(|e| parse_error(&e))?;
        let mut node = NodeHandle::new(tree.clone() as Arc<dyn TreeSource>, tree.root());
        for _ in 0..=depth {
            let next = node.children().next();
            match next {
                Some(c) => node = c,
                None => break,
            }
        }
        Ok(node)
    }

    fn builder(&self) -> TreeBuilder {
        let mut b = if self.unnamed {
            TreeBuilder::new().with_base_uri(self.base_uri)
        } else {
            TreeBuilder::new().with_document_uri(self.base_uri)
        };
        if !self.unparsed.is_empty() {
            b.unparsed_entities(self.unparsed.clone());
        }
        b
    }

    fn open_elements(&self, b: &mut TreeBuilder) -> Result<usize> {
        let mut depth = 0;
        for f in &self.frames {
            if let Some(s) = &f.start {
                b.event(Event::StartElement(s.clone()))
                    .map_err(|e| parse_error(&e))?;
                depth += 1;
            }
        }
        Ok(depth)
    }

    fn close_elements(&self, b: &mut TreeBuilder, depth: usize) -> Result<()> {
        for f in self.frames.iter().rev().take(depth) {
            if let Some(s) = &f.start {
                b.event(Event::EndElement(s.name.clone()))
                    .map_err(|e| parse_error(&e))?;
            }
        }
        Ok(())
    }

    /// Runs mode `mode` on `node`, which is the spine node when `spine`.
    fn apply(&mut self, mode: usize, node: NodeHandle, spine: bool) -> Result<Sequence> {
        let s = &self.streamer;
        let options = node_options(self.options, node.clone());
        let mode_index = urdr_xdm::AtomicValue::integer(i64::try_from(mode).unwrap_or(0));
        let extra = vec![
            ("stream-mode", Sequence::one(Item::Atomic(mode_index))),
            (
                "spine",
                if spine {
                    Sequence::one(Item::Node(node))
                } else {
                    Sequence::default()
                },
            ),
        ];
        let result =
            crate::transform::run_with(self.stylesheet, &s.prepared, options, extra, None)?;
        Ok(result.principal)
    }

    /// The document node: runs the initial mode on it.
    fn document(&mut self) -> Result<()> {
        let b = self.builder();
        let tree = b.finish().map_err(|e| parse_error(&e))?;
        let node = NodeHandle::new(tree.clone() as Arc<dyn TreeSource>, tree.root());
        let mode = self.streamer.initial;
        let action = self.dispatch(mode, node, true)?;
        let action = match action {
            Action::Burst { mode, .. } => Action::Burst {
                mode,
                builder: Box::new(self.builder()),
                depth: 0,
                space: Vec::new(),
            },
            a => a,
        };
        self.frames.push(Frame {
            start: None,
            strip: false,
            preserve: false,
            action,
        });
        Ok(())
    }

    /// Runs `mode` on the spine `node` and writes the result up to its
    /// marker: what to do with the node's children.
    fn dispatch(&mut self, mode: usize, node: NodeHandle, spine: bool) -> Result<Action> {
        self.stats.spines += 1;
        let result = self.apply(mode, node, spine)?;
        Ok(match self.writer.write(&result)? {
            Found::Nothing => Action::Skip,
            Found::Hole {
                mode,
                elements,
                rest,
            } => Action::Hole {
                mode,
                elements,
                rest,
                close: false,
            },
            Found::Burst => Action::Burst {
                mode,
                builder: Box::new(TreeBuilder::new()),
                depth: 0,
                space: Vec::new(),
            },
        })
    }

    fn start(&mut self, s: StartElement) -> Result<()> {
        let top = self.frames.last().map(|f| f.preserve);
        if let Some((_, _, space)) = self.bursting() {
            let inherited = space.last().map_or(top.unwrap_or(false), |x| x.1);
            let rules = self.space_of(&s, inherited);
            let Some((b, depth, space)) = self.bursting() else {
                return Ok(());
            };
            space.push(rules);
            *depth += 1;
            return b.event(Event::StartElement(s)).map_err(|e| parse_error(&e));
        }
        let (strip, preserve) = self.space_of(&s, top.unwrap_or(false));
        let deep = matches!(self.frames.last().map(|f| &f.action), Some(Action::Deep));
        let native = match self.child_mode() {
            _ if deep => {
                let bindings = self.bindings(&s);
                self.writer.start_event(&s, &bindings)?;
                Some(Action::Deep)
            }
            Some((mode, _)) => self.built_in_element(mode, &s)?,
            None => None,
        };
        let action = match (native, self.child_mode()) {
            (Some(a), _) => a,
            (None, None) => Action::Skip,
            (None, Some((mode, _))) => {
                let start = s.clone();
                let node = self.spine(&mut |b| {
                    b.event(Event::StartElement(start.clone()))
                        .and_then(|()| b.event(Event::EndElement(start.name.clone())))
                        .map_err(|e| parse_error(&e))
                })?;
                match self.dispatch(mode, node, true)? {
                    Action::Burst { mode, .. } => {
                        self.stats.bursts += 1;
                        let mut b = self.builder();
                        self.open_elements(&mut b)?;
                        b.event(Event::StartElement(s.clone()))
                            .map_err(|e| parse_error(&e))?;
                        Action::Burst {
                            mode,
                            builder: Box::new(b),
                            depth: 0,
                            space: Vec::new(),
                        }
                    }
                    a => a,
                }
            }
        };
        self.frames.push(Frame {
            start: Some(s),
            strip,
            preserve,
            action,
        });
        Ok(())
    }

    /// The namespace bindings in scope on `s`, outermost first.
    fn bindings(&self, s: &StartElement) -> Vec<(String, String)> {
        self.frames
            .iter()
            .filter_map(|f| f.start.as_ref())
            .chain(std::iter::once(s))
            .flat_map(|e| e.namespaces.iter())
            .map(|d| (d.prefix.clone().unwrap_or_default(), d.uri.clone()))
            .collect()
    }

    /// Applies the built-in rule of `mode` to the element `s` itself, when
    /// no rule of the mode might match it and the rule is one the
    /// executor applies: what to do with the children.
    fn built_in_element(&mut self, mode: usize, s: &StartElement) -> Result<Option<Action>> {
        let m = &self.streamer.matchers[mode];
        if m.may_match(matcher::ELEMENT, Some(&s.name.local)) {
            return Ok(None);
        }
        // `shallow-copy` and `shallow-skip` apply templates to the
        // attributes too.
        let attributes = !s.attributes.is_empty() && m.may_match(matcher::ATTRIBUTE, None);
        let hole = |close| Action::Hole {
            mode,
            elements: false,
            rest: Rest::default(),
            close,
        };
        Ok(match self.streamer.on_no_match[mode].as_str() {
            "text-only-copy" => Some(hole(false)),
            "shallow-skip" if !attributes => Some(hole(false)),
            "shallow-copy" if !attributes => {
                let bindings = self.bindings(s);
                self.writer.start_event(s, &bindings)?;
                Some(hole(true))
            }
            "deep-copy" => {
                let bindings = self.bindings(s);
                self.writer.start_event(s, &bindings)?;
                Some(Action::Deep)
            }
            "deep-skip" => Some(Action::Skip),
            _ => None,
        })
    }

    fn end(&mut self) -> Result<()> {
        if let Some((b, depth, space)) = self.bursting()
            && *depth > 0
        {
            *depth -= 1;
            space.pop();
            // The name is not needed by the builder.
            return b
                .event(Event::EndElement(urdr_xml_parse::QName {
                    prefix: None,
                    local: String::new(),
                    uri: None,
                }))
                .map_err(|e| parse_error(&e));
        }
        let Some(frame) = self.frames.pop() else {
            return Ok(());
        };
        match frame.action {
            Action::Skip => Ok(()),
            Action::Deep => match &frame.start {
                Some(s) => self.writer.end_event(s),
                None => Ok(()),
            },
            Action::Hole { rest, close, .. } => {
                match self.writer.resume(rest)? {
                    Found::Nothing => {}
                    _ => {
                        return Err(XsltError::new(
                            "XTDE3430",
                            "a template rule applied templates to the streamed children twice",
                        ));
                    }
                }
                match (&frame.start, close) {
                    (Some(s), true) => self.writer.end_event(s),
                    _ => Ok(()),
                }
            }
            Action::Burst {
                mode, mut builder, ..
            } => {
                let depth = self.frames.iter().filter(|f| f.start.is_some()).count();
                if let Some(s) = &frame.start {
                    builder
                        .event(Event::EndElement(s.name.clone()))
                        .map_err(|e| parse_error(&e))?;
                }
                self.close_elements(&mut builder, depth)?;
                let tree = builder.finish().map_err(|e| parse_error(&e))?;
                let mut node = NodeHandle::new(tree.clone() as Arc<dyn TreeSource>, tree.root());
                if frame.start.is_some() {
                    for _ in 0..=depth {
                        let next = node
                            .children()
                            .find(|c| c.kind() == urdr_xdm::NodeKind::Element);
                        match next {
                            Some(c) => node = c,
                            None => break,
                        }
                    }
                }
                let result = self.apply(mode, node, false)?;
                match self.writer.write(&result)? {
                    Found::Nothing => Ok(()),
                    _ => Err(XsltError::new(
                        "XTDE3430",
                        "a node read whole for streaming asked to be streamed",
                    )),
                }
            }
        }
    }

    fn text(&mut self, t: String) -> Result<()> {
        let white = t.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
        let top = self.frames.last().map(|f| (f.strip, f.preserve));
        if let Some((b, _, space)) = self.bursting() {
            let (strip, preserve) = space.last().copied().or(top).unwrap_or_default();
            if white && strip && !preserve {
                return Ok(());
            }
            return b.event(Event::Text(t)).map_err(|e| parse_error(&e));
        }
        let Some(f) = self.frames.last() else {
            return Ok(());
        };
        if white && f.strip && !f.preserve {
            return Ok(());
        }
        if f.start.is_none() {
            // Text outside the root element is not part of the document.
            return Ok(());
        }
        self.leaf(Event::Text(t))
    }

    /// A text, comment or processing-instruction node.
    fn leaf(&mut self, e: Event) -> Result<()> {
        if let Some((b, _, _)) = self.bursting() {
            return b.event(e).map_err(|e| parse_error(&e));
        }
        if matches!(self.frames.last().map(|f| &f.action), Some(Action::Deep)) {
            return self.writer.leaf_event(&e);
        }
        let Some((mode, elements)) = self.child_mode() else {
            return Ok(());
        };
        if elements {
            return Ok(());
        }
        let kind = match &e {
            Event::Comment(_) => matcher::COMMENT,
            Event::ProcessingInstruction { .. } => matcher::PI,
            _ => matcher::TEXT,
        };
        if !self.streamer.matchers[mode].may_match(kind, None) {
            let copies = match self.streamer.on_no_match[mode].as_str() {
                "shallow-copy" | "deep-copy" => true,
                "text-only-copy" => kind == matcher::TEXT,
                "fail" => false,
                _ => return Ok(()),
            };
            if copies {
                return self.writer.leaf_event(&e);
            }
        }
        let mut e = Some(e);
        let node = self.spine(&mut |b| match e.take() {
            Some(e) => b.event(e).map_err(|e| parse_error(&e)),
            None => Ok(()),
        })?;
        // A leaf has no children: whatever its rule answers, it is done.
        let node = if node.kind() == urdr_xdm::NodeKind::Element {
            node.children().last().unwrap_or(node)
        } else {
            node
        };
        self.stats.spines += 1;
        let result = self.apply(mode, node, false)?;
        match self.writer.write(&result)? {
            Found::Nothing => Ok(()),
            _ => Err(XsltError::new(
                "XTDE3430",
                "a rule for a text node asked to stream its children",
            )),
        }
    }
}
