//! `fn:transform` (Functions and Operators 3.1, section 16.3.3): reads the
//! options map, compiles and runs the stylesheet, and builds the result
//! map. A host, such as the database engine, supplies how stylesheet
//! modules and the documents a stylesheet names are read
//! ([`TransformHost`]); everything is read when the call runs.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, NodeHandle, Payload, Sequence, XdmMap};
use urdr_xml_parse::ParseOptions;
use urdr_xml_serialize::Params;
use urdr_xq_exec::{AvailableDocuments, DynamicError, Interrupt, KeptRun, Span};

use crate::cache::{Compiled, StylesheetCache};
use crate::compile::{CompileOptions, ModuleLoader, read_stylesheet};
use crate::error::XsltError;
use crate::generate::{Entry, QName};
use crate::package::PackageLoader;
use crate::space::{SpaceRules, parse_source};
use crate::transform::{Prepared, TransformOptions, run_kept};

/// What `fn:transform` needs from its host.
pub trait TransformHost: ModuleLoader {
    /// The documents the prepared stylesheet may read with `fn:doc` and
    /// `fn:collection`; `base` is the stylesheet's base URI. `None` lets
    /// it read none.
    ///
    /// # Errors
    /// Why they cannot be read, such as a missing permission.
    fn documents(
        &self,
        prepared: &Prepared,
        base: &str,
    ) -> Result<Option<Arc<dyn AvailableDocuments>>, DynamicError>;

    /// The same documents read with the whitespace rules of a package
    /// the stylesheet uses, for the code of that package
    /// ([`TransformOptions::package_documents`]); `None`, the default,
    /// lets that code read what [`TransformHost::documents`] gives.
    fn package_documents(
        &self,
        prepared: &Prepared,
        base: &str,
    ) -> Option<Arc<dyn crate::PackageDocuments>> {
        let _ = (prepared, base);
        None
    }

    /// Whether what [`TransformHost::documents`] gives was built without
    /// regard for `xsl:strip-space`, as a database's stored documents
    /// are: the call then builds each document the stylesheet reads
    /// again with its whitespace rules ([`crate::rebuild_documents`],
    /// decision `strip-space-read-documents`). `false`, the default, is
    /// for a host that applies the rules itself or has no documents.
    fn documents_keep_whitespace(&self) -> bool {
        false
    }

    /// Where compiled stylesheets are kept between calls; `None`, the
    /// default, compiles the stylesheet on every call.
    fn stylesheets(&self) -> Option<&StylesheetCache> {
        None
    }

    /// Finds the packages that `xsl:use-package` names in the stylesheet
    /// whose base URI is `base`; `None`, the default, finds none
    /// (`XTSE3000`). The `package-name` option of `fn:transform` asks
    /// with its `stylesheet-base-uri`, or else the base URI of the call.
    fn packages(&self, base: &str) -> Option<Box<dyn PackageLoader + '_>> {
        let _ = base;
        None
    }

    /// The processor that runs `fn:transform` in the static expressions
    /// of a stylesheet this host compiles (decision
    /// `static-expressions-transform`), usually the host itself; `None`,
    /// the default, offers the function none there.
    fn static_transformer(&self) -> Option<Arc<dyn urdr_xq_exec::Transformer>> {
        None
    }

    /// The XQuery library modules the stylesheet whose base URI is `base`
    /// may load with `fn:load-xquery-module`; `None`, the default,
    /// switches the function off in it (`FOQM0006`).
    fn modules(&self, base: &str) -> Option<Arc<dyn urdr_xq_exec::ModuleSource>> {
        let _ = base;
        None
    }
}

/// How the results come back (`delivery-format`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Document,
    Serialized,
    Raw,
}

