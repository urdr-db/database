//! Running a stylesheet: the module [`crate::generate`] makes is analyzed,
//! planned and evaluated on the shared engine (work package X-02).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xdm::{Item, Sequence};
use urdr_xq_analyze::{NoModules, StaticContext};
use urdr_xq_exec::{
    AvailableDocuments, DynamicContext, Interrupt, KeptRun, VarName, evaluate_to_document,
    evaluate_to_sequence,
};
use urdr_xq_plan::LowerOptions;
use urdr_xq_syntax::{Language, Version};

use crate::compile::Stylesheet;
use crate::error::{Result, XsltError};
use crate::generate::{Entry, FINISHED_KEY, GEN_NS, QName, RESULT_DOCUMENT_KEY, TAKEN_URI_KEY};
use crate::output::output_settings;
use urdr_xml_serialize::Params;

/// How to run a transformation.
///
/// The options hold values (the context item, the parameters), and a
/// value belongs to one thread (decision `values-per-thread`): make the
/// options on the thread that runs the transformation.
#[derive(Debug, Default)]
pub struct TransformOptions {
    /// Where to start; `None` calls `xsl:initial-template` if the
    /// stylesheet has one and applies the default mode otherwise.
    pub entry: Option<Entry>,
    /// The global context item, usually the source document.
    pub context_item: Option<Item>,
    /// The initial match selection; `None` is the global context item.
    pub select: Option<Sequence>,
    /// Values of stylesheet parameters, by expanded name.
    pub params: HashMap<QName, Sequence>,
    /// Parameters of the initial template or of the templates the
    /// initial mode applies, by expanded name.
    pub template_params: HashMap<QName, Sequence>,
    /// Tunnel parameters of the initial template or mode.
    pub tunnel_params: HashMap<QName, Sequence>,
    /// The arguments of the initial function ([`Entry::Function`]).
    pub function_params: Vec<Sequence>,
    /// Return the results as they are (raw results, XSLT 3.0 section
    /// 2.3.6) instead of building result trees.
    pub raw: bool,
    /// Documents `fn:doc` and `fn:collection` may read.
    pub documents: Option<Arc<dyn AvailableDocuments>>,
    /// The same documents read with other whitespace rules, for the code
    /// of a used package whose `xsl:strip-space` and `xsl:preserve-space`
    /// differ from the top-level package's: those declarations are local
    /// to their package (section 4.3). `None` lets such code read
    /// [`TransformOptions::documents`], stripped by the top-level
    /// package's rules. It is asked only for a stylesheet that has such a
    /// package.
    pub package_documents: Option<Arc<dyn PackageDocuments>>,
    /// How deeply template and function calls may nest before the
    /// transformation stops with `urdr:LIMT0002`; `None` uses the
    /// engine's default. Each level takes stack space, so a deep limit
    /// needs a thread with a large stack.
    pub max_call_depth: Option<usize>,
    /// Stops the transformation when cancelled or past a deadline, with
    /// `urdr:CANC0001` or `urdr:TIME0001`.
    pub interrupt: Interrupt,
    /// The current date and time that `fn:current-dateTime` and its
    /// relatives return; `None` reads the system clock the first time the
    /// stylesheet asks. A platform with no clock (WebAssembly in a
    /// browser) needs this set, or those functions fail with
    /// `urdr:NIMP0001`.
    pub current_datetime: Option<urdr_xdm::DateTime>,
    /// Receives the documents `xsl:message` and failed `xsl:assert`
    /// instructions make, also when the transformation then fails;
    /// `None` drops them.
    pub messages: Option<Arc<Messages>>,
    /// Check `xsl:assert` instructions. Off by default, as the
    /// specification asks (section 23.2).
    pub assertions: bool,
    /// The base output URI (XSLT 3.0, section 2.3.6): where the principal
    /// result goes, which `current-output-uri()` returns and against
    /// which `current-output-uri()` resolves the `href` of
    /// `xsl:result-document`. An absolute URI; `None` leaves it absent.
    /// The `href` of each [`ResultDocument`] stays as written.
    pub base_output_uri: Option<String>,
    /// Runs `fn:transform` calls made by the stylesheet; `None` leaves the
    /// function without an XSLT processor (`urdr:NIMP0001`).
    pub transformer: Option<Arc<dyn urdr_xq_exec::Transformer>>,
    /// The XQuery library modules `fn:load-xquery-module` calls made by
    /// the stylesheet may load; `None` switches the function off
    /// (`FOQM0006`).
    pub modules: Option<Arc<dyn urdr_xq_exec::ModuleSource>>,
    /// Schemas the host has loaded, where validation looks for the
    /// declaration of a node that the stylesheet's own schema does not
    /// declare (section 25.4: schema components may be located in other
    /// ways than `xsl:import-schema`). They are not in scope: a type
    /// named in the stylesheet still needs `xsl:import-schema`
    /// (`urdr_xq_exec::DynamicContext::validation_schemas`, decision
    /// `validate-host-schemas`).
    pub validation_schemas: Vec<Arc<urdr_xml_validate::xsd::Schema>>,
    /// Run with XML 1.1 (`urdr_xq_exec::DynamicContext::xml11`):
    /// `fn:codepoints-to-string` accepts the C0 control characters, and
    /// `fn:parse-xml` reads documents that declare XML 1.1 by its rules.
    /// Pair it with [`crate::CompileOptions::xml11`].
    pub xml11: bool,
    /// How many threads the transformation may use (decision
    /// `query-cores`, `urdr_xq_exec::DynamicContext::cores`); `None`
    /// runs it on one, as before. With a number the result is the same
    /// for every number, at every run. A host with no number of its own
    /// takes `urdr_xq_exec::default_cores()`.
    ///
    /// Three kinds of run stay on one thread whatever is given here: a
    /// streamed transformation, which runs the engine once for each
    /// node and writes as it goes; static expressions; and a
    /// transformation that `fn:transform` starts, which runs on the
    /// thread that called it, so that nesting does not multiply the
    /// threads.
    pub cores: Option<std::num::NonZeroUsize>,
    /// The host's count of the threads all its queries and
    /// transformations may start together
    /// (`urdr_xq_exec::DynamicContext::shared_cores`); `None` leaves the
    /// transformation to [`Self::cores`] alone.
    pub shared_cores: Option<Arc<urdr_xq_exec::SharedCores>>,
}

/// A host's documents for the code of a used package: what
/// [`TransformOptions::documents`] gives, read with the whitespace rules
/// of that package in place of the top-level package's
/// ([`SpaceRules::of`](crate::SpaceRules::of) and
/// [`SpaceRules::of_package`](crate::SpaceRules::of_package)).
pub trait PackageDocuments: std::fmt::Debug + Send + Sync {
    /// The documents and collections, each built with `rules`. One URI
    /// names the same node every time in what one call returns; it need
    /// not be the node another set of rules gives.
    fn with_rules(&self, rules: &Arc<crate::SpaceRules>) -> Arc<dyn AvailableDocuments>;
}

