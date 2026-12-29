//! Running a query: analyze, plan, evaluate, serialize each item.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use std::collections::HashMap;

use urdr_xdm::{AtomicValue, Item, NodeHandle, NodeKey, NodeKind, Sequence, TreeSource};
use urdr_xml_serialize::{
    JsonNodes, Method, Params, URDR_SERIALIZATION_NAMESPACE, serialize, serialize_to_bytes,
};
use urdr_xq_analyze::{
    ExpandedName, OutputDeclarations, StaticContext, analyze_program, output_declarations,
};
use urdr_xq_exec::{
    AvailableDocuments, DynamicContext, IndexResults, Interrupt, evaluate_updating,
};
use urdr_xq_plan::{
    LowerOptions, Op, VarName, document_calls, fulltext_scans, index_scans, lower_with,
    use_path_index,
};
use urdr_xq_syntax::{Language, Version};
use urdr_xq_update::PendingUpdates;

use crate::available::{Available, Prefetched};
use crate::error::{EngineError, ErrorCode};
use crate::plans::Planned;
use crate::query::{
    CancelToken, ItemKind, OutputMethod, QueryLanguage, QueryLimits, QueryRequest, SerializedItem,
};
use crate::query_modules::{QueryImports, QueryModules, StoredModules};
use crate::query_schemas::QuerySchemas;
use crate::resources::Resources;
use crate::schemas::{Sources, Web};
use crate::slots::Slots;

/// Result items, serialized one at a time as the caller pulls them.
pub(crate) type ItemIter = Box<dyn Iterator<Item = Result<SerializedItem, EngineError>> + Send>;