/// Runs `fn:transform($options)`. `caller_base` is the static base URI of
/// the call, against which a relative `stylesheet-location` resolves.
///
/// # Errors
/// `FOXT0001` for a requested property this processor does not have,
/// `FOXT0002` for options that are wrong or not supported, and also when
/// the stylesheet they name cannot be read or the host has no package of
/// the name and version asked for (decision `fn-transform`), `FOXT0003`
/// when a source node cannot be read or the transformation fails without
/// a code of its own, the XSLT error code when the stylesheet is wrong
/// or the transformation fails, and the query's stop errors when
/// `interrupt` stops it.
pub fn call_transform(
    options: &XdmMap,
    caller_base: Option<&str>,
    host: &dyn TransformHost,
    interrupt: &Interrupt,
) -> Result<XdmMap, DynamicError> {
    call_transform_kept(options, caller_base, host, interrupt).map(|(result, _)| result)
}

/// [`call_transform`], keeping the transformation's run when a raw
/// result holds a function, so that the function can be called while
/// the [`KeptRun`] lives (`Transformer::transform_kept` hands it to the
/// evaluator, which keeps it as long as the calling run). A function of
/// a stylesheet belongs to the run of its transformation; without this
/// it cannot be called once `fn:transform` has returned (`XPTY0004`).
///
/// # Errors
/// As [`call_transform`].
pub fn call_transform_kept(
    options: &XdmMap,
    caller_base: Option<&str>,
    host: &dyn TransformHost,
    interrupt: &Interrupt,
) -> Result<(XdmMap, Vec<KeptRun>), DynamicError> {
    let get = |k: &str| options.get(&AtomicValue::string(k));
    let streaming = requested_properties(get("requested-properties"))?;
    xslt_version(get("xslt-version"))?;
    let delivery = match string(get("delivery-format"), "delivery-format")?.as_deref() {
        None | Some("document") => Delivery::Document,
        Some("serialized") => Delivery::Serialized,
        Some("raw") => Delivery::Raw,
        Some("saved") => {
            return Err(invalid(
                "delivery-format 'saved' is not supported: results come back in the result map",
            ));
        }
        Some(other) => {
            return Err(invalid(format!(
                "unknown delivery-format '{other}'; use document, serialized or raw"
            )));
        }
    };
    let base_output = string(get("base-output-uri"), "base-output-uri")?;
    // Serialization parameters over the stylesheet's own for the
    // principal result.
    let serialization = match get("serialization-params").map(Sequence::as_slice) {
        None | Some([]) => None,
        Some([Item::Map(m)]) => Some(m.clone()),
        Some(_) => {
            return Err(DynamicError::w3c(
                "XPTY0004",
                "the fn:transform option 'serialization-params' must be a map",
                Span::default(),
            ));
        }
    };

    // The stylesheet: exactly one of location, node, text and package
    // name. A package given by its location, node or text is read as a
    // stylesheet is: its outermost element says which it is.
    let either = |stylesheet: Option<String>, package: Option<String>| match (stylesheet, package) {
        (Some(_), Some(_)) => Err(invalid(
            "give a stylesheet or a package to fn:transform, not both",
        )),
        (s, p) => Ok(s.or(p)),
    };
    let location = either(
        string(get("stylesheet-location"), "stylesheet-location")?,
        string(get("package-location"), "package-location")?,
    )?;
    let sheet_node = match (
        node(get("stylesheet-node"), "stylesheet-node")?,
        node(get("package-node"), "package-node")?,
    ) {
        (Some(_), Some(_)) => {
            return Err(invalid(
                "give a stylesheet or a package to fn:transform, not both",
            ));
        }
        (s, p) => s.or(p),
    };
    let text = either(
        string(get("stylesheet-text"), "stylesheet-text")?,
        string(get("package-text"), "package-text")?,
    )?;
    let package = string(get("package-name"), "package-name")?;
    let package_version = version(get("package-version"))?;
    // A relative `stylesheet-base-uri` resolves against the call's base.
    let given_base =
        string(get("stylesheet-base-uri"), "stylesheet-base-uri")?.map(|b| match caller_base {
            Some(c) => urdr_xml_parse::uri::resolve_reference(&b, c).unwrap_or(b),
            None => b,
        });
    let (bytes, base) = match (location, sheet_node, text, package) {
        // A package by name: the highest version the host has in the
        // range `package-version` gives, any version without it.
        (None, None, None, Some(name)) => {
            let range = package_version.as_deref().unwrap_or("*");
            if !crate::package::valid_range(range) {
                return Err(invalid(format!(
                    "the fn:transform option 'package-version' is not a version range: '{range}'"
                )));
            }
            let missing = || invalid(format!("there is no package {name} with version {range}"));
            // The host looks where `stylesheet-base-uri` points, or else
            // where the call is written; the package has its own base.
            let near = given_base.as_deref().or(caller_base).unwrap_or_default();
            let loader = host.packages(near).ok_or_else(missing)?;
            let chosen = crate::package::choose(&*loader, &name, range).ok_or_else(missing)?;
            let (base, bytes) = loader
                .load(&name, &chosen)
                .map_err(|e| invalid(format!("cannot read the package {name} {chosen}: {e}")))?;
            (bytes, base)
        }
        (Some(l), None, None, None) => {
            let uri = match caller_base {
                Some(b) => urdr_xml_parse::uri::resolve_reference(&l, b).unwrap_or(l),
                None => l,
            };
            let bytes = host
                .load(&uri)
                .map_err(|e| invalid(format!("cannot read the stylesheet {uri}: {e}")))?;
            (bytes, given_base.unwrap_or(uri))
        }
        (None, Some(n), None, None) => {
            let base = given_base
                .or_else(|| n.tree().base_uri(n.key()).map(|b| b.to_string()))
                .or_else(|| caller_base.map(str::to_owned))
                .unwrap_or_default();
            let text = urdr_xml_serialize::serialize_to_bytes(
                &Sequence::one(Item::Node(n)),
                &Params::default(),
            )
            .map_err(|e| invalid(format!("cannot read the stylesheet node: {}", e.message())))?;
            (text, base)
        }
        // Text has no base URI of its own, and the call's is not used:
        // without `stylesheet-base-uri`, a relative `xsl:include` or
        // `xsl:import` cannot be resolved (XTSE0165).
        (None, None, Some(t), None) => (t.into_bytes(), given_base.unwrap_or_default()),
        _ => {
            return Err(invalid(
                "give exactly one of stylesheet-location, stylesheet-node, stylesheet-text and \
                 package-name (or package-location, package-node, package-text)",
            ));
        }
    };

    let static_params = qname_map(get("static-params"), "static-params")?;
    let packages = host.packages(&base);
    let compile_options = CompileOptions {
        static_params: static_params.clone(),
        loader: Some(host),
        packages: packages.as_deref(),
        // fn:transform runs streamable constructs without streaming. A
        // caller that asks for a processor that supports streaming gets
        // the streamability analysis, so a stylesheet that declares
        // itself streamable and is not is XTSE3430.
        streamability: streaming,
        // Stylesheets fn:transform reads are XML 1.0.
        xml11: false,
        // Its results are values, and a serialized result is written
        // with `disable-output-escaping` in effect.
        ignore_disable_output_escaping: false,
        // The static expressions of the stylesheet share the limits of
        // the call, but not its count in the budget all queries share:
        // what they make can stay in the compiled stylesheet the server
        // keeps for later calls.
        static_host: crate::static_eval::StaticHost {
            transformer: host.static_transformer(),
            interrupt: interrupt.outside_the_budget(),
        },
    };
    let compiled = match host.stylesheets() {
        Some(cache) => cache.compile(&bytes, &base, &compile_options),
        None => read_stylesheet(&bytes, &base, &compile_options)
            .map(|s| Arc::new(Compiled::from_stylesheet(s))),
    }
    .map_err(xslt_error)?;
    let stylesheet = &*compiled.stylesheet;

    let function_params = function_params(get("function-params"))?;
    if get("initial-function").is_some_and(|v| !v.is_empty()) && get("function-params").is_none() {
        return Err(invalid("initial-function needs function-params"));
    }
    let entry = match (
        qname(get("initial-template"), "initial-template")?,
        qname(get("initial-mode"), "initial-mode")?,
        qname(get("initial-function"), "initial-function")?,
    ) {
        (Some(t), None, None) => Some(Entry::Template(t)),
        (None, Some(m), None) => Some(Entry::Mode(Some(m))),
        (None, None, Some(f)) => Some(Entry::Function(f, function_params.len())),
        (None, None, None) => None,
        _ => {
            return Err(invalid(
                "give at most one of initial-template, initial-mode and initial-function",
            ));
        }
    };
    let template_params = qname_map(get("template-params"), "template-params")?;
    let tunnel_params = qname_map(get("tunnel-params"), "tunnel-params")?;
    let prepared = compiled.prepare(entry.as_ref()).map_err(xslt_error)?;
    let documents = host.documents(&prepared, &stylesheet.settings.base_uri)?;
    let package_documents = host.package_documents(&prepared, &stylesheet.settings.base_uri);

    // The source: `source-node` is the global context item and the
    // initial match selection, with the stylesheet's whitespace rules.
    let space = SpaceRules::of(stylesheet);
    let strip = |item: Item| -> Result<Item, DynamicError> {
        match item {
            Item::Node(n) if !space.is_empty() => stripped(&n, &space),
            other => Ok(other),
        }
    };
    // The global context item is the root of the source node's tree,
    // and the initial match selection the node itself.
    let (source_root, source) = match node(get("source-node"), "source-node")? {
        None => (None, None),
        Some(n) if space.is_empty() => (Some(Item::Node(n.root())), Some(Item::Node(n))),
        Some(n) => {
            let root = n.parent().is_none();
            let Item::Node(d) = stripped(&n, &space)? else {
                return Err(failed("cannot read the source node"));
            };
            // Only the node itself is built again: below a document node
            // of its own.
            let selected = if root {
                d.clone()
            } else {
                d.children().next().unwrap_or_else(|| d.clone())
            };
            (Some(Item::Node(d)), Some(Item::Node(selected)))
        }
    };
    let global = match get("global-context-item").map(Sequence::iter) {
        None => None,
        Some(mut items) => match (items.next(), items.next()) {
            (None, _) => None,
            (Some(i), None) => Some(strip(i.clone())?),
            _ => {
                return Err(invalid("global-context-item must be a single item"));
            }
        },
    };
    let select = get("initial-match-selection").cloned();
    if source.is_some() && select.is_some() {
        return Err(invalid(
            "give a source-node or an initial-match-selection, not both",
        ));
    }
    let context_item = global.or(source_root);
    let select = select.or_else(|| source.map(Sequence::one));
    if matches!(prepared.entry(), Entry::Mode(_)) && select.is_none() {
        return Err(invalid(
            "applying templates needs a source-node or an initial-match-selection",
        ));
    }
    let mut params = qname_map(get("stylesheet-params"), "stylesheet-params")?;
    // Static parameters are also global parameters.
    for (k, v) in static_params {
        params.entry(k).or_insert(v);
    }

    let mut options = TransformOptions {
        entry: None,
        context_item,
        select,
        params,
        template_params,
        tunnel_params,
        function_params,
        raw: delivery == Delivery::Raw,
        documents,
        package_documents,
        max_call_depth: None,
        interrupt: interrupt.clone(),
        current_datetime: None,
        messages: None,
        assertions: false,
        base_output_uri: base_output.clone(),
        // `fn:transform` inside the called stylesheet has no XSLT
        // processor: the host is only borrowed for this call.
        transformer: None,
        modules: host.modules(&stylesheet.settings.base_uri),
        validation_schemas: Vec::new(),
        xml11: false,
        // On the thread that called `fn:transform`
        // ([`TransformOptions::cores`]).
        cores: None,
        shared_cores: None,
    };
    if host.documents_keep_whitespace() {
        crate::rebuild_documents(stylesheet, &mut options);
    }
    let (result, kept) =
        run_kept(stylesheet, &prepared, options).map_err(|e| match interrupt.reason() {
            Some(r) => DynamicError::stopped(r, Span::default()),
            None => xslt_error(e),
        })?;
    // Only a result that holds a function needs its run.
    let kept: Vec<KeptRun> = kept
        .filter(|_| {
            holds_function(&result.principal)
                || result
                    .result_documents
                    .iter()
                    .any(|d| holds_function(&d.value))
        })
        .into_iter()
        .collect();

    let deliver =
        |value: Sequence, output: Result<Params, XsltError>| -> Result<Sequence, DynamicError> {
            match delivery {
                Delivery::Document | Delivery::Raw => Ok(value),
                Delivery::Serialized => {
                    let params = output.map_err(xslt_error)?;
                    let text = urdr_xml_serialize::serialize(&value, &params)
                        .map_err(|e| failed(format!("{}: {}", e.code(), e.message())))?;
                    Ok(Sequence::one(Item::Atomic(AtomicValue::string(text))))
                }
            }
        };
    let mut out = XdmMap::new();
    let principal_empty = result.principal.iter().all(|i| match i {
        Item::Node(n) => n.children().next().is_none(),
        _ => false,
    });
    if !(principal_empty && !result.result_documents.is_empty()) {
        let key = base_output.clone().unwrap_or_else(|| "output".to_owned());
        let output = match &serialization {
            Some(options) => result.output.map(|p| with_serialization(p, options)),
            None => result.output.map(Ok),
        };
        let output = output.and_then(|r| r);
        out.insert(AtomicValue::string(key), deliver(result.principal, output)?);
    }
    for d in result.result_documents {
        let key = match &base_output {
            Some(b) => urdr_xml_parse::uri::resolve_reference(&d.href, b).unwrap_or(d.href),
            None => d.href,
        };
        out.insert(AtomicValue::string(key), deliver(d.value, d.output)?);
    }
    Ok((out, kept))
}