/// Collects the messages of a transformation (`xsl:message`), each a
/// document node, and its warnings, a mode's `warning-on-no-match` and
/// `warning-on-multiple-match` (section 6.6.1), in the order they were
/// made.
///
/// A host may read them on another thread than the transformation's, so
/// a message is kept in the form that crosses threads (decision
/// `values-per-thread`) and is a value of the thread that takes it.
#[derive(Debug, Default)]
pub struct Messages(std::sync::Mutex<Vec<Kept>>);

/// A [`Note`] as [`Messages`] keeps it.
#[derive(Debug)]
enum Kept {
    Message(urdr_xdm::SentSequence),
    Warning(String),
}

/// One message or warning of a transformation.
#[derive(Debug, Clone)]
pub enum Note {
    /// The document an `xsl:message` or failed `xsl:assert` made.
    Message(Sequence),
    /// A warning's text.
    Warning(String),
}

impl Messages {
    fn notes(&self) -> std::sync::MutexGuard<'_, Vec<Kept>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The messages and warnings so far, in order, leaving none.
    pub fn take_all(&self) -> Vec<Note> {
        let kept = std::mem::take(&mut *self.notes());
        let note = |kept| match kept {
            Kept::Message(m) => Note::Message(m.to_local()),
            Kept::Warning(w) => Note::Warning(w),
        };
        kept.into_iter().map(note).collect()
    }

    /// The messages so far, leaving none; warnings stay.
    pub fn take(&self) -> Vec<Sequence> {
        let mut notes = self.notes();
        let mut out = Vec::new();
        notes.retain(|n| match n {
            Kept::Message(m) => {
                out.push(m.to_local());
                false
            }
            Kept::Warning(_) => true,
        });
        out
    }

    /// The warnings so far, leaving none; messages stay.
    pub fn take_warnings(&self) -> Vec<String> {
        let mut notes = self.notes();
        let mut out = Vec::new();
        notes.retain(|n| match n {
            Kept::Warning(w) => {
                out.push(w.clone());
                false
            }
            Kept::Message(_) => true,
        });
        out
    }
}

impl urdr_xq_exec::TraceSink for Messages {
    fn trace(&self, label: &str, value: &Sequence) {
        if label == crate::generate::MESSAGE_LABEL {
            self.notes().push(Kept::Message(value.to_sent()));
        } else if label == crate::generate::WARNING_LABEL {
            let text = value
                .iter()
                .map(|i| match i {
                    urdr_xdm::Item::Atomic(a) => urdr_xsd_types::to_string(a),
                    urdr_xdm::Item::Node(n) => n.string_value(),
                    _ => String::new(),
                })
                .collect::<Vec<_>>()
                .join(" ");
            self.notes().push(Kept::Warning(text));
        }
    }
}

impl Default for Entry {
    fn default() -> Self {
        Entry::Mode(None)
    }
}

fn var_name(uri: &str, local: &str) -> VarName {
    VarName {
        namespace: Arc::from(uri),
        local: Arc::from(local),
    }
}

/// What a transformation produced.
#[derive(Debug)]
pub struct TransformResult {
    /// The principal result: a document node, or the raw sequence when
    /// the output definition does not build a tree (`json`, `adaptive`).
    pub principal: Sequence,
    /// How to serialize the principal result: the unnamed output
    /// definition, or the serialization error it gives.
    pub output: std::result::Result<Params, XsltError>,
    /// The secondary results of `xsl:result-document`, in the order they
    /// were made.
    pub result_documents: Vec<ResultDocument>,
}

/// A secondary result of `xsl:result-document`.
#[derive(Debug)]
pub struct ResultDocument {
    /// Its `href`, as written.
    pub href: String,
    /// The document node, or the raw sequence as for the principal result.
    pub value: Sequence,
    /// How to serialize it.
    pub output: std::result::Result<Params, XsltError>,
}

/// A stylesheet made ready to run: the plan of the module [`generate`]
/// made for one entry point. A host that reads documents before a run,
/// such as the database engine, looks at [`Prepared::plan`] to see which
/// documents `fn:doc` and `fn:collection` name, and may replace it with a
/// rewritten plan before calling [`run`].
#[derive(Debug, Clone)]
pub struct Prepared {
    /// The plan of the generated module.
    pub plan: urdr_xq_plan::Op,
    /// The stylesheet parameters, by expanded name, and whether each is
    /// required.
    params: Vec<(QName, bool)>,
    /// The namespace contexts of the `xsl:result-document` instructions.
    result_document_names: Vec<crate::xpath::NameContext>,
    /// A used package for each document set the plan names
    /// ([`crate::generate::Generated::document_packages`]).
    document_packages: Vec<u32>,
    /// Where the transformation starts.
    entry: Entry,
    /// The name of each mode, by its index in the generated module.
    pub(crate) mode_names: Vec<Option<QName>>,
    /// The `on-no-match` of each mode, by the same index.
    pub(crate) mode_on_no_match: Vec<String>,
    /// Where the plan's expressions are in the stylesheet.
    places: Arc<Places>,
}

/// Where the expressions of a prepared stylesheet are written, which
/// `xsl:catch` gives as `$err:module`, `$err:line-number` and
/// `$err:column-number`, and the namespaces in scope there, which an
/// untyped value compared with an `xs:QName` is cast with.
#[derive(Debug)]
struct Places {
    /// The stylesheet's expression texts.
    xpath: crate::xpath::XPathText,
    /// Its modules.
    sources: crate::tree::SourceMap,
    /// The instructions whose generated code is marked
    /// ([`crate::generate::Generated::places`]).
    instructions: Vec<crate::tree::Pos>,
}

/// Where the code at `span` is written: an expression of the stylesheet,
/// or else the instruction that generated code belongs to
/// ([`crate::generate::Generated::places`]). `None` for generated code
/// that belongs to no instruction.
fn place_of(
    xpath: &crate::xpath::XPathText,
    sources: &crate::tree::SourceMap,
    instructions: &[crate::tree::Pos],
    span: urdr_xq_exec::Span,
) -> Option<crate::Location> {
    let pos = xpath.pos(span).or_else(|| {
        let i = span.start.checked_sub(xpath.past())?;
        instructions.get(i as usize).copied()
    })?;
    Some(sources.location(pos))
}

impl urdr_xq_exec::ErrorPlaces for Places {
    fn place(&self, span: urdr_xq_exec::Span) -> Option<urdr_xq_exec::ErrorPlace> {
        let at = place_of(&self.xpath, &self.sources, &self.instructions, span)?;
        Some(urdr_xq_exec::ErrorPlace {
            module: at.uri,
            line: at.line,
            column: at.column,
        })
    }
}