/// Where a query runs: on its own, after waiting in line for a free slot
/// ([`crate::Engine::with_max_running`]), or in an open transaction.
pub(crate) enum Place<'a> {
    /// On its own, in line for one of these slots.
    Line(&'a Slots),
    /// In the open transaction with this database and ID (U-05): the
    /// query reads that database as the transaction sees it, and saves
    /// its changes in the transaction. It does not wait for a slot, since
    /// queries in line may wait for what the transaction holds.
    Transaction(&'a str, u64),
}

/// Runs a query, at `place`; an updating query saves the documents it
/// changes before any result item is returned. Also returns how many
/// documents changed. The query's time limit counts from the call, so
/// waiting for a slot uses it up too.
#[allow(clippy::too_many_arguments)] // Two call sites, the session's and the transaction's.
pub(crate) fn execute(
    resources: &Arc<Resources>,
    web: &Web,
    user: &str,
    request: &QueryRequest,
    limits: QueryLimits,
    implicit_timezone: i16,
    cancel: &CancelToken,
    place: Place<'_>,
) -> Result<(ItemIter, u64), EngineError> {
    let Answer {
        sequence,
        params,
        changed,
        still_read,
    } = evaluate_and_save(
        resources,
        web,
        user,
        request,
        limits,
        implicit_timezone,
        cancel,
        place,
    )?;
    // The caller may pull the items on another thread: they wait in the
    // form that crosses threads, and each is read where it is serialized.
    let items: Vec<urdr_xdm::SentItem> = {
        let mut sending = urdr_xdm::Sending::new();
        sequence
            .iter()
            .map(|item| item.to_sent_in(&mut sending))
            .collect()
    };
    let cancel = cancel.clone();
    let params = Arc::new(params);
    let mut returned: u64 = 0;
    let mut over = false;
    let items: ItemIter = Box::new(items.into_iter().map_while(move |item| {
        if over {
            return None;
        }
        if cancel.is_cancelled() {
            over = true;
            return Some(Err(cancelled()));
        }
        let serialized = serialize_item(item.to_local(), &params);
        if let Some(e) = still_read.as_ref().and_then(|a| a.failed()) {
            over = true;
            return Some(Err(dynamic_error(e.clone())));
        }
        if let (Ok(s), Some(max)) = (&serialized, limits.result_size) {
            returned = returned.saturating_add(s.data.len() as u64);
            if returned > max {
                over = true;
                return Some(Err(too_large(max)));
            }
        }
        Some(serialized)
    }));
    Ok((items, changed))
}

/// Runs a query like [`execute`], and serializes its whole result as one
/// document, as Serialization 3.1 serializes a query's result: with the
/// method and parameters the query declares, or those of the request.
/// Also returns how many documents changed.
#[allow(clippy::too_many_arguments)] // Two call sites, the session's and the transaction's.
pub(crate) fn execute_document(
    resources: &Arc<Resources>,
    web: &Web,
    user: &str,
    request: &QueryRequest,
    limits: QueryLimits,
    implicit_timezone: i16,
    cancel: &CancelToken,
    place: Place<'_>,
) -> Result<(crate::OutputDocument, u64), EngineError> {
    let Answer {
        sequence,
        params,
        changed,
        still_read,
    } = evaluate_and_save(
        resources,
        web,
        user,
        request,
        limits,
        implicit_timezone,
        cancel,
        place,
    )?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let data = serialize_to_bytes(&sequence, &params).map_err(serialization_error)?;
    if let Some(e) = still_read.as_ref().and_then(|a| a.failed()) {
        return Err(dynamic_error(e.clone()));
    }
    if let Some(max) = limits.result_size
        && data.len() as u64 > max
    {
        return Err(too_large(max));
    }
    Ok((
        crate::transform::output(String::new(), data, &params),
        changed,
    ))
}

fn too_large(max: u64) -> EngineError {
    EngineError::new(
        ErrorCode::LIMT0002,
        format!("the query's results exceed the limit of {max} bytes"),
    )
}

/// What a query gave.
struct Answer {
    sequence: Sequence,
    /// The serialization parameters for it.
    params: Params,
    /// How many documents changed.
    changed: u64,
    /// The documents the query read, if the result still reads from them
    /// (decision `documents-put-back`): kept until it was read.
    still_read: Option<Arc<Available>>,
}

/// Evaluates a query and saves what an updating query changed. Waits for
/// a slot first at [`Place::Line`], and holds it until the changes are
/// saved.
#[allow(clippy::too_many_arguments)] // Called by `execute` and `execute_document`.
fn evaluate_and_save(
    resources: &Arc<Resources>,
    web: &Web,
    user: &str,
    request: &QueryRequest,
    limits: QueryLimits,
    implicit_timezone: i16,
    cancel: &CancelToken,
    place: Place<'_>,
) -> Result<Answer, EngineError> {
    let deadline = limits.deadline(Instant::now(), request.timeout_ms);
    // Held until the query has evaluated and saved its changes; its
    // results are sent after the slot is free again.
    let (_slot, txn) = match place {
        Place::Line(slots) => (Some(slots.take(deadline, cancel)?), None),
        Place::Transaction(database, id) => (None, Some((database, id))),
    };
    let implicit_timezone = match request.implicit_timezone {
        Some(minutes) => crate::query::check_timezone(minutes)?,
        None => implicit_timezone,
    };
    let language = check_language(request)?;
    // One count of memory for the whole request: the XML of its
    // variables, read here, counts in it for as long as the trees live,
    // with what each run of the query holds.
    let interrupt = resources.interrupt(deadline, Some(cancel.flag()), limits.memory);
    let (variables, _text) = crate::vars::convert(&request.variables, &interrupt)?;
    let (plan, outputs) = plan(resources, web, user, request, language, &variables)?;
    let params = params(request, &outputs)?;
    let values = single_values(&variables);
    let plan = resources.use_fulltext(user, request.context.as_ref(), plan, &values)?;
    let run = |plan: Op, values, variables, best_first: bool| {
        evaluate(
            resources,
            user,
            request,
            plan,
            values,
            variables,
            Settings {
                limits,
                implicit_timezone,
            },
            interrupt.clone(),
            cancel,
            best_first,
            txn,
        )
    };
    // A query that uses a full-text search only through its first few
    // passing hits gets the best few first; if it runs past them, its
    // result may be short, and it runs again with every hit (decision
    // `best-hits-first`). Its result is collected before any of it is
    // sent, so the first run leaves no trace.
    // A query that writes files runs once: its writes cannot be taken
    // back.
    let again = (!crate::topn::top_searches(&plan).is_empty()
        && !urdr_xq_exec::writes_files(&plan))
    .then(|| (plan.clone(), values.clone(), variables.clone()));
    let mut ran = run(plan, values, variables, again.is_some())?;
    if ran.ran_out
        && let Some((plan, values, variables)) = again
    {
        ran = run(plan, values, variables, false)?;
    }
    // A document that could not be read back ended the query, and
    // everything after it is not to be believed.
    if let Some(e) = ran.available.as_ref().and_then(|a| a.failed()) {
        return Err(dynamic_error(e.clone()));
    }
    let (sequence, pul) = ran.result.map_err(dynamic_error)?;
    let mut changed = 0;
    if let Some(changes) = crate::update::changes(&pul, ran.available.as_deref())? {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let scope = match txn {
            Some((db, _)) if db != changes.database => {
                return Err(EngineError::new(
                    ErrorCode::TXN0002,
                    format!(
                        "a transaction on database {db:?} cannot change documents of \
                         database {:?}",
                        changes.database
                    ),
                ));
            }
            Some((_, id)) => crate::txns::Scope::Open(id),
            None => crate::txns::Scope::Auto,
        };
        changed = resources.save_versions(user, scope, changes)?;
    }
    let still_read = ran.available.filter(|a| a.read_by_result());
    Ok(Answer {
        sequence,
        params,
        changed,
        still_read,
    })
}

/// What [`evaluate`] needs besides the query.
#[derive(Clone, Copy)]
struct Settings {
    limits: QueryLimits,
    implicit_timezone: i16,
}

/// One run of a planned query: what the evaluator gave, and whether it
/// ran past the best hits of a full-text search that got only those.
struct Ran {
    result: Result<(Sequence, PendingUpdates), urdr_xq_exec::DynamicError>,
    ran_out: bool,
    /// The documents the query read, for saving what it changed.
    available: Option<Arc<Available>>,
}

/// Reads what `plan` needs and evaluates it; with `best_first`, full-text
/// searches whose hits the query needs only a few of get their best few
/// (decision `best-hits-first`).
#[allow(clippy::too_many_arguments)] // One call site, in `execute`.
fn evaluate(
    resources: &Arc<Resources>,
    user: &str,
    request: &QueryRequest,
    mut plan: Op,
    values: HashMap<VarName, AtomicValue>,
    variables: HashMap<VarName, Sequence>,
    settings: Settings,
    interrupt: Interrupt,
    cancel: &CancelToken,
    best_first: bool,
    txn: Option<(&str, u64)>,
) -> Result<Ran, EngineError> {
    let mut index = None;
    let mut documents = None;
    let mut context_item = None;
    let mut prefetched = None;
    let mut read = None;
    let uses_documents = request.context.is_some()
        || !document_calls(&plan).is_empty()
        || index_scans(&plan).iter().any(|s| s.source.is_some())
        || !fulltext_scans(&plan).is_empty()
        // Files the server opens may be named by any URI the query
        // computes, so every query may read them.
        || !resources.sandbox().is_closed();
    if uses_documents {
        let (rewritten, available) = resources.prepare(
            user,
            request.context.as_ref(),
            plan,
            values,
            settings.limits.memory,
            best_first,
            None,
            txn,
        )?;
        plan = rewritten;
        let mut context = None;
        if let Some(doc) = &request.context
            && let Some(got) = available.databases.get(&doc.database)
            && let Some(stored) = got.docs.get(&doc.path)
        {
            let source: Arc<dyn TreeSource> = Arc::clone(stored) as Arc<dyn TreeSource>;
            let results: HashMap<usize, Vec<NodeKey>> = got
                .context_scans
                .iter()
                .map(|(id, labels)| (*id, labels.iter().filter_map(|l| stored.find(l)).collect()))
                .collect();
            context_item = Some(Item::Node(NodeHandle::new(
                Arc::clone(&source),
                stored.root(),
            )));
            context = Some((source.tree_id(), results, source));
        }
        let p = Arc::new(Prefetched {
            context,
            sources: available.scan_results(),
            late: available.late_scans(),
            scan_counts: available.scan_counts(),
            fulltext: available.fulltext_results(),
            counts: available.fulltext_counts(),
            cut: available.cut_searches(),
            ran_out: AtomicBool::new(false),
        });
        prefetched = Some(Arc::clone(&p));
        index = Some(p as Arc<dyn IndexResults>);
        available.count_memory_in(&interrupt);
        available.put_back_documents(&interrupt);
        let available = Arc::new(available);
        read = Some(Arc::clone(&available));
        documents = Some(available as Arc<dyn AvailableDocuments>);
    }
    let dynamic = DynamicContext {
        context_item,
        variables,
        index,
        documents,
        interrupt,
        implicit_timezone: settings.implicit_timezone,
        modules: Some(Arc::new(QueryModules {
            resources: Arc::clone(resources),
            user: user.to_owned(),
            context: request
                .context
                .as_ref()
                .map(|d| format!("/{}/{}", d.database, d.path)),
        })),
        transformer: Some(Arc::new(crate::transform::QueryTransformer {
            resources: Arc::clone(resources),
            user: user.to_owned(),
            memory: settings.limits.memory,
        })),
        // The turns of a loop run on the threads the engine allows, as
        // long as the count all queries share has one free (decision
        // `query-cores`).
        cores: settings.limits.threads_for(request.cores),
        shared_cores: Some(resources.helpers()),
        ..DynamicContext::default()
    };
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    // The evaluator streams internally; collecting here keeps the plan's
    // borrows inside this call. Items are still serialized lazily.
    let result = evaluate_updating(&plan, &dynamic);
    Ok(Ran {
        result,
        ran_out: prefetched.is_some_and(|p| p.ran_out()),
        available: read,
    })
}

/// The external variables bound to one atomic value, which the host can
/// use before the query runs.
pub(crate) fn single_values(
    variables: &HashMap<VarName, Sequence>,
) -> HashMap<VarName, AtomicValue> {
    variables
        .iter()
        .filter_map(|(name, value)| match value.iter().collect::<Vec<_>>()[..] {
            [Item::Atomic(a)] => Some((name.clone(), a.clone())),
            _ => None,
        })
        .collect()
}

/// Analyzes and plans the query: everything up to reading storage. Also
/// returns the serialization parameters the query declares.
///
/// `import schema` reads the schemas the query names as `user` may read
/// them ([`QuerySchemas`]); relative locations resolve against the
/// context document.
fn plan(
    resources: &Resources,
    web: &Web,
    user: &str,
    request: &QueryRequest,
    language: Language,
    variables: &HashMap<VarName, Sequence>,
) -> Result<(Op, OutputDeclarations), EngineError> {
    let declared = || {
        variables
            .keys()
            .map(|n| (n.namespace.to_string(), n.local.to_string()))
            .collect::<Vec<_>>()
    };
    let key = crate::plans::PlanKey::new(
        &request.query,
        language,
        if language == Language::XPath {
            declared()
        } else {
            Vec::new()
        },
    );
    let base = request
        .context
        .as_ref()
        .map(|d| format!("/{}/{}", d.database, d.path));
    if let Some(found) = key.as_ref().and_then(|k| resources.plans.get(k))
        && found
            .context
            .as_ref()
            .is_none_or(|c| Some(c) == base.as_ref())
        && found.modules.iter().all(|m| m.holds(resources, user))
    {
        return Ok(found.plan);
    }
    let mut static_context = StaticContext::new(language, Version::V3_1);
    // XQuery queries may update stored documents (U-04).
    static_context.update = language == Language::XQuery;
    if language == Language::XPath {
        // XPath has no prolog: the host declares the variables it binds.
        // An XQuery query declares them with `declare variable ... external`.
        static_context.variables = variables
            .keys()
            .map(|n| ExpandedName::new(&*n.namespace, &*n.local))
            .collect();
    }
    let imports = QueryImports {
        schemas: QuerySchemas::new(Sources::new(resources, web, user), base.clone()),
        modules: StoredModules::new(resources, user, base),
    };
    let program =
        analyze_program(&request.query, &static_context, &imports).map_err(|e| static_error(&e))?;
    let module = &program.main;
    let outputs = output_declarations(module, &static_context);
    let places = urdr_xq_exec::module_places(&program.sources);
    let options = LowerOptions {
        schemas: &program.schemas,
        libraries: &program.libraries,
        places: &places,
        ..LowerOptions::default()
    };
    let plan = lower_with(module, &options).map_err(|e| {
        EngineError::query(e.namespace, e.code, e.message, (e.span.start, e.span.end))
    })?;
    // Every path the path index can answer uses it (maintainer's choice);
    // declared range indexes are added with the context document's
    // collection, where only exact answers use them (decision 56).
    let planned = (use_path_index(plan), outputs);
    // Imported schemas depend on what is stored and on the user, so plans
    // with them are not kept; plans with modules are, with the stamps of
    // the modules, checked before each use.
    if let Some(key) = key
        && program.schemas.is_empty()
    {
        resources.plans.put(
            key,
            Planned {
                plan: planned.clone(),
                modules: imports.modules.read(),
                context: imports.modules.used_context(),
            },
        );
    }
    Ok(planned)
}

/// A static error as the engine reports it. An error inside an imported
/// library module points at the query's `import module` that led to it,
/// and its message names the module's place, line and column.
fn static_error(e: &urdr_xq_analyze::StaticError) -> EngineError {
    let span = e.import_span().unwrap_or_else(|| e.span());
    let message = match (e.location(), e.module()) {
        (Some(place), _) => format!("in module {place}: {}", e.message()),
        (None, Some(namespace)) => format!("in module {namespace}: {}", e.message()),
        (None, None) => e.message().to_owned(),
    };
    EngineError::query(crate::W3C_ERRORS, e.code(), message, (span.start, span.end))
}

/// A dynamic error as the engine reports it. One raised in the code of an
/// imported library module names the module's place, line and column in
/// its message, and has no span, since its span is in the module's text,
/// not the query's.
fn dynamic_error(e: urdr_xq_exec::DynamicError) -> EngineError {
    let Some(place) = e.module() else {
        return EngineError::query(e.namespace, e.code, e.message, (e.span.start, e.span.end));
    };
    let (line, column) = place.line_column(e.span.start);
    let name = place.name.clone();
    let mut error = EngineError::query(
        e.namespace,
        e.code,
        format!(
            "in module {name}, line {line}, column {column}: {}",
            e.message
        ),
        (0, 0),
    );
    error.span = None;
    error
}

/// The plan the query would run with, as indented text, without running
/// it (decision 58). Output options are ignored.
pub(crate) fn explain(
    resources: &Resources,
    web: &Web,
    user: &str,
    request: &QueryRequest,
) -> Result<String, EngineError> {
    let language = check_language(request)?;
    // Not evaluated, so not limited per query; the server's queries
    // share the memory the variables' XML takes all the same.
    let interrupt = resources.interrupt(None, None, None);
    let (variables, _text) = crate::vars::convert(&request.variables, &interrupt)?;
    let (plan, _) = plan(resources, web, user, request, language, &variables)?;
    let mut plan = resources.use_fulltext(
        user,
        request.context.as_ref(),
        plan,
        &single_values(&variables),
    )?;
    if let Some(doc) = &request.context {
        plan = resources.plan_for(user, &doc.database, &doc.path, plan)?;
    }
    Ok(urdr_xq_plan::explain(&plan))
}

fn check_language(request: &QueryRequest) -> Result<Language, EngineError> {
    if !(request.language_version.is_empty() || request.language_version == "3.1") {
        return Err(not_implemented(&format!(
            "language version {}",
            request.language_version
        )));
    }
    Ok(match request.language {
        QueryLanguage::XQuery => Language::XQuery,
        QueryLanguage::XPath => Language::XPath,
    })
}

fn serialize_item(item: Item, params: &Params) -> Result<SerializedItem, EngineError> {
    let (kind, type_name) = match &item {
        Item::Atomic(a) => (ItemKind::Atomic, Some(a.type_annotation().to_string())),
        Item::Node(n) => (
            match n.kind() {
                NodeKind::Document => ItemKind::Document,
                NodeKind::Element => ItemKind::Element,
                NodeKind::Attribute => ItemKind::Attribute,
                NodeKind::Text => ItemKind::Text,
                NodeKind::Namespace => ItemKind::Namespace,
                NodeKind::ProcessingInstruction => ItemKind::ProcessingInstruction,
                NodeKind::Comment => ItemKind::Comment,
            },
            None,
        ),
        Item::Map(_) => (ItemKind::Map, None),
        Item::Array(_) => (ItemKind::Array, None),
        Item::Function(_) => (ItemKind::Function, None),
    };
    let text = serialize(&Sequence::one(item), params)
        .map_err(|e| EngineError::query(crate::W3C_ERRORS, e.code(), e.message(), (0, 0)))?;
    Ok(SerializedItem {
        kind,
        type_name,
        data: text.into_bytes(),
    })
}

/// The serialization parameters for the query's result items (decision
/// `output-precedence`): Urdr's defaults for result items, then what the
/// query declares with `declare option output:...`, then what the request
/// sets explicitly, which wins.
///
/// Requests may also set Urdr's own parameters, named
/// `Q{urn:urdr:serialization}json-nodes` and `...json-arrays`
/// ([`Params::set_extension`]).
fn params(request: &QueryRequest, outputs: &OutputDeclarations) -> Result<Params, EngineError> {
    let mut params = Params {
        // Items are serialized one by one; an XML declaration on each
        // would be noise, so it is off unless asked for.
        omit_xml_declaration: true,
        // Attributes come back as their values in JSON (maintainer's
        // decision, slice 1 of Phase 1).
        json_attribute_values: true,
        // Elements and documents come back as plain JSON, not as a string
        // of their XML (decision `xml-to-json`).
        json_nodes: JsonNodes::Direct,
        ..Params::default()
    };
    let extension_prefix = format!("Q{{{URDR_SERIALIZATION_NAMESPACE}}}");
    // Asking for a node output method asks for the W3C way of writing
    // nodes in JSON, unless `json-nodes` is set as well.
    let names = || {
        outputs
            .options
            .iter()
            .chain(&request.output_parameters)
            .map(|(name, _)| name.as_str())
    };
    if names().any(|n| n == "json-node-output-method")
        && !names().any(|n| n.strip_prefix(extension_prefix.as_str()) == Some("json-nodes"))
    {
        params.json_nodes = JsonNodes::W3c;
    }
    let resolve = |p: &str| outputs.resolve(p);
    for (name, value) in &outputs.options {
        if name == "parameter-document" {
            // Reading it would need file access, which queries do not have
            // (invariant 15).
            return Err(not_implemented("output:parameter-document"));
        }
        params
            .set(name, value, &resolve)
            .map_err(serialization_error)?;
    }
    if let Some(method) = request.output_method {
        params.method = match method {
            OutputMethod::Xml => Method::Xml,
            OutputMethod::Json => Method::Json,
            OutputMethod::Adaptive => Method::Adaptive,
            OutputMethod::Text => Method::Text,
            OutputMethod::Html => Method::Html,
            OutputMethod::Xhtml => Method::Xhtml,
        };
    }
    for (name, value) in &request.output_parameters {
        if name == "parameter-document" || name == "use-character-maps" {
            return Err(not_implemented(&format!(
                "the serialization parameter {name} in a request"
            )));
        }
        match name.strip_prefix(extension_prefix.as_str()) {
            Some(local) => params.set_extension(local, value),
            None => params.set(name, value, &resolve),
        }
        .map_err(serialization_error)?;
    }
    Ok(params)
}

fn serialization_error(e: urdr_xml_serialize::XdmError) -> EngineError {
    EngineError::query(crate::W3C_ERRORS, e.code(), e.message(), (0, 0))
}

fn not_implemented(what: &str) -> EngineError {
    EngineError::new(
        ErrorCode::NIMP0001,
        format!("{what} is not implemented in this build yet"),
    )
}

pub(crate) fn cancelled() -> EngineError {
    EngineError::new(ErrorCode::CANC0001, "request cancelled by the client")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use std::time::Duration;

    use super::*;
    use crate::StoreMode;
    use urdr_security::access::AccessControl;
    use urdr_security::scram::ScramCredential;

    const A: &str = urdr_security::users::ADMIN_USER;

    /// Searches a full-text index answers, and their answers: over a
    /// collection, counted and not, and over one document.
    const QUERIES: &[(&str, &str)] = &[
        (
            "string(count(ft:search(collection('d/c')//rec, 'common')))",
            "5",
        ),
        (
            "string(count(ft:search(doc('d/c/3.xml')//rec, 'common')))",
            "1",
        ),
        ("ft:search(collection('d/c')//rec, 'w2') ! string(@n)", "2"),
    ];

    /// Database `d` with five documents in collection `c` and a
    /// full-text index of their `rec` elements.
    fn setup() -> (tempfile::TempDir, Arc<Resources>) {
        let dir = tempfile::tempdir().unwrap();
        let r = Resources::open(
            dir.path(),
            Arc::new(AccessControl::in_memory(
                ScramCredential::new("password", 4096).unwrap(),
            )),
            &crate::OpenOptions::default(),
        )
        .unwrap();
        r.create_database(A, "d").unwrap();
        r.create_collection(A, "d", "c").unwrap();
        r.create_fulltext_index(
            A,
            "d",
            "c",
            "words",
            urdr_fulltext::FullTextDef::elements("rec"),
        )
        .unwrap();
        for n in 0..5 {
            store(&r, &format!("c/{n}.xml"), n);
        }
        (dir, Arc::new(r))
    }

    fn store(r: &Resources, path: &str, n: usize) {
        let xml = format!("<rec n=\"{n}\"><t>w{n} common</t></rec>");
        r.store_document(A, "d", path, StoreMode::Upsert, xml.into(), None)
            .unwrap();
    }

    /// `q`'s plan as a query gets it, with its search answered by the
    /// index, as the index stands now.
    fn plan(r: &Resources, q: &str) -> Op {
        let plan = use_path_index(crate::keys::compile(q).unwrap());
        let plan = r.use_fulltext(A, None, plan, &HashMap::new()).unwrap();
        assert!(!fulltext_scans(&plan).is_empty(), "{q}: the index answers");
        plan
    }

    /// Reads what `plan` needs and evaluates it, as `evaluate_and_save`
    /// does after planning.
    fn answer(r: &Arc<Resources>, q: &str, plan: Op) -> String {
        let request = QueryRequest {
            query: q.to_owned(),
            ..QueryRequest::default()
        };
        let settings = Settings {
            limits: QueryLimits::default(),
            implicit_timezone: 0,
        };
        let cancel = CancelToken::new();
        let ran = evaluate(
            r,
            A,
            &request,
            plan,
            HashMap::new(),
            HashMap::new(),
            settings,
            r.interrupt(None, Some(cancel.flag()), None),
            &cancel,
            false,
            None,
        )
        .unwrap();
        let (items, _) = ran.result.unwrap_or_else(|e| panic!("{q}: {e:?}"));
        items
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => a.as_str().unwrap_or_default().to_owned(),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Plans each query, lets `between` change the database, and then
    /// reads and evaluates them: the answers are the index's.
    fn planned_then(between: impl FnOnce(&Arc<Resources>)) {
        let (_dir, r) = setup();
        let plans: Vec<Op> = QUERIES.iter().map(|(q, _)| plan(&r, q)).collect();
        between(&r);
        for ((q, want), plan) in QUERIES.iter().zip(plans) {
            assert_eq!(answer(&r, q, plan), *want, "{q}");
        }
    }

    // The plan is made in one job of the database's thread and the
    // documents are read in another, so a full-text index the plan chose
    // can stop answering in between. The search then searches the nodes
    // directly, and the read must give it the documents to search: before
    // this was checked, it failed with `FODC0002 "d/c" was not read
    // before the query ran` (production audit S0, about once in 4,000
    // queries while others wrote).

    /// As in the audit: a document stored in batches leaves its
    /// collection's indexes deferred until its entries are added, which
    /// waits while any transaction is open.
    #[test]
    fn a_search_whose_index_a_big_document_defers_reads_the_documents() {
        planned_then(|r| {
            // A document stored in batches, as one over
            // `urdr_catalog::STREAM_MIN_BYTES` is, while a transaction is
            // open, which stays open until the queries ran.
            r.call("d", |ctx| {
                Box::pin(async move {
                    crate::txns::begin(ctx, A, Duration::from_secs(600)).await?;
                    ctx.catalog.set_stream_min_bytes(16);
                    let xml = b"<rec n='9'><t>w9 other words</t></rec>";
                    crate::resources::in_txn(ctx, async |txn| {
                        ctx.catalog
                            .store_xml(txn, "c", "big.xml", xml)
                            .await
                            .map_err(crate::resources::catalog_error)
                    })
                    .await?;
                    Ok(())
                })
            })
            .unwrap();
            let deferred = r
                .call("d", |ctx| {
                    Box::pin(async move {
                        let c = ctx.catalog.collection(&ctx.db.snapshot(), "c").await;
                        Ok(c.unwrap().unwrap().indexes_deferred)
                    })
                })
                .unwrap();
            assert!(deferred, "the big document defers the indexes");
        });
    }

    /// A bulk import's mark defers the indexes too.
    #[test]
    fn a_search_whose_index_a_bulk_import_defers_reads_the_documents() {
        planned_then(|r| assert!(r.defer_value_index(A, "d", "c").unwrap()));
    }

    #[test]
    fn a_search_whose_index_was_dropped_reads_the_documents() {
        planned_then(|r| r.drop_fulltext_index(A, "d", "c", "words").unwrap());
    }

    /// A collection's index holds none of its sub-collections' documents,
    /// which `fn:collection` gives too.
    #[test]
    fn a_search_of_a_collection_that_got_a_sub_collection_reads_the_documents() {
        let (_dir, r) = setup();
        let (q, _) = QUERIES[0];
        let plan = plan(&r, q);
        r.create_collection(A, "d", "c/sub").unwrap();
        store(&r, "c/sub/x.xml", 7);
        assert_eq!(answer(&r, q, plan), "6");
    }
}