/// Whether `value` holds a function item, in a map or an array too.
pub(crate) fn holds_function(value: &Sequence) -> bool {
    value.iter().any(|item| match item {
        Item::Function(_) => true,
        Item::Map(m) => m.iter().any(|(_, v)| holds_function(v)),
        Item::Array(a) => a.members().iter().any(holds_function),
        _ => false,
    })
}

/// The stylesheet's serialization parameters with `serialization-params`
/// over them. The element lists and character maps are merged, the given
/// map's characters taking precedence (XSLT 3.0, section 26.2).
fn with_serialization(stylesheet: Params, options: &XdmMap) -> Result<Params, XsltError> {
    let mut p = stylesheet.clone();
    urdr_xq_functions::builtins::apply_serialization_options(&mut p, options)
        .map_err(|e| XsltError::new(e.code(), e.message().to_owned()))?;
    for n in stylesheet.cdata_section_elements {
        if !p.cdata_section_elements.contains(&n) {
            p.cdata_section_elements.push(n);
        }
    }
    for n in stylesheet.suppress_indentation {
        if !p.suppress_indentation.contains(&n) {
            p.suppress_indentation.push(n);
        }
    }
    for (c, s) in stylesheet.character_maps {
        p.character_maps.entry(c).or_insert(s);
    }
    Ok(p)
}