impl urdr_xq_exec::ExpressionNamespaces for Places {
    fn namespace(&self, span: urdr_xq_exec::Span, prefix: &str) -> Option<Option<String>> {
        let names = self.xpath.names(span)?;
        // As in a cast written in the expression: an unprefixed name is in
        // the default namespace for element names.
        Some(if prefix.is_empty() {
            Some(names.default_element_namespace.clone())
        } else {
            names.lookup(prefix).map(str::to_owned)
        })
    }
}

impl Prepared {
    /// Where the transformation starts: the entry asked for, or the one
    /// chosen when none was.
    #[must_use]
    pub fn entry(&self) -> &Entry {
        &self.entry
    }
}

/// Runs `stylesheet` and returns its principal and secondary results.
///
/// # Errors
/// Static errors found while preparing the stylesheet to run, and
/// dynamic errors of the transformation, with W3C codes.
pub fn transform(stylesheet: &Stylesheet, options: TransformOptions) -> Result<TransformResult> {
    let prepared = prepare(stylesheet, options.entry.as_ref())?;
    run(stylesheet, &prepared, options)
}

/// Generates, analyzes and plans `stylesheet` for `entry`: everything up
/// to evaluation. `None` calls `xsl:initial-template` if the stylesheet
/// has one and applies the default mode otherwise.
///
/// A tool that checks a stylesheet without running it calls this after
/// [`crate::read_stylesheet`]: the static errors of expressions, such as
/// a variable that is not declared (`XPST0008`) or a function that does
/// not exist (`XPST0017`), are found here.
///
/// # Errors
/// Static errors found while preparing the stylesheet to run, with the
/// place of the expression in the stylesheet
/// ([`XsltError::location`](crate::XsltError::location)) where it has
/// one.
pub fn prepare(stylesheet: &Stylesheet, entry: Option<&Entry>) -> Result<Prepared> {
    prepare_with(stylesheet, entry, None)
}

/// [`prepare`], generating the module for the streaming executor when
/// `stream` is given.
pub(crate) fn prepare_with(
    stylesheet: &Stylesheet,
    entry: Option<&Entry>,
    stream: Option<&crate::generate::StreamGen>,
) -> Result<Prepared> {
    let initial = (XSLT_NS_INITIAL.0.to_owned(), XSLT_NS_INITIAL.1.to_owned());
    let entry = entry.cloned().unwrap_or_else(|| {
        let has_initial = stylesheet.declarations.iter().any(|d| {
            d.element.name == "template"
                && d.element.text("name").is_some_and(|n| {
                    crate::xpath::resolve_qname(n, &d.element.settings.names, None)
                        .is_ok_and(|q| q.uri == initial.0 && q.local == initial.1)
                })
        });
        if has_initial {
            Entry::Template(initial.clone())
        } else {
            Entry::Mode(None)
        }
    });
    let generated = crate::generate::generate_with(stylesheet, &entry, stream)?;
    let mode_names = generated.mode_names.clone();
    let mode_on_no_match = generated.mode_on_no_match.clone();
    let mut module = generated.module;
    // Where a static error of the generated module is written in the
    // stylesheet.
    let place = |span| {
        place_of(
            &stylesheet.xpath,
            &stylesheet.sources,
            &generated.places,
            span,
        )
    };
    let mut sc = StaticContext::new(Language::XQuery, Version::V3_1);
    sc.stylesheet = true;
    sc.base_uri = Some(stylesheet.settings.base_uri.clone());
    // The imported schema is the in-scope schema definitions (section
    // 3.15).
    sc.schema.clone_from(&stylesheet.schema);
    urdr_xq_analyze::analyze(&mut module, &sc, &NoModules).map_err(|e| {
        let code = match e.code() {
            // An unknown collation in the `order by` of `xsl:sort` or
            // `xsl:merge-key`.
            "XQST0076" => "XTDE1035",
            // A stylesheet function clashing with a constructor function
            // (duplicates are found before generating).
            "XQST0034" => "XTSE0770",
            c => c,
        };
        XsltError::new(code, e.message().to_owned()).at(place(e.span()))
    })?;
    let base = stylesheet.settings.base_uri.clone();
    let plan = urdr_xq_plan::lower_with(
        &module,
        &LowerOptions {
            namespaces: &[],
            base_uri: Some(&base),
            default_collation: None,
            libraries: &[],
            places: &[],
            schemas: stylesheet.schema.as_slice(),
            collations: &[],
            no_builtin_schemas: false,
            strip_keeps_ids: true,
            typed_copy_clauses: true,
            rising_maps: (!generated.result_document_names.is_empty())
                .then_some(RESULT_DOCUMENT_KEY),
            documents: 0,
        },
    )
    .map_err(|e| {
        let code = match e.code {
            // A `type` attribute that names no type of the imported
            // schema.
            "XQST0104" => "XTSE1520",
            c => c,
        };
        XsltError::new(code, e.message.clone()).at(place(e.span))
    })?;
    Ok(Prepared {
        plan,
        params: generated.params.into_iter().collect(),
        result_document_names: generated.result_document_names,
        document_packages: generated.document_packages,
        entry,
        mode_names,
        mode_on_no_match,
        places: Arc::new(Places {
            xpath: stylesheet.xpath.clone(),
            sources: stylesheet.sources.clone(),
            instructions: generated.places,
        }),
    })
}

/// Runs a stylesheet [`prepare`] made ready. `options.entry` is ignored:
/// the entry point was chosen when it was prepared.
///
/// # Errors
/// Dynamic errors of the transformation, with W3C codes.
pub fn run(
    stylesheet: &Stylesheet,
    prepared: &Prepared,
    options: TransformOptions,
) -> Result<TransformResult> {
    run_with(stylesheet, prepared, options, Vec::new(), None)
}

/// [`run`] for a raw result (`options.raw`) that may hold functions of
/// the stylesheet: the run is kept, so that they can be called for as
/// long as the [`KeptRun`] lives, on any thread. The run holds a copy
/// of the plan and everything it computed, so drop it when the result
/// holds no function. `None` when the result is not raw.
///
/// # Errors
/// As [`run`].
pub fn run_kept(
    stylesheet: &Stylesheet,
    prepared: &Prepared,
    options: TransformOptions,
) -> Result<(TransformResult, Option<KeptRun>)> {
    let mut kept = None;
    let result = run_with(stylesheet, prepared, options, Vec::new(), Some(&mut kept))?;
    Ok((result, kept))
}