/// The source node again, built with `xsl:strip-space` applied.
fn stripped(n: &NodeHandle, space: &SpaceRules) -> Result<Item, DynamicError> {
    let text = urdr_xml_serialize::serialize_to_bytes(
        &Sequence::one(Item::Node(n.clone())),
        &Params::default(),
    )
    .map_err(|e| failed(format!("cannot read the source node: {}", e.message())))?;
    let base = n.tree().base_uri(n.key());
    let tree = parse_source(
        &text,
        ParseOptions {
            base_uri: base.as_deref(),
            ..ParseOptions::default()
        },
        space,
    )
    .map_err(|e| failed(format!("cannot read the source node: {}", e.message())))?;
    Ok(Item::Node(tree.root_handle()))
}

/// Checks `requested-properties`: each key names a system property and
/// its value the one the processor must have. This processor cannot
/// switch its properties, so one it does not have is `FOXT0001`.
/// Returns whether `xsl:supports-streaming` is asked for.
fn requested_properties(value: Option<&Sequence>) -> Result<bool, DynamicError> {
    let Some(value) = value else {
        return Ok(false);
    };
    let wrong = || {
        DynamicError::w3c(
            "XPTY0004",
            "the fn:transform option 'requested-properties' must be a map with xs:QName keys",
            Span::default(),
        )
    };
    let mut items = value.iter();
    let map = match (items.next(), items.next()) {
        (None, _) => return Ok(false),
        (Some(Item::Map(m)), None) => m,
        _ => return Err(wrong()),
    };
    let mut streaming = false;
    for (k, v) in map.iter() {
        let (namespace, local) = as_qname(k).ok_or_else(wrong)?;
        let have = if namespace == crate::names::XSLT_NS {
            crate::static_eval::system_property(&local)
        } else {
            ""
        };
        let wanted = match v.iter().next() {
            Some(Item::Atomic(a)) => match a.payload() {
                Payload::Boolean(b) => Some(if *b { "yes" } else { "no" }.to_owned()),
                Payload::String(s) => Some(s.to_string()),
                Payload::Decimal(d) => Some(d.to_string()),
                Payload::Integer(i) => Some(i.to_string()),
                _ => None,
            },
            _ => None,
        };
        let satisfied = v.len() == 1 && wanted.is_some_and(|w| w.trim() == have);
        if !satisfied {
            return Err(DynamicError::w3c(
                "FOXT0001",
                format!("this processor cannot provide the requested property {namespace}#{local}"),
                Span::default(),
            ));
        }
        streaming |=
            namespace == crate::names::XSLT_NS && local == "supports-streaming" && have == "yes";
    }
    Ok(streaming)
}