/// [`run`], with the values of more external variables of the generated
/// module, by local name in its namespace (for the streaming executor).
/// With `keep`, a raw result is evaluated as a kept run, which is put
/// there.
pub(crate) fn run_with(
    stylesheet: &Stylesheet,
    prepared: &Prepared,
    mut options: TransformOptions,
    extra: Vec<(&str, Sequence)>,
    keep: Option<&mut Option<KeptRun>>,
) -> Result<TransformResult> {
    if stylesheet.strip_input_types {
        strip_inputs(&mut options);
    }
    let mut variables = HashMap::new();
    // The stylesheet keeps its static values in the form that crosses
    // threads; this run reads them as its own.
    let mut statics = urdr_xdm::Reading::new();
    for (i, ((uri, local), required)) in prepared.params.iter().enumerate() {
        // A static parameter keeps the value it had when the stylesheet
        // was compiled.
        let key = (uri.clone(), local.clone());
        let value = match stylesheet.statics.values.get(&key) {
            Some(kept) => Some(kept.to_local_in(&mut statics)),
            None => options.params.get(&key).cloned(),
        };
        match value {
            Some(v) => {
                variables.insert(var_name(GEN_NS, &crate::generate::param_var(i)), v);
            }
            None if *required => {
                return Err(XsltError::new(
                    "XTDE0050",
                    format!("the required stylesheet parameter ${local} is not given"),
                ));
            }
            None => {}
        }
    }
    if matches!(prepared.entry, Entry::Mode(_))
        && options.select.is_none()
        && options.context_item.is_none()
    {
        return Err(XsltError::new(
            "XTDE0044",
            "a transformation that starts in a mode needs an initial match selection",
        ));
    }
    let select = options.select.clone().unwrap_or_else(|| {
        options
            .context_item
            .clone()
            .map(Sequence::one)
            .unwrap_or_default()
    });
    variables.insert(var_name(GEN_NS, "select"), select);
    for (local, value) in extra {
        variables.insert(var_name(GEN_NS, local), value);
    }
    let param_map = |params: &HashMap<QName, Sequence>| {
        let mut map = urdr_xdm::XdmMap::new();
        for (k, v) in params {
            map.insert(
                urdr_xdm::AtomicValue::string(crate::generate::param_key(k)),
                v.clone(),
            );
        }
        Sequence::one(Item::Map(map))
    };
    variables.insert(
        var_name(GEN_NS, "entry-params"),
        param_map(&options.template_params),
    );
    let mut tunnel = param_map(&options.tunnel_params);
    if let Some(base) = &options.base_output_uri {
        let uri = urdr_xdm::AtomicValue::any_uri(base.as_str());
        variables.insert(
            var_name(GEN_NS, crate::generate::BASE_OUTPUT_VAR),
            Sequence::one(uri.clone()),
        );
        // The initial template or mode starts in final output state, at
        // the base output URI.
        if let Some(Item::Map(m)) = tunnel.get(0) {
            let mut m = m.clone();
            m.insert(
                urdr_xdm::AtomicValue::string(crate::generate::OUTPUT_KEY),
                Sequence::one(uri),
            );
            tunnel = Sequence::one(Item::Map(m));
        }
    }
    // A raw result keeps the nodes the initial template or mode delivers
    // as they are, so the instructions that copy must make their copies
    // themselves: no result tree will.
    let raw = options.raw || output_settings(stylesheet, None).is_ok_and(|s| !s.build_tree());
    if raw && let Some(Item::Map(m)) = tunnel.get(0) {
        let mut m = m.clone();
        m.insert(
            urdr_xdm::AtomicValue::string(crate::generate::COPIES_KEY),
            Sequence::one(urdr_xdm::AtomicValue::boolean(true)),
        );
        tunnel = Sequence::one(Item::Map(m));
    }
    variables.insert(var_name(GEN_NS, "entry-tunnel"), tunnel);
    for (i, arg) in options.function_params.iter().enumerate() {
        variables.insert(var_name(GEN_NS, &format!("arg{}", i + 1)), arg.clone());
    }
    variables.insert(
        var_name(GEN_NS, crate::generate::ASSERTIONS_VAR),
        Sequence::one(urdr_xdm::AtomicValue::boolean(options.assertions)),
    );
    // A stylesheet that writes result documents must not read what it
    // writes (`XTDE1500`), so the documents it reads are noted.
    let read = match &options.documents {
        Some(inner) if !prepared.result_document_names.is_empty() => {
            Some(Arc::new(ReadDocuments {
                inner: Arc::clone(inner),
                read: Arc::default(),
            }))
        }
        _ => None,
    };
    // The documents for the code of each package whose whitespace rules
    // are not the top-level package's, as the host reads them with those
    // rules; a host that cannot reads them as it reads the others.
    let document_sets = match (&options.documents, &options.package_documents) {
        (Some(_), Some(host)) => prepared
            .document_packages
            .iter()
            .map(|p| {
                let rules = Arc::new(crate::SpaceRules::of_package(stylesheet, *p));
                let inner = host.with_rules(&rules);
                match &read {
                    Some(r) => Arc::new(ReadDocuments {
                        inner,
                        read: Arc::clone(&r.read),
                    }) as Arc<dyn AvailableDocuments>,
                    None => inner,
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    let dc = DynamicContext {
        context_item: options.context_item.clone(),
        variables,
        documents: match &read {
            Some(r) => Some(Arc::clone(r) as Arc<dyn AvailableDocuments>),
            None => options.documents.clone(),
        },
        document_sets,
        max_call_depth: options.max_call_depth,
        cores: options.cores,
        shared_cores: options.shared_cores.clone(),
        interrupt: options.interrupt.clone(),
        // A 1.0 stylesheet runs its expressions with XPath 1.0
        // compatibility. An element with another `[xsl:]version` has its
        // expressions wrapped in the `urdr:xpath1-compatibility` pragma.
        xpath1_compatibility: stylesheet.settings.backwards_compatible(),
        current_datetime: options.current_datetime,
        transformer: options.transformer.clone(),
        modules: options.modules.clone(),
        validation_schemas: options.validation_schemas.clone(),
        trace: options
            .messages
            .clone()
            .map(|m| m as Arc<dyn urdr_xq_exec::TraceSink>),
        xml11: options.xml11,
        error_places: Some(prepared.places.clone() as Arc<dyn urdr_xq_exec::ErrorPlaces>),
        expression_namespaces: Some(
            prepared.places.clone() as Arc<dyn urdr_xq_exec::ExpressionNamespaces>
        ),
        ..DynamicContext::default()
    };
    // Where the whole result is the principal result and a result tree
    // is made of it as it is, the engine builds the result straight into
    // the tree's document node instead of handing it over to be copied
    // into one ([`result_tree`]): no `xsl:result-document` can leave a
    // marker in the result, and the output definition asks for a tree
    // and has no `item-separator`.
    let built = !options.raw
        && prepared.result_document_names.is_empty()
        && output_settings(stylesheet, None)
            .is_ok_and(|s| s.build_tree() && s.item_separator().is_none());
    let raw = if built {
        evaluate_to_document(&prepared.plan, &dc, options.base_output_uri.as_deref())
    } else if let Some(keep) = keep.filter(|_| options.raw) {
        // The kept run needs the plan for as long as it lives.
        urdr_xq_exec::evaluate_kept(Arc::new(prepared.plan.clone()), dc).map(|(value, run)| {
            *keep = Some(run);
            value
        })
    } else {
        evaluate_to_sequence(&prepared.plan, &dc)
    }
    .map_err(|e| {
        let (_, code) = e.code_name();
        XsltError::new(
            xslt_error_code(code, &e.message).to_owned(),
            e.message.clone(),
        )
    })?;
    let read = read.map(|r| std::mem::take(&mut *r.read.lock().unwrap_or_else(|e| e.into_inner())));
    split_result_documents(
        stylesheet,
        &prepared.result_document_names,
        raw,
        options.raw || built,
        options.base_output_uri.as_deref(),
        read.as_ref(),
    )
}

/// The start of the message of the engine's `XPTY0004` for a function
/// result that does not match its declared type.
pub(crate) const FUNCTION_RESULT: &str = "the function result does not match";

/// The code XSLT gives an engine error with `code` and `message`: the
/// XQuery errors of node construction, sorting and circularity that XSLT
/// names itself. `xsl:try` does the same for the errors it catches (the
/// generator's `xslt_error_codes`).
pub(crate) fn xslt_error_code<'a>(code: &'a str, message: &str) -> &'a str {
    match code {
        // A default namespace on an element in no namespace.
        "XQDY0102" if message.starts_with(urdr_xq_exec::NO_NAMESPACE_DEFAULT) => "XTDE0440",
        // Two namespace nodes for one prefix.
        "XQDY0102" => "XTDE0430",
        // An attribute or namespace node in a document node's content.
        "XPTY0004" if message.starts_with(urdr_xq_exec::DOCUMENT_CONTENT) => "XTDE0420",
        // Sort keys that cannot be compared (`xsl:sort` runs as
        // `order by`).
        "XPTY0004" if message.starts_with(urdr_xq_exec::ORDER_KEYS) => "XTDE1030",
        // A map or function item in the content of a node.
        "XQTY0105" => "XTDE0450",
        // A variable whose value depends on itself (a circularity).
        "XQDY0054" => "XTDE0640",
        // The result of an `xsl:function` that does not match its `as`
        // type, which the engine checks as XQuery does.
        "XPTY0004" if message.starts_with(FUNCTION_RESULT) => "XTTE0780",
        c => c,
    }
}

/// Takes the `xsl:result-document` markers out of a result. A document
/// with an empty `href` is the principal result; two with the same
/// `href` are `XTDE1490`. With `raw_results` no result tree is made of a
/// result: raw results are asked for, or `raw` is the principal result's
/// tree already.
///
/// A stylesheet with `xsl:try` ends its result with a map of every
/// result document the run finished ([`FINISHED_KEY`]): those a caught
/// error dropped from the result are result documents too (decision
/// `result-documents-in-try`).
fn split_result_documents(
    stylesheet: &Stylesheet,
    generated_names: &[crate::xpath::NameContext],
    raw: Sequence,
    raw_results: bool,
    base_output: Option<&str>,
    read: Option<&HashSet<String>>,
) -> Result<TransformResult> {
    let get = |m: &urdr_xdm::XdmMap, k: &str| m.get(&urdr_xdm::AtomicValue::string(k)).cloned();
    let text = |v: Option<Sequence>| {
        v.unwrap_or_default()
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                _ => String::new(),
            })
            .collect::<String>()
    };
    let mut documents: Vec<ResultDocument> = Vec::new();
    // Their absolutized URIs.
    let mut uris: Vec<String> = Vec::new();
    let mut principal = Vec::new();
    let mut replaced: Option<ResultDocument> = None;
    // The markers with their content, outermost first; a marker in the
    // content of another (a nested xsl:result-document) is a result
    // document of its own.
    let is_marker = |i: &Item| matches!(i, Item::Map(m) if get(m, RESULT_DOCUMENT_KEY).is_some());
    let mut markers: Vec<(urdr_xdm::XdmMap, Vec<Item>)> = Vec::new();
    let mut pending: Vec<Item> = Vec::new();
    // The markers of every result document the run finished, which a
    // stylesheet with `xsl:try` hands over at the end of its result.
    let mut finished: Vec<Item> = Vec::new();
    for item in raw.iter() {
        if is_marker(item) {
            pending.push(item.clone());
        } else if let Some(f) = match item {
            Item::Map(m) => get(m, FINISHED_KEY),
            _ => None,
        } {
            finished.extend(f.iter().cloned());
        } else {
            principal.push(item.clone());
        }
    }
    pending.reverse();
    while let Some(Item::Map(m)) = pending.pop() {
        let mut own = Vec::new();
        let mut nested = Vec::new();
        for i in get(&m, "value").unwrap_or_default().iter() {
            if is_marker(i) {
                nested.push(i.clone());
            } else {
                own.push(i.clone());
            }
        }
        markers.push((m, own));
        pending.extend(nested.into_iter().rev());
    }
    // A result document that was finished before an `xsl:catch` caught
    // an error is not in the result any more: the error dropped the value
    // of its `xsl:try`. It is a result document all the same (decision
    // `result-documents-in-try`). Each finished one has a URI of its own,
    // which tells those the result still has from those it lost.
    if !finished.is_empty() {
        let taken = |m: &urdr_xdm::XdmMap| text(get(m, TAKEN_URI_KEY));
        let mut seen: HashSet<String> = markers.iter().map(|(m, _)| taken(m)).collect();
        for item in finished {
            let Item::Map(m) = item else { continue };
            if !seen.insert(taken(&m)) {
                continue;
            }
            // A result document nested in this one was finished too,
            // and has its own place in the list.
            let own = get(&m, "value")
                .unwrap_or_default()
                .iter()
                .filter(|i| !is_marker(i))
                .cloned()
                .collect();
            markers.push((m, own));
        }
    }
    for (m, value) in &markers {
        let href = text(get(m, RESULT_DOCUMENT_KEY));
        // The absolutized `href` names the result: it is the base URI of
        // the document node (section 25.1), and the base output URI is
        // the principal result, as an empty `href` is.
        let uri = base_output
            .and_then(|base| urdr_xml_parse::uri::resolve_reference(&href, base))
            .unwrap_or_else(|| href.clone());
        let is_principal = uri.is_empty() || Some(&*uri) == base_output;
        if !is_principal && read.is_some_and(|r| r.contains(&uri)) {
            return Err(XsltError::new(
                "XTDE1500",
                format!(
                    "the stylesheet reads the document '{uri}' and writes a result document to it"
                ),
            ));
        }
        let value: Sequence = value.iter().cloned().collect();
        let index = text(get(m, "names")).parse::<usize>().unwrap_or(0);
        let names = generated_names.get(index).cloned().unwrap_or_default();
        let format = text(get(m, "format"));
        let output = (|| {
            let format = match format.trim() {
                "" => None,
                f => {
                    let q = crate::xpath::resolve_qname(f, &names, None)
                        .map_err(|e| XsltError::new("XTDE1460", e.to_string()))?;
                    Some((q.uri, q.local))
                }
            };
            let mut settings = output_settings(stylesheet, format.as_ref())?;
            // Made explicitly, so an XHTML `html` takes the `xhtml` method
            // whatever the stylesheet's version.
            settings.xhtml_by_default = true;
            if let Some(Item::Map(sm)) = get(m, "settings").and_then(|s| s.iter().next().cloned()) {
                for (k, v) in sm.iter() {
                    let k = urdr_xsd_types::to_string(k);
                    if k == "parameter-document" {
                        if let Some(Item::Node(d)) = v.iter().next() {
                            settings.add_document(d.clone(), &names)?;
                        }
                        continue;
                    }
                    let v = text(Some(v.clone()));
                    if k == "use-character-maps" {
                        settings.add_character_maps(stylesheet, &v, &names)?;
                    } else {
                        settings.add(&k, &v, &names)?;
                    }
                }
            }
            Ok::<_, XsltError>(settings)
        })();
        let (value, output) = match output {
            Ok(settings) => {
                let value = if settings.build_tree() && !raw_results {
                    let base = (!uri.is_empty()).then_some(&*uri);
                    let tree = result_tree(value, settings.item_separator(), base)?;
                    validate_result(stylesheet, tree, &text(get(m, "validation")))?
                } else {
                    value
                };
                let output = settings.params(&value);
                (value, output)
            }
            // A format no output definition declares is a dynamic error
            // whether or not the result is serialized.
            Err(e) if e.code() == "XTDE1460" => return Err(e),
            Err(e) => (value, Err(e)),
        };
        let doc = ResultDocument {
            href,
            value,
            output,
        };
        if is_principal && replaced.is_none() {
            replaced = Some(doc);
        } else if is_principal || uris.contains(&uri) {
            return Err(XsltError::new(
                "XTDE1490",
                format!("two result documents have the URI '{}'", doc.href),
            ));
        } else {
            documents.push(doc);
            uris.push(uri);
        }
    }
    let (principal, output) = match replaced {
        Some(d) if principal.is_empty() => (d.value, d.output),
        Some(_) => {
            return Err(XsltError::new(
                "XTDE1490",
                "the principal result is written twice (an xsl:result-document without href)",
            ));
        }
        None => {
            let principal: Sequence = principal.into_iter().collect();
            match output_settings(stylesheet, None) {
                Ok(settings) => {
                    let principal = if settings.build_tree() && !raw_results {
                        result_tree(principal, settings.item_separator(), base_output)?
                    } else {
                        principal
                    };
                    let output = settings.params(&principal);
                    (principal, output)
                }
                Err(e) => (principal, Err(e)),
            }
        }
    };
    Ok(TransformResult {
        principal,
        output,
        result_documents: documents,
    })
}

/// `xsl:initial-template`.
const XSLT_NS_INITIAL: (&str, &str) = (crate::names::XSLT_NS, "initial-template");

/// The result tree made from a raw result. With an `item-separator`, it
/// is made by sequence normalization (Serialization 3.1, section 2): the
/// separator as text between items, atomic values as text; without one,
/// as `xsl:document` would (XSLT 3.0, section 2.3.6). `base_uri` is the
/// base URI of the document node: the base output URI for the principal
/// result, the absolutized `href` for a secondary one.
///
/// # Errors
/// `SENR0001` for a map or function item in the value.
pub fn result_tree(
    value: Sequence,
    separator: Option<String>,
    base_uri: Option<&str>,
) -> Result<Sequence> {
    let joined = "declare variable $Q{urn:urdr:xslt}value external; \
         declare variable $Q{urn:urdr:xslt}separator external; \
         document { \
           for $Q{urn:urdr:xslt}i at $Q{urn:urdr:xslt}p in $Q{urn:urdr:xslt}value ! \
             (if (. instance of array(*)) then array:flatten(.) else .) \
           return (if ($Q{urn:urdr:xslt}p gt 1) then text { $Q{urn:urdr:xslt}separator } else (), \
                   if ($Q{urn:urdr:xslt}i instance of xs:anyAtomicType) \
                   then text { string($Q{urn:urdr:xslt}i) } else $Q{urn:urdr:xslt}i) }";
    let plain =
        "declare variable $Q{urn:urdr:xslt}value external; document { $Q{urn:urdr:xslt}value }";
    let text = if separator.is_some() { joined } else { plain };
    let mut module = urdr_xq_syntax::parse(text, urdr_xq_syntax::ParseOptions::default())
        .map_err(|e| XsltError::new(e.code(), e.message().to_owned()))?;
    let sc = StaticContext::new(Language::XQuery, Version::V3_1);
    urdr_xq_analyze::analyze(&mut module, &sc, &NoModules)
        .map_err(|e| XsltError::new(e.code(), e.message().to_owned()))?;
    let plan = urdr_xq_plan::lower_with(
        &module,
        &LowerOptions {
            namespaces: &[],
            base_uri,
            default_collation: None,
            libraries: &[],
            places: &[],
            schemas: &[],
            collations: &[],
            no_builtin_schemas: true,
            strip_keeps_ids: false,
            typed_copy_clauses: false,
            rising_maps: None,
            documents: 0,
        },
    )
    .map_err(|e| XsltError::new(e.code, e.message.clone()))?;
    let mut variables = HashMap::from([(var_name(GEN_NS, "value"), value)]);
    if let Some(sep) = separator {
        variables.insert(
            var_name(GEN_NS, "separator"),
            Sequence::from(vec![Item::Atomic(urdr_xdm::AtomicValue::string(sep))]),
        );
    }
    let dc = DynamicContext {
        variables,
        ..DynamicContext::default()
    };
    evaluate_to_sequence(&plan, &dc).map_err(|e| {
        let (_, code) = e.code_name();
        // A map or function item in a result tree is the serializer's
        // sequence normalization error.
        let code = if code == "XQTY0105" { "SENR0001" } else { code };
        XsltError::new(code.to_owned(), e.message.clone())
    })
}