/// Checks that `xslt-version` is one `xs:decimal`. Every version runs
/// as XSLT 3.0, which reads stylesheets of earlier versions.
fn xslt_version(value: Option<&Sequence>) -> Result<(), DynamicError> {
    let Some(value) = value else {
        return Ok(());
    };
    let mut items = value.iter();
    match (items.next(), items.next()) {
        (None, _) => Ok(()),
        (Some(Item::Atomic(a)), None)
            if matches!(a.payload(), Payload::Decimal(_) | Payload::Integer(_)) =>
        {
            Ok(())
        }
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            "the fn:transform option 'xslt-version' must be one xs:decimal",
            Span::default(),
        )),
    }
}

/// `FOXT0002`: an option is wrong or not supported, or names a
/// stylesheet or package that cannot be read.
fn invalid(message: impl Into<String>) -> DynamicError {
    DynamicError::w3c("FOXT0002", message, Span::default())
}

/// `FOXT0003`: the transformation failed.
fn failed(message: impl Into<String>) -> DynamicError {
    DynamicError::w3c("FOXT0003", message, Span::default())
}

/// An XSLT error with its own code, as Functions and Operators asks
/// (`FOXT0003` is only for failures without a more specific code), and
/// its place in the stylesheet in the message.
fn xslt_error(e: XsltError) -> DynamicError {
    let code = urdr_xq_exec::static_code(e.code());
    let mut message = e.message().to_owned();
    if code != e.code() {
        message = format!("{}: {message}", e.code());
    }
    if let Some(l) = e.location() {
        message = format!("{message} (at {l})");
    }
    if URDR_CODES.contains(&code) {
        DynamicError::urdr(code, message, Span::default())
    } else {
        DynamicError::w3c(code, message, Span::default())
    }
}