/// The result tree `tree` of an `xsl:result-document`, validated as its
/// `validation` or `type` attribute says (section 25.4.4): `mode` is
/// `strict`, `lax`, a type `Q{uri}local`, or empty for none.
///
/// # Errors
/// `XTTE1550` for a document without exactly one element child and no
/// text, `XTTE1512` for strict validation without a declaration of that
/// element or an `xsi:type`, `XTTE1555` when IDs or IDREFs fail,
/// `XTTE1510` for a bad `xsi:type`, and otherwise `XTTE1510` (strict),
/// `XTTE1515` (lax) or `XTTE1540` (a type) for an invalid document.
fn validate_result(stylesheet: &Stylesheet, tree: Sequence, mode: &str) -> Result<Sequence> {
    use urdr_xml_validate::xsd::{self, ValidationErrorKind, ValidationMode};
    let mode = mode.trim();
    let Some(Item::Node(doc)) = tree.iter().next().cloned() else {
        return Ok(tree);
    };
    if mode.is_empty() {
        return Ok(tree);
    }
    let mut element = None;
    for c in doc.children() {
        match c.kind() {
            urdr_xdm::NodeKind::Element if element.is_none() => element = Some(c),
            urdr_xdm::NodeKind::Comment | urdr_xdm::NodeKind::ProcessingInstruction => {}
            _ => {
                return Err(XsltError::new(
                    "XTTE1550",
                    "a validated result document needs exactly one element child and no text",
                ));
            }
        }
    }
    let Some(element) = element else {
        return Err(XsltError::new(
            "XTTE1550",
            "a validated result document needs exactly one element child",
        ));
    };
    let schema = stylesheet
        .schema
        .clone()
        .unwrap_or_else(xsd::builtin_schema);
    let (validation, invalid) = match mode {
        "strict" => {
            let name = element.name();
            let (ns, local) = name
                .as_ref()
                .map(|n| (n.namespace().unwrap_or(""), n.local_name()))
                .unwrap_or_default();
            // An element with an `xsi:type` is validated against it.
            let typed = element.attributes().any(|a| {
                a.name().is_some_and(|n| {
                    n.namespace() == Some("http://www.w3.org/2001/XMLSchema-instance")
                        && n.local_name() == "type"
                })
            });
            if !typed && schema.element(ns, local).is_none() {
                return Err(XsltError::new(
                    "XTTE1512",
                    format!(
                        "strict validation needs a declaration of {}, and there is none",
                        name.map_or_else(String::new, |n| n.to_string())
                    ),
                ));
            }
            (ValidationMode::Strict, "XTTE1510")
        }
        "lax" => (ValidationMode::Lax, "XTTE1515"),
        eqname => {
            let ty = eqname
                .strip_prefix("Q{")
                .and_then(|r| r.split_once('}'))
                .and_then(|(uri, local)| schema.type_named(uri, local))
                .ok_or_else(|| {
                    XsltError::new("XTSE1520", format!("{eqname} is not a type of the schema"))
                })?;
            (ValidationMode::Type(ty), "XTTE1540")
        }
    };
    match xsd::validate_constructed(&schema, &doc, validation) {
        Ok(valid) => Ok(Sequence::one(Item::Node(valid))),
        Err(errors) => {
            let first = errors.first();
            let code = match first.map(|e| &e.kind) {
                // IDs and IDREFs are checked across the document;
                // identity constraints belong to their element.
                Some(ValidationErrorKind::Invalid(c)) if c.starts_with("cvc-id.") => "XTTE1555",
                // An element with `xsi:type` is assessed strictly, even
                // under lax validation.
                Some(ValidationErrorKind::Invalid(c))
                    if c.starts_with("cvc-elt.4.") && mode == "lax" =>
                {
                    "XTTE1510"
                }
                _ => invalid,
            };
            Err(XsltError::new(
                code,
                first.map_or_else(
                    || "the result document is not valid".to_owned(),
                    ToString::to_string,
                ),
            ))
        }
    }
}