/// Codes the evaluator raises in Urdr's own namespace.
const URDR_CODES: &[&str] = &[
    "TIME0001", "CANC0001", "LIMT0001", "LIMT0002", "LIMT0005", "NIMP0001",
];

/// A single string option. A node is atomized, as the function
/// conversion rules do: its string value.
fn string(value: Option<&Sequence>, name: &str) -> Result<Option<String>, DynamicError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let mut items = value.iter();
    match (items.next(), items.next()) {
        (None, _) => Ok(None),
        (Some(Item::Atomic(a)), None) if a.as_str().is_some() => Ok(a.as_str().map(str::to_owned)),
        (Some(Item::Node(n)), None) => Ok(Some(n.string_value())),
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            format!("the fn:transform option '{name}' must be one string"),
            Span::default(),
        )),
    }
}

/// The `function-params` option: an array, one member per argument.
fn function_params(value: Option<&Sequence>) -> Result<Vec<Sequence>, DynamicError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let mut items = value.iter();
    match (items.next(), items.next()) {
        (None, _) => Ok(Vec::new()),
        (Some(Item::Array(a)), None) => Ok(a.members().to_vec()),
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            "the fn:transform option 'function-params' must be an array",
            Span::default(),
        )),
    }
}

/// A single node option.
fn node(value: Option<&Sequence>, name: &str) -> Result<Option<NodeHandle>, DynamicError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let mut items = value.iter();
    match (items.next(), items.next()) {
        (None, _) => Ok(None),
        (Some(Item::Node(n)), None) => Ok(Some(n.clone())),
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            format!("the fn:transform option '{name}' must be one node"),
            Span::default(),
        )),
    }
}