/// Strips the type annotations of the source documents (section 4.4.1):
/// the trees of the initial match selection and of the global context
/// item, and the documents and collections the stylesheet reads.
fn strip_inputs(options: &mut TransformOptions) {
    let stripper = Arc::new(Stripper::default());
    let strip_item = |i: Item| match i {
        Item::Node(n) => Item::Node(stripper.node(&n)),
        other => other,
    };
    options.context_item = options.context_item.take().map(strip_item);
    if let Some(select) = options.select.take() {
        options.select = Some(select.iter().cloned().map(strip_item).collect());
    }
    if let Some(inner) = options.documents.take() {
        options.documents = Some(Arc::new(StrippedDocuments {
            inner,
            stripper: Arc::clone(&stripper),
        }));
    }
    if let Some(inner) = options.package_documents.take() {
        options.package_documents = Some(Arc::new(StrippedPackageDocuments { inner, stripper }));
    }
}

/// The documents of `inner` for each set of whitespace rules, without
/// type annotations.
#[derive(Debug)]
struct StrippedPackageDocuments {
    inner: Arc<dyn PackageDocuments>,
    stripper: Arc<Stripper>,
}

impl PackageDocuments for StrippedPackageDocuments {
    fn with_rules(&self, rules: &Arc<crate::SpaceRules>) -> Arc<dyn AvailableDocuments> {
        Arc::new(StrippedDocuments {
            inner: self.inner.with_rules(rules),
            stripper: Arc::clone(&self.stripper),
        })
    }
}

/// Untyped copies of trees, one for each tree, so that nodes of one tree
/// stay identical. Every thread of a transformation reads them, so a
/// copy is kept as its tree, not as a node of one thread.
#[derive(Debug, Default)]
struct Stripper(std::sync::Mutex<HashMap<urdr_xdm::TreeId, Arc<dyn urdr_xdm::TreeSource>>>);

impl Stripper {
    fn node(&self, n: &urdr_xdm::NodeHandle) -> urdr_xdm::NodeHandle {
        let id = n.tree().tree_id();
        let mut trees = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tree = trees.entry(id).or_insert_with(|| {
            let root = n.other(n.tree().root());
            Arc::clone(urdr_xdm::strip_type_annotations(&root).tree())
        });
        urdr_xdm::NodeHandle::of(tree, n.key())
    }

    /// The node [`node`](Self::node) gives for `n`, if the copy of its
    /// tree was made before; nothing is made here.
    fn made(&self, n: &urdr_xdm::NodeHandle) -> Option<urdr_xdm::NodeHandle> {
        let trees = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tree = trees.get(&n.tree().tree_id())?;
        Some(urdr_xdm::NodeHandle::of(tree, n.key()))
    }
}

/// The file functions of a wrapper around `self.inner`, passed on as they
/// are: a wrapper that left one out would answer that the host has no
/// files.
macro_rules! forward_files {
    () => {
        fn file_entry(
            &self,
            path: &std::path::Path,
        ) -> std::result::Result<Option<urdr_xq_exec::FileEntry>, urdr_xq_exec::DynamicError> {
            self.inner.file_entry(path)
        }

        fn file_list(
            &self,
            path: &std::path::Path,
        ) -> std::result::Result<Vec<urdr_xq_exec::FileEntry>, urdr_xq_exec::DynamicError> {
            self.inner.file_list(path)
        }

        fn file_bytes(
            &self,
            path: &std::path::Path,
        ) -> std::result::Result<Vec<u8>, urdr_xq_exec::DynamicError> {
            self.inner.file_bytes(path)
        }

        fn file_text(
            &self,
            path: &std::path::Path,
            encoding: &str,
            fallback: bool,
        ) -> std::result::Result<String, urdr_xq_exec::DynamicError> {
            self.inner.file_text(path, encoding, fallback)
        }

        fn file_write(
            &self,
            path: &std::path::Path,
            data: urdr_xq_exec::FileData<'_>,
            append: bool,
        ) -> std::result::Result<(), urdr_xq_exec::DynamicError> {
            self.inner.file_write(path, data, append)
        }

        fn file_create_dir(
            &self,
            path: &std::path::Path,
        ) -> std::result::Result<(), urdr_xq_exec::DynamicError> {
            self.inner.file_create_dir(path)
        }

        fn file_delete(
            &self,
            path: &std::path::Path,
            recursive: bool,
        ) -> std::result::Result<(), urdr_xq_exec::DynamicError> {
            self.inner.file_delete(path, recursive)
        }

        fn file_move(
            &self,
            from: &std::path::Path,
            to: &std::path::Path,
        ) -> std::result::Result<(), urdr_xq_exec::DynamicError> {
            self.inner.file_move(from, to)
        }
    };
}
pub(crate) use forward_files;

/// The documents of `inner`, with a note of each URI `fn:doc` or
/// `fn:unparsed-text` read, for `XTDE1500`.
#[derive(Debug)]
struct ReadDocuments {
    inner: Arc<dyn AvailableDocuments>,
    /// Shared by the document sets of one transformation.
    read: Arc<std::sync::Mutex<HashSet<String>>>,
}

impl ReadDocuments {
    fn note(&self, uri: &str) {
        let mut read = self.read.lock().unwrap_or_else(|e| e.into_inner());
        if !read.contains(uri) {
            read.insert(uri.to_owned());
        }
    }
}

impl AvailableDocuments for ReadDocuments {
    fn doc(
        &self,
        uri: &str,
    ) -> std::result::Result<urdr_xdm::NodeHandle, urdr_xq_exec::DynamicError> {
        let doc = self.inner.doc(uri)?;
        self.note(uri);
        Ok(doc)
    }

    /// A document that was read before is noted already, so giving it
    /// again leaves nothing behind. One that was not is asked for in
    /// turn: whether it is noted must not depend on which turns of a
    /// loop came to run.
    fn doc_at_hand(&self, uri: &str) -> Option<urdr_xdm::NodeHandle> {
        let noted = self
            .read
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(uri);
        if noted {
            self.inner.doc_at_hand(uri)
        } else {
            None
        }
    }

    fn doc_available(&self, uri: &str) -> bool {
        self.inner.doc_available(uri)
    }

    fn collection(
        &self,
        uri: Option<&str>,
    ) -> std::result::Result<Vec<urdr_xdm::NodeHandle>, urdr_xq_exec::DynamicError> {
        self.inner.collection(uri)
    }

    fn collection_items(
        &self,
        uri: Option<&str>,
    ) -> std::result::Result<Vec<Item>, urdr_xq_exec::DynamicError> {
        self.inner.collection_items(uri)
    }

    fn collection_count(
        &self,
        uri: Option<&str>,
    ) -> Option<std::result::Result<usize, urdr_xq_exec::DynamicError>> {
        self.inner.collection_count(uri)
    }

    fn uri_collection(
        &self,
        uri: Option<&str>,
    ) -> std::result::Result<Vec<String>, urdr_xq_exec::DynamicError> {
        self.inner.uri_collection(uri)
    }

    fn unparsed_text(
        &self,
        uri: &str,
        encoding: Option<&str>,
    ) -> std::result::Result<String, urdr_xq_exec::DynamicError> {
        let text = self.inner.unparsed_text(uri, encoding)?;
        self.note(uri);
        Ok(text)
    }

    fn resource_bytes(
        &self,
        uri: &str,
    ) -> std::result::Result<Vec<u8>, urdr_xq_exec::DynamicError> {
        self.inner.resource_bytes(uri)
    }

    forward_files!();
}

/// The documents of `inner`, without type annotations.
#[derive(Debug)]
struct StrippedDocuments {
    inner: Arc<dyn AvailableDocuments>,
    stripper: Arc<Stripper>,
}

impl AvailableDocuments for StrippedDocuments {
    fn doc(
        &self,
        uri: &str,
    ) -> std::result::Result<urdr_xdm::NodeHandle, urdr_xq_exec::DynamicError> {
        self.inner.doc(uri).map(|n| self.stripper.node(&n))
    }

    /// The untyped copy of a document the host has at hand, if the copy
    /// was made before: making one is left to a call in turn.
    fn doc_at_hand(&self, uri: &str) -> Option<urdr_xdm::NodeHandle> {
        self.stripper.made(&self.inner.doc_at_hand(uri)?)
    }

    fn doc_available(&self, uri: &str) -> bool {
        self.inner.doc_available(uri)
    }

    fn collection(
        &self,
        uri: Option<&str>,
    ) -> std::result::Result<Vec<urdr_xdm::NodeHandle>, urdr_xq_exec::DynamicError> {
        Ok(self
            .inner
            .collection(uri)?
            .iter()
            .map(|n| self.stripper.node(n))
            .collect())
    }

    fn collection_items(
        &self,
        uri: Option<&str>,
    ) -> std::result::Result<Vec<Item>, urdr_xq_exec::DynamicError> {
        Ok(self
            .inner
            .collection_items(uri)?
            .into_iter()
            .map(|i| match i {
                Item::Node(n) => Item::Node(self.stripper.node(&n)),
                other => other,
            })
            .collect())
    }

    /// Stripping type annotations leaves as many documents as there
    /// were, and a host that can count them may not have read them.
    fn collection_count(
        &self,
        uri: Option<&str>,
    ) -> Option<std::result::Result<usize, urdr_xq_exec::DynamicError>> {
        self.inner.collection_count(uri)
    }

    fn uri_collection(
        &self,
        uri: Option<&str>,
    ) -> std::result::Result<Vec<String>, urdr_xq_exec::DynamicError> {
        self.inner.uri_collection(uri)
    }

    fn unparsed_text(
        &self,
        uri: &str,
        encoding: Option<&str>,
    ) -> std::result::Result<String, urdr_xq_exec::DynamicError> {
        self.inner.unparsed_text(uri, encoding)
    }

    fn resource_bytes(
        &self,
        uri: &str,
    ) -> std::result::Result<Vec<u8>, urdr_xq_exec::DynamicError> {
        self.inner.resource_bytes(uri)
    }

    forward_files!();
}