/// The `package-version` option: a version or a range of versions as
/// `xsl:use-package` writes it (`1.*`), given as a string or a number.
fn version(value: Option<&Sequence>) -> Result<Option<String>, DynamicError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let mut items = value.iter();
    match (items.next(), items.next()) {
        (None, _) => Ok(None),
        (Some(Item::Atomic(a)), None) => Ok(Some(urdr_xsd_types::to_string(a).trim().to_owned())),
        (Some(Item::Node(n)), None) => Ok(Some(n.string_value().trim().to_owned())),
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            "the fn:transform option 'package-version' must be one string or number",
            Span::default(),
        )),
    }
}

/// An `xs:QName` as `(namespace, local)`.
fn as_qname(a: &AtomicValue) -> Option<QName> {
    match a.payload() {
        Payload::QName(q) => Some((
            q.namespace().unwrap_or_default().to_owned(),
            q.local_name().to_owned(),
        )),
        _ => None,
    }
}

/// A single `xs:QName` option.
fn qname(value: Option<&Sequence>, name: &str) -> Result<Option<QName>, DynamicError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let mut items = value.iter();
    match (items.next(), items.next()) {
        (None, _) => Ok(None),
        (Some(Item::Atomic(a)), None) if as_qname(a).is_some() => Ok(as_qname(a)),
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            format!("the fn:transform option '{name}' must be one xs:QName"),
            Span::default(),
        )),
    }
}

/// A `map(xs:QName, item()*)` option.
fn qname_map(
    value: Option<&Sequence>,
    name: &str,
) -> Result<HashMap<QName, Sequence>, DynamicError> {
    let wrong = || {
        invalid(format!(
            "the fn:transform option '{name}' must be a map with xs:QName keys"
        ))
    };
    let Some(value) = value else {
        return Ok(HashMap::new());
    };
    let mut items = value.iter();
    match (items.next(), items.next()) {
        (None, _) => Ok(HashMap::new()),
        (Some(Item::Map(m)), None) => m
            .iter()
            .map(|(k, v)| as_qname(k).map(|q| (q, v.clone())).ok_or_else(wrong))
            .collect(),
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            format!("the fn:transform option '{name}' must be a map"),
            Span::default(),
        )),
    }
}
