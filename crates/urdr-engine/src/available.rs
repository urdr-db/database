//! The stored documents a query reads: its context document, and those
//! `fn:doc`, `fn:collection` and `fn:uri-collection` name (decisions
//! `collection-uris` and `collection-reads`).
//!
//! So that the evaluator does not wait for storage, everything the query
//! names in a way the host can work out is read before it runs, in one
//! snapshot per database (a document `fn:doc` names by an address the
//! query computes is read when asked for, in the same snapshot:
//! [`crate::late`], decision `late-reads`):
//!
//! 1. The plan is searched for calls of the document functions whose
//!    argument is a literal or an external variable. Their URIs name a
//!    database, then a collection or document path in it:
//!    `collection("dictdb/dict")`, `doc("dictdb/dict/a.xml")`. A
//!    collection includes its sub-collections, those the user may read.
//! 2. Index scans that start at such a call (`collection("db/c")//entry
//!    [@search = "x"]`) are answered from the path and value indexes
//!    across all the collection's documents, and only the documents with
//!    hits are read.
//! 3. A call that is not the start of a scan needs its documents whole:
//!    they are read, as long as all the documents the query needs fit in
//!    its memory limit (`urdr:LIMT0001` before reading otherwise).
//!
//! 4. A document read only for scan hits is read in part (decision
//!    `partial-reads`): each hit's subtree and its ancestors, when
//!    [`stays_inside_hits`] shows the query never looks elsewhere. For
//!    one that changes stored nodes in place ([`changes_nodes_in_place`])
//!    the nodes next to the hits are read too (decision `edit-reads`),
//!    since the new version is built from the tree the query read. The
//!    context document is read in part in the same way when the query
//!    looks at it only through index scans (decision `context-reads`).
//!
//! 5. A scan the query only counts (`count(collection("db/c")//entry)`,
//!    `exists(...)`, `empty(...)`) is counted in the path index, and a
//!    scan it uses only the first nodes of (`(...)[1]`,
//!    `[position() le 10]`, `head(...)`) gets only those hits
//!    ([`crate::counted`]): no document is read for the first, and only
//!    the first documents with hits for the second. Such a scan may
//!    stand under a value condition
//!    (`count(collection("db/c")//entry[@type = "x"])`): the value index
//!    answers when it decides every hit. A collection that is only
//!    counted (`count(collection("db/c"))`) is listed in the catalog, not
//!    read.
//!
//! Documents are read in path order, so nodes of different documents come
//! out in path order too. Each document is read once per query: the same
//! URI gives the same document node, also when it is the context document.
//!
//! The documents of each collection are listed in the catalog once per
//! commit, not once per query: [`Listings`] keeps the lists of the newest
//! snapshot.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use urdr_catalog::{CollectionInfo, DocumentKind};
use urdr_index::{KeyForm, Step};
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_xdm::{AtomicType, AtomicValue, NodeHandle, NodeKey, SentNode, TreeId, TreeSource};
use urdr_xq_exec::{AvailableDocuments, DynamicError, FileEntry, IndexResults, LateItems};
use urdr_xq_plan::{
    Axis, DocumentCall, IndexPath, KeyKind, Op, OpKind, ScanRef, UserFunction, ValueTest, VarName,
    VarSource, any_operator, changes_nodes_in_place, context_scans, context_use, document_calls,
    fulltext_scans, index_scans, operand_fits, range_scans, revalidates, use_range_indexes,
};

use crate::counted::Use;
use crate::error::{EngineError, ErrorCode};
use crate::keys;
use crate::names;

/// A collection or document, named by its database and its path there.
/// A collection path may be empty: the whole database.
pub(crate) type Name = (String, String);

/// Reads a document or collection URI (decision `collection-uris`): the
/// database, then the path in it, separated by `/`, with an optional
/// leading and trailing `/`. `None` if it is not one.
pub(crate) fn parse_uri(uri: &str) -> Option<Name> {
    // A stylesheet's base URI is `urdr:/database/path` (decision
    // `transform-request`), so the URIs its relative references resolve
    // to carry that scheme.
    let uri = uri.strip_prefix(STORED_SCHEME).unwrap_or(uri);
    let trimmed = uri.strip_prefix('/').unwrap_or(uri);
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    let (db, path) = trimmed.split_once('/').unwrap_or((trimmed, ""));
    names::database(db).ok()?;
    if !path.is_empty() {
        names::path("collection", path).ok()?;
    }
    Some((db.to_owned(), path.to_owned()))
}

/// The scheme of the URIs that name stored documents as absolute URIs,
/// such as a stylesheet's base URI `urdr:/database/path`.
pub(crate) const STORED_SCHEME: &str = "urdr:";

/// A document function's literal URI, resolved against the static base
/// URI `base` when there is one and the URI is relative.
fn resolved(uri: &str, base: Option<&str>) -> String {
    base.and_then(|b| urdr_xml_parse::uri::resolve_reference(uri, b))
        .unwrap_or_else(|| uri.to_owned())
}

/// What a query needs from one database.
#[derive(Debug, Default)]
pub(crate) struct Wanted {
    /// The context document's path, if it is in this database.
    pub(crate) context: Option<String>,
    /// Documents `fn:doc` and `fn:doc-available` name.
    pub(crate) docs: BTreeSet<String>,
    /// Collections `fn:collection` needs whole.
    pub(crate) collections: BTreeSet<String>,
    /// Collections `fn:uri-collection` lists.
    pub(crate) listings: BTreeSet<String>,
    /// Index scans over this database's documents.
    pub(crate) scans: Vec<Scan>,
    /// Full-text searches its full-text indexes answer.
    pub(crate) searches: Vec<Search>,
    /// The collections the user may read, from [`crate::resources::Resources::collections`].
    pub(crate) readable: BTreeSet<String>,
    /// Whether documents read only for scan hits may be read in part:
    /// [`stays_inside_hits`] holds for the query.
    pub(crate) partial: bool,
    /// Whether the context document may be read in part, for the hits of
    /// the scans over it: the query looks at it only through those
    /// (decision `context-reads`).
    pub(crate) context_partial: bool,
    /// Whether the query may change nodes in place
    /// ([`changes_nodes_in_place`]), so that a document read in part needs
    /// what is around the hits as well (decision `edit-reads`).
    pub(crate) edits: bool,
    /// Whether the snapshot is kept for documents the query reads late,
    /// because it names some with addresses it computes (decision
    /// `late-reads`).
    pub(crate) pin: bool,
    /// Whether the documents of collections may be read as the query comes
    /// to them ([`crate::pieces`]): the query changes no stored document,
    /// which would need the documents it read when it has ended.
    pub(crate) pieces: bool,
}

/// How many stored bytes of documents a query reads before it runs, when
/// it could read them as it comes to them. A read this small is one or a
/// few jobs of the database's thread and takes little memory, and what it
/// read is at hand without another job to pin the snapshot and let it go.
const PIECES_FROM: u64 = 1 << 20;

/// The most scan hits in one document for which it is read in part
/// (decision `partial-reads`); with more, it is read whole. Reading in
/// part checks each record against each hit, so its cost grows with the
/// hits times the records read: measured on documents of 100 entries,
/// 11 hits read in part about 2.5 times faster than whole, and 100 hits
/// about 3.5 times slower.
const PARTIAL_READ_MAX_HITS: usize = 24;

/// What one hit of a document read in part counts toward the query memory
/// limit: about two records' chunks of the node store (4 KB each, decision
/// `chunk-size`), the hit's own and its ancestors'. Counting the whole
/// document instead made a prefix with hits in most documents of a big
/// collection fail with `urdr:LIMT0001`, although it reads a few
/// kilobytes of each.
const PARTIAL_READ_BYTES_PER_HIT: u64 = 8 * 1024;

/// The stored size from which a context document is read in part for a
/// query that changes nothing (decision `context-reads`). A smaller one is
/// read whole in a few milliseconds and kept for the next query, which
/// often has the same context document.
const CONTEXT_PART_FROM: u64 = 256 * 1024;

/// A label no node has, for a document read for no node at all: only its
/// document node, which is above every label, comes out.
fn nowhere() -> OrdPath {
    OrdPath::from_ordinals(&[i64::MIN + 1])
}

/// The built-in functions that look at nodes outside the subtree of the
/// node they are given (its root, ancestors or the whole document), or
/// that run code the plan does not show.
const LEAVES_SUBTREE: &[&str] = &[
    "root",
    "id",
    "idref",
    "element-with-id",
    "lang",
    "path",
    "innermost",
    "outermost",
    "transform",
    "load-xquery-module",
    "function-lookup",
    "apply",
];

/// Whether a built-in function may look outside the subtree of a node it
/// is given ([`LEAVES_SUBTREE`]). Of Urdr's own: `xpath:evaluate` runs
/// any path; Schematron rules and the paths in validation reports see the
/// whole document; unparsed entities and accumulators belong to it.
fn leaves_subtree(function: &urdr_xq_functions::BuiltinFunction) -> bool {
    use urdr_xq_functions::Namespace;
    match function.namespace {
        Namespace::Fn => LEAVES_SUBTREE.contains(&function.local),
        Namespace::Xpath | Namespace::Validate => true,
        Namespace::Urdr => {
            function.local.contains("accumulator") || function.local.starts_with("unparsed-entity")
        }
        Namespace::Math | Namespace::Map | Namespace::Array | Namespace::Ft | Namespace::File => {
            false
        }
    }
}

/// Whether the query can only ever look at the nodes an index scan finds,
/// their subtrees and their ancestors' names and namespaces, so that a
/// document read only for scan hits may be read in part (decision
/// `partial-reads`). Deliberately strict: every axis step anywhere in the
/// query, the bodies of the functions it declares included, goes down
/// (child, descendant, attribute, self), there is no `/` root expression
/// and no path from the root (`//entry`, also as an index scan) but those
/// asked of the context document, no call of a function that reaches the root, the ancestors or the
/// whole document, no call of a declared function without a body (an
/// external one), and no function item, whose body could do any of that
/// out of sight.
pub(crate) fn stays_inside_hits(plan: &Op) -> bool {
    // `//entry` starts at the root of the document it is asked in, which
    // may be a hit's.
    goes_down(plan) && !context_use(plan).inner_scans
}

/// Whether the query looks at its context document only through index
/// scans, and from the nodes they find goes nowhere else, so that it may
/// be read in part for them (decision `context-reads`). Where such a scan
/// is asked does not matter: the index answers it for this document.
fn scans_its_context(plan: &Op) -> bool {
    goes_down(plan) && !context_use(plan).read
}

/// [`stays_inside_hits`], but for the index scans from a root.
fn goes_down(plan: &Op) -> bool {
    // The bodies of the declared functions are part of the plan, so the
    // check below goes through them too: a call of one stays inside when
    // its body does.
    let declared: &[UserFunction] = match &plan.kind {
        OpKind::Program { functions, .. } => functions,
        _ => &[],
    };
    !any_operator(plan, &|op| match &op.kind {
        OpKind::AxisStep { axis, .. } => !matches!(
            axis,
            Axis::Child
                | Axis::Descendant
                | Axis::Attribute
                | Axis::SelfAxis
                | Axis::DescendantOrSelf
        ),
        OpKind::UserCall { function, .. } => {
            declared.get(*function).is_none_or(|f| f.body.is_none())
        }
        OpKind::Root
        | OpKind::FunctionRef(_)
        | OpKind::InlineFunction(_)
        | OpKind::DynamicCall { .. }
        | OpKind::PartialApply { .. } => true,
        OpKind::Call { function, .. } => leaves_subtree(function),
        _ => false,
    })
}

/// Whether the query may change stored documents (XQuery Update): nodes
/// of them, or whole ones with `fn:put` and the document functions.
fn changes_stored(plan: &Op) -> bool {
    changes_nodes_in_place(plan)
        || any_operator(plan, &|op| {
            matches!(
                op.kind,
                OpKind::Put { .. } | OpKind::DeleteDocument { .. } | OpKind::RenameDocument { .. }
            )
        })
}

/// Which documents a scan reads.
#[derive(Debug, Clone)]
pub(crate) enum Over {
    /// The context document.
    Context,
    /// One document.
    Doc(String),
    /// A collection and its sub-collections.
    Collection(String),
}

/// One index scan to answer.
#[derive(Debug, Clone)]
pub(crate) struct Scan {
    pub(crate) id: usize,
    pub(crate) over: Over,
    /// The path the scan finds.
    pub(crate) steps: Vec<Step>,
    /// The value its nodes must have, if the value index can say.
    pub(crate) value: Option<ValueLookup>,
    /// How many of its hits the query can use, in what order, when it
    /// uses them only through a top-N `order by` ([`crate::topn`]).
    pub(crate) top: Option<crate::topn::TopN>,
    /// How the query uses the scan's nodes, when it only counts them or
    /// uses only the first few ([`crate::counted::scan_uses`]). For a
    /// scan with a value key in the plan (`keyed`), the nodes its
    /// predicate keeps, which only a value lookup that decides every hit
    /// can answer.
    pub(crate) uses: Option<Use>,
    /// Whether the scan has a value key in the plan, also when no lookup
    /// came of it (`value` is `None`): its nodes are then filtered by the
    /// query, and the path index alone cannot stand for them.
    pub(crate) keyed: bool,
}

/// One `ft:search` a full-text index answers (FT-03).
#[derive(Debug, Clone)]
pub(crate) struct Search {
    pub(crate) id: usize,
    /// A collection or one document; never the context document.
    pub(crate) over: Over,
    /// The index's name, in the collection of `over`.
    pub(crate) index: String,
    /// The searched paths.
    pub(crate) paths: Vec<IndexPath>,
    /// The query's text.
    pub(crate) query: String,
    /// How many hits the query uses, if the plan says.
    pub(crate) limit: Option<usize>,
    /// Whether words are searched by lemma (option `lemma`, FT-07).
    pub(crate) lemma: bool,
    /// How many hits pass the filters the query needs, when it uses the
    /// hits only through `(SCAN[P])[position() le N]`
    /// ([`crate::topn::top_searches`]): the engine then reads the best
    /// few hits first (decision `best-hits-first`).
    pub(crate) top: Option<usize>,
    /// Whether the query only counts the hits, or asks whether there are
    /// any ([`crate::topn::counted_searches`]).
    pub(crate) counted: bool,
}

/// How many of the best hits a first try reads for a query that needs
/// `n` of them to pass its filters (decision `best-hits-first`): four
/// times as many, and at least 64. A query whose filters let fewer
/// through runs again with every hit.
pub(crate) fn first_hits(n: usize) -> usize {
    n.saturating_mul(4).max(64)
}

/// A value index lookup for a scan.
#[derive(Debug, Clone)]
pub(crate) struct ValueLookup {
    /// The path of the compared nodes.
    pub(crate) steps: Vec<Step>,
    /// Whether the compared node is a child or attribute of the scanned
    /// node, rather than the node itself.
    pub(crate) up: bool,
    pub(crate) test: ValueTest,
    /// Compare folded values (the fold collation), not exact ones.
    pub(crate) folded: bool,
    pub(crate) value: String,
    /// Whether the value is an `xs:string` or `xs:untypedAtomic`, which a
    /// node's string value is compared with as it stands. An `xs:anyURI`
    /// makes the node's value a URI first, without the white space around
    /// it, so the index finds candidates for it but does not decide them.
    pub(crate) plain: bool,
}

/// The value of a host operand (a literal or an external variable), as a
/// string, if it is a single value that compares as one. An external
/// variable the request leaves out has the value of its default, when
/// that is a literal, as the evaluator gives it.
fn string_value(op: &Op, values: &HashMap<VarName, AtomicValue>) -> Option<String> {
    let v = host_value(op, values)?;
    operand_fits(KeyKind::String, v.type_annotation())
        .then(|| v.as_str().map(str::to_owned))
        .flatten()
}

/// The value of a host operand ([`string_value`]), whatever its type.
fn host_value<'a>(
    op: &'a Op,
    values: &'a HashMap<VarName, AtomicValue>,
) -> Option<&'a AtomicValue> {
    match &op.kind {
        OpKind::Literal(v) => Some(v),
        OpKind::Variable { name, source } => match (values.get(name), source) {
            (Some(v), _) => Some(v),
            (
                None,
                VarSource::External {
                    default: Some(default),
                    ..
                },
            ) if matches!(default.kind, OpKind::Literal(_)) => host_value(default, values),
            _ => None,
        },
        _ => None,
    }
}

/// The URI a document function is called with: `Ok(None)` for no
/// argument, `Err(())` if the host cannot evaluate it.
fn call_uri(
    uri: Option<&Op>,
    values: &HashMap<VarName, AtomicValue>,
) -> Result<Option<String>, ()> {
    match uri {
        None => Ok(None),
        Some(op) => string_value(op, values).map(Some).ok_or(()),
    }
}

/// The database and documents a call of `fn:doc` or `fn:collection` that
/// starts an index scan names, if the host can evaluate its argument.
/// `default` is the default collection.
pub(crate) fn source_over(
    source: &Op,
    default: Option<&Name>,
    values: &HashMap<VarName, AtomicValue>,
    base: Option<&str>,
) -> Option<(String, Over)> {
    let OpKind::Call { function, args } = &source.kind else {
        return None;
    };
    let uri = call_uri(args.first(), values).ok()?;
    let (db, path) = match &uri {
        Some(u) => parse_uri(&resolved(u, base))?,
        None => default?.clone(),
    };
    Some(match function.local {
        "doc" => (db, Over::Doc(path)),
        _ => (db, Over::Collection(path)),
    })
}

/// Everything a query needs, by database.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    pub(crate) databases: BTreeMap<String, Wanted>,
    /// The default collection: the context document's.
    pub(crate) default: Option<Name>,
    /// The static base URI relative document URIs resolve against.
    base: Option<String>,
    /// Whether `fn:doc` or `fn:doc-available` is called with an address
    /// the host cannot work out before the query runs: such documents
    /// are read late (decision `late-reads`).
    pub(crate) computed: bool,
}

impl Plan {
    fn wanted(&mut self, db: &str) -> &mut Wanted {
        self.databases.entry(db.to_owned()).or_default()
    }

    /// Works out what `plan` needs, given the context document and the
    /// values of external variables. With `best_first`, a full-text
    /// search whose query needs only its first few passing hits reads
    /// the best few first (decision `best-hits-first`).
    pub(crate) fn of(
        plan: &Op,
        context: Option<&Name>,
        values: &HashMap<VarName, AtomicValue>,
        best_first: bool,
        base: Option<&str>,
    ) -> Self {
        let mut out = Plan {
            base: base.map(str::to_owned),
            default: context.map(|(db, path)| {
                let coll = path.rsplit_once('/').map_or("", |(c, _)| c);
                (db.clone(), coll.to_owned())
            }),
            ..Plan::default()
        };
        if let Some((db, path)) = context {
            out.wanted(db).context = Some(path.clone());
        }
        for DocumentCall {
            function,
            uri,
            counted,
        } in document_calls(plan)
        {
            let Ok(uri) = call_uri(uri, values) else {
                if function.starts_with("doc") {
                    out.computed = true;
                }
                continue;
            };
            let name = match &uri {
                Some(u) => parse_uri(&resolved(u, base)),
                // `fn:doc(())` is empty; no argument is the default
                // collection.
                None if function.starts_with("doc") => None,
                None => out.default.clone(),
            };
            let Some((db, path)) = name else { continue };
            let w = out.wanted(&db);
            match function {
                "doc" | "doc-available" => {
                    w.docs.insert(path);
                }
                // A collection the query only counts is listed, like
                // one `fn:uri-collection` names, not read: the evaluator
                // asks how many documents it holds
                // ([`Available::collection_count`]) and never for them.
                "collection" if !counted => {
                    w.collections.insert(path);
                }
                _ => {
                    w.listings.insert(path);
                }
            }
        }
        let tops = crate::topn::top_scans(plan);
        let uses = crate::counted::scan_uses(plan);
        for scan in index_scans(plan) {
            out.add_scan(
                &scan,
                values,
                tops.get(&scan.id).cloned(),
                uses.get(&scan.id).copied(),
            );
        }
        let top_searches = if best_first {
            crate::topn::top_searches(plan)
        } else {
            HashMap::new()
        };
        let counted = crate::topn::counted_searches(plan);
        for s in fulltext_scans(plan) {
            let Some((db, over)) = source_over(s.source, out.default.as_ref(), values, base) else {
                continue;
            };
            // A query whose text the host cannot work out (a variable
            // whose default is not a literal) is searched directly by
            // the evaluator, which then needs the documents whole.
            let Some(query) = string_value(s.query, values) else {
                let w = out.wanted(&db);
                match over {
                    Over::Collection(c) => {
                        w.collections.insert(c);
                    }
                    Over::Doc(d) => {
                        w.docs.insert(d);
                    }
                    Over::Context => {}
                }
                continue;
            };
            out.wanted(&db).searches.push(Search {
                id: s.id,
                over,
                index: s.index.to_owned(),
                paths: s.paths.to_vec(),
                query,
                limit: s.limit,
                lemma: s.lemma,
                top: top_searches.get(&s.id).copied(),
                counted: counted.contains(&s.id),
            });
        }
        // A document the query reads late may be one read for scan hits:
        // it is then the same node, so that one is read whole too
        // (decision `late-reads`). So is a document that is validated
        // once it is changed.
        let edits = changes_nodes_in_place(plan);
        let may = !out.computed && !(edits && revalidates(plan));
        let partial = may && stays_inside_hits(plan);
        let context_partial = may && scans_its_context(plan);
        let pieces = !changes_stored(plan);
        for w in out.databases.values_mut() {
            w.partial = partial;
            w.context_partial = context_partial;
            w.edits = edits;
            w.pin = out.computed;
            w.pieces = pieces;
        }
        out
    }

    fn add_scan(
        &mut self,
        scan: &ScanRef<'_>,
        values: &HashMap<VarName, AtomicValue>,
        top: Option<crate::topn::TopN>,
        uses: Option<Use>,
    ) {
        let steps = keys::index_steps(scan.path);
        // A top-N scan's hits are chosen by its order, not its use.
        let uses = uses.filter(|_| top.is_none());
        let keyed = scan.value.is_some();
        let value = scan.value.and_then(|v| {
            let value = string_value(&v.value, values)?;
            // Every string starts with "": the index cannot narrow that.
            if v.test == ValueTest::StartsWith && value.is_empty() {
                return None;
            }
            let mut path = scan.path.clone();
            path.steps.extend(v.step.clone());
            Some(ValueLookup {
                steps: keys::index_steps(&path),
                up: v.step.is_some(),
                test: v.test,
                folded: v.folded,
                value,
                plain: host_value(&v.value, values).is_some_and(|v| {
                    let ty = v.type_annotation();
                    ty.is_subtype_of(AtomicType::String)
                        || ty.is_subtype_of(AtomicType::UntypedAtomic)
                }),
            })
        });
        let (db, over) = match scan.source {
            None => match self.databases.iter().find(|(_, w)| w.context.is_some()) {
                Some((db, _)) => (db.clone(), Over::Context),
                None => return,
            },
            Some(source) => {
                match source_over(source, self.default.as_ref(), values, self.base.as_deref()) {
                    Some(found) => found,
                    None => return,
                }
            }
        };
        // `//*` (or `//@*`) without a value finds every element (or
        // attribute) below: the index cannot narrow that, and listing
        // every node from it is slower than walking the documents, which
        // the scan's fallback does when the scan has no result here.
        // Counting them in the index still beats reading every document.
        let everything = scan
            .path
            .steps
            .last()
            .is_some_and(|s| s.descendant && s.local.is_none() && s.namespace.is_none());
        let counted = !keyed && matches!(uses, Some(Use::Any | Use::Count));
        if everything && value.is_none() && !counted {
            let w = self.wanted(&db);
            match over {
                Over::Collection(c) => {
                    w.collections.insert(c);
                }
                Over::Doc(d) => {
                    w.docs.insert(d);
                }
                Over::Context => {}
            }
            return;
        }
        self.wanted(&db).scans.push(Scan {
            id: scan.id,
            over,
            steps,
            value,
            top,
            uses,
            keyed,
        });
    }
}

/// A scan's hits: each document's path and the labels of its nodes.
pub(crate) type Hits = Vec<(String, Vec<OrdPath>)>;

/// The context document's scan results: its tree, each scan's nodes, and
/// the tree itself.
pub(crate) type ContextScans = (TreeId, HashMap<usize, Vec<NodeKey>>, Arc<dyn TreeSource>);

/// What was read from one database.
#[derive(Debug, Default)]
pub(crate) struct Got {
    /// Every document read, by path: decoded on the caller's thread by
    /// [`Got::decode`].
    pub(crate) docs: BTreeMap<String, Arc<StoredDocument>>,
    /// The paths of the documents to read and the first of their chunks,
    /// as the database's thread fetched them, until [`Got::decode`] makes
    /// `docs` of them.
    pub(crate) fetched: Option<(Vec<String>, crate::doc_reads::Batch)>,
    /// For each path of `fetched`, the version and stored size of a
    /// document that is kept for later requests once it is decoded
    /// (decision `document-cache`): one read whole, outside a
    /// transaction. `None` for the others.
    pub(crate) keep: Vec<Option<(u64, u64)>>,
    /// The documents an earlier request read and kept, by path, as the
    /// cache holds them, and those read around the nodes an update may
    /// change, until [`Got::decode`] puts a tree of each in
    /// `docs`.
    pub(crate) cached: Vec<(String, Arc<StoredDocument>)>,
    /// The documents `fn:doc` asked for: their paths, or why not.
    pub(crate) doc_results: BTreeMap<String, Result<(), DynamicError>>,
    /// The document paths of each collection asked for, or why not.
    pub(crate) collections: BTreeMap<String, Result<Arc<Vec<String>>, DynamicError>>,
    /// The hits of each scan that starts at a document function:
    /// document path and node labels.
    pub(crate) scans: Vec<(usize, Hits)>,
    /// How many nodes each scan the query only counts finds
    /// ([`Use::Count`]; under a value condition, how many it keeps), or
    /// any number above zero for some when it only asks whether there
    /// is any ([`Use::Any`]). Their documents are not read
    /// for them, and they are not among `scans`.
    pub(crate) scan_counts: Vec<(usize, usize)>,
    /// The hits of each path and range scan of the context document.
    pub(crate) context_scans: Vec<(usize, Vec<OrdPath>)>,
    /// The hits of each full-text search.
    pub(crate) searches: Vec<SearchHits>,
    /// The snapshot pinned for documents the query reads late
    /// ([`Wanted::pin`], [`Got::listed`]).
    pub(crate) pin: Option<u64>,
    /// The documents the query reads as it comes to them, in the order
    /// of their paths, with those of `docs`; empty when it reads all of
    /// them before it runs.
    pub(crate) listed: Vec<crate::pieces::Listed>,
    /// The same, once the caller's thread has them ([`Got::in_pieces`]).
    pub(crate) pieces: Option<Arc<crate::pieces::Pieces>>,
    /// The documents of each collection the query asked for, among those:
    /// worked out once, as a loop may ask again in every turn.
    pub(crate) members: std::sync::Mutex<HashMap<String, Arc<crate::pieces::Documents>>>,
    /// The hits of each scan over those documents.
    pub(crate) found: HashMap<usize, Arc<crate::pieces::Found>>,
}

impl Got {
    /// Decodes the documents the database's thread fetched for the query,
    /// and fetches and decodes the rest a batch at a time (decision
    /// `caller-thread-decode`). Runs on the caller's thread; `db` is the
    /// database's name and `worker` its thread. The whole documents read
    /// outside a transaction are kept in `kept` for later requests.
    ///
    /// Each document comes out as a tree of this query's own
    /// ([`StoredDocument::again`]), made in path order, whether it was
    /// read now or kept by an earlier request: so the nodes of different
    /// documents stand in path order, and a kept document is no other
    /// node for the query than one it read.
    ///
    /// # Errors
    /// Storage errors, and a damaged document.
    pub(crate) fn decode(
        &mut self,
        db: &str,
        worker: &crate::worker::Worker,
        kept: &crate::doc_cache::DocCache,
    ) -> Result<(), EngineError> {
        let mut ready: BTreeMap<String, Arc<StoredDocument>> =
            std::mem::take(&mut self.cached).into_iter().collect();
        if let Some((paths, first)) = self.fetched.take() {
            let keep = std::mem::take(&mut self.keep);
            let docs = crate::doc_reads::finish(worker, first)?;
            for (at, (path, doc)) in paths.into_iter().zip(docs).enumerate() {
                let uri = join(db, &path);
                let doc = Arc::new(doc.with_document_uri(uri.as_str()));
                if let Some((version, stored)) = keep.get(at).copied().flatten() {
                    let bytes = crate::doc_cache::estimate(stored, &doc);
                    kept.keep(worker.incarnation, version, &uri, &doc, bytes);
                }
                ready.insert(path, doc);
            }
        }
        for (path, doc) in ready {
            let doc = match &self.pieces {
                Some(pieces) => pieces.adopt(&path, doc.again()),
                None => Arc::new(doc.again()),
            };
            self.docs.insert(path, doc);
        }
        Ok(())
    }

    /// Readies what the query reads as it comes to it ([`Got::listed`]),
    /// before [`Got::decode`]: `under` is the place of the documents the
    /// query reads while it runs, and `memory` its memory limit.
    pub(crate) fn in_pieces(
        &mut self,
        db: &str,
        worker: &Arc<crate::worker::Worker>,
        kept: &Arc<crate::doc_cache::DocCache>,
        (pin, under): (u64, &urdr_xdm::Place),
        memory: Option<usize>,
    ) {
        let listed = std::mem::take(&mut self.listed);
        let pieces = Arc::new(crate::pieces::Pieces::new(
            db,
            Arc::clone(worker),
            pin,
            listed,
            under.clone(),
            Arc::clone(kept),
            memory,
        ));
        self.found = std::mem::take(&mut self.scans)
            .into_iter()
            .map(|(id, hits)| {
                let hits = hits
                    .into_iter()
                    .filter_map(|(path, labels)| Some((pieces.position(&path)?, labels)))
                    .collect();
                let found = crate::pieces::Found::new(Arc::clone(&pieces), hits);
                (id, Arc::new(found))
            })
            .collect();
        self.pieces = Some(pieces);
    }
}

/// The hits of one full-text search, best first: document path, label and
/// score; or why the index refused the query.
#[derive(Debug)]
pub(crate) struct SearchHits {
    pub(crate) id: usize,
    pub(crate) hits: Result<Vec<(String, OrdPath, f64)>, String>,
    /// The searched paths, when only some of the index's units were
    /// searched: hits elsewhere are dropped.
    pub(crate) filter: Option<Vec<IndexPath>>,
    /// How many hits the query uses, when the hits were not cut to it
    /// already.
    pub(crate) limit: Option<usize>,
    /// Whether these are only the best hits, read first: running past
    /// the last means the query needs all of them.
    pub(crate) cut: bool,
    /// Whether the query only counts the hits, which every hit then
    /// passes (no `filter`): their documents are not read.
    pub(crate) counted: bool,
}

/// `FODC0002` with a message.
pub(crate) fn unavailable(message: impl Into<String>) -> DynamicError {
    DynamicError::w3c("FODC0002", message, urdr_xq_plan::Span::default())
}

fn collection_error(db: &str, path: &str) -> DynamicError {
    unavailable(format!(
        "collection {:?} does not exist, or you may not read it",
        join(db, path)
    ))
}

fn doc_error(db: &str, path: &str) -> DynamicError {
    unavailable(format!(
        "document {:?} does not exist, is not XML, or you may not read it",
        join(db, path)
    ))
}

/// A database and a path in it, as a URI.
pub(crate) fn join(db: &str, path: &str) -> String {
    if path.is_empty() {
        format!("/{db}")
    } else {
        format!("/{db}/{path}")
    }
}

/// A hit and its whole value.
type Valued = (urdr_index::ValueHit, String);

/// The first `top.n` hits of a top-N query ([`crate::topn`]) in its
/// order, ties in document order (by document path, then label, the order
/// the evaluator gets them in), kept as the hits are offered: each new hit
/// is compared with the last of those kept, and its value is copied only
/// if it goes in. The order is total, so the hits kept are the same
/// whatever order they come in.
///
/// A hit that cannot be ordered here (not certain, without its whole
/// value, or in a document the read does not know) is kept as well,
/// beside them: the query orders it with the first `top.n` itself. A hit
/// that is neither is behind `top.n` hits that are, so it cannot be among
/// the query's first `top.n`. Neither can a hit whose value the index
/// holds only the start of, once that start sorts after the last of the
/// first `top.n` ([`urdr_collation::FoldedBound::start_sorts_after`]):
/// it is left out, not read.
struct Top<'a> {
    top: &'a crate::topn::TopN,
    collation: urdr_collation::Collation,
    known: &'a Known,
    best: Vec<Valued>,
    /// The hits that cannot be ordered here, with the start of a value
    /// the index holds in part.
    others: Vec<(urdr_index::ValueHit, Option<String>)>,
    /// In an ascending order whose collation has one, the bound that tells
    /// when no hit still to come can go in ([`Top::past`]).
    bound: Option<urdr_collation::FoldedBound>,
}

impl<'a> Top<'a> {
    /// `None` when the query's collation is not one Urdr knows.
    fn new(top: &'a crate::topn::TopN, known: &'a Known) -> Option<Self> {
        let collation = top.collation()?;
        let bound = if top.descending {
            None
        } else {
            collation.folded_bound()
        };
        Some(Self {
            collation,
            top,
            known,
            best: Vec::with_capacity(top.n.saturating_add(1).min(1024)),
            others: Vec::new(),
            bound,
        })
    }

    /// Whether no hit the index files after `key` can go in, except
    /// those that leave `key` after its first `fixed` bytes (the lookup's
    /// folded prefix) for a byte the bound does not order: the first
    /// `top.n` are kept and `key` sorts after the last of them
    /// ([`urdr_collation::FoldedBound::sorts_after`]). Those hits sort
    /// after it too, whatever their accents, case or document.
    fn past(&self, key: &[u8], fixed: usize) -> bool {
        let (Some(bound), Some((_, last))) = (&self.bound, self.best.last()) else {
            return false;
        };
        self.best.len() >= self.top.n
            && std::str::from_utf8(key).is_ok_and(|k| bound.sorts_after(k, fixed, last))
    }

    fn order(
        &self,
        (a, va): (&urdr_index::ValueHit, &str),
        (b, vb): (&urdr_index::ValueHit, &str),
    ) -> std::cmp::Ordering {
        self.top
            .compare(&self.collation, va, vb)
            .then_with(|| {
                self.known
                    .path(a.posting.doc)
                    .cmp(&self.known.path(b.posting.doc))
            })
            .then_with(|| a.posting.label.cmp(&b.posting.label))
    }

    /// Whether a hit can be ordered here: it is certain, with its whole
    /// value, in a known document.
    fn takes(&self, hit: &urdr_index::ValueHit, value: Option<&str>) -> bool {
        hit.certain && value.is_some() && self.known.path(hit.posting.doc).is_some()
    }

    /// Whether a hit whose value starts with `start` sorts after the last
    /// of the first `top.n` kept so far, so after the last of the final
    /// ones too: they only move forward.
    fn behind(&self, start: &str) -> bool {
        let (Some(bound), Some((_, last))) = (&self.bound, self.best.last()) else {
            return false;
        };
        self.best.len() >= self.top.n && bound.start_sorts_after(start, last)
    }

    fn offer(&mut self, hit: urdr_index::ValueHit, value: urdr_index::HitValue<'_>) {
        let whole = value.whole();
        let Some(value) = whole.filter(|_| self.takes(&hit, whole)) else {
            let start = match value {
                urdr_index::HitValue::Start(s) => {
                    if self.behind(s) {
                        return;
                    }
                    Some(s.to_owned())
                }
                _ => None,
            };
            self.others.push((hit, start));
            return;
        };
        let less = std::cmp::Ordering::Less;
        if self.best.len() >= self.top.n
            && self
                .best
                .last()
                .is_none_or(|(l, lv)| self.order((&hit, value), (l, lv)) != less)
        {
            return;
        }
        let at = self
            .best
            .partition_point(|(b, bv)| self.order((b, bv), (&hit, value)) == less);
        self.best.insert(at, (hit, value.to_owned()));
        self.best.truncate(self.top.n);
    }

    /// The first hits, in the query's order, with their values, and the
    /// hits that cannot be ordered here.
    fn finish(self) -> (Vec<Valued>, Vec<urdr_index::ValueHit>) {
        let others = self
            .others
            .iter()
            .filter(|(_, start)| start.as_deref().is_none_or(|s| !self.behind(s)))
            .map(|(h, _)| h.clone())
            .collect();
        (self.best, others)
    }
}

/// The hits a top-N query can use, from all of them: the first `top.n` in
/// the query's order of those [`Top`] can order, and all it cannot.
fn keep_top(
    found: Vec<(urdr_index::ValueHit, Option<String>)>,
    top: &crate::topn::TopN,
    known: &Known,
) -> Vec<(urdr_index::ValueHit, Option<String>)> {
    if found.len() <= top.n {
        return found;
    }
    let Some(mut keep) = Top::new(top, known) else {
        return found;
    };
    // The hits come in the order of their folded values, which is close
    // to the query's order, so taken in that direction (backwards for a
    // descending order) most of them are out after one comparison.
    if top.descending {
        for (h, v) in found.into_iter().rev() {
            keep.offer(h, hit_value(v.as_deref()));
        }
    } else {
        for (h, v) in found {
            keep.offer(h, hit_value(v.as_deref()));
        }
    }
    let (best, others) = keep.finish();
    best.into_iter()
        .map(|(h, v)| (h, Some(v)))
        .chain(others.into_iter().map(|h| (h, None)))
        .collect()
}

/// A whole value, or nothing known of it.
fn hit_value(v: Option<&str>) -> urdr_index::HitValue<'_> {
    v.map_or(urdr_index::HitValue::Unknown, urdr_index::HitValue::Whole)
}

/// Says whether a prefix lookup may stop after the folded key given,
/// whose first bytes (the second argument) every key shares
/// ([`urdr_index::ValueIndex::starts_with_until`]).
type Past<'a> = &'a dyn Fn(&[u8], usize) -> bool;

/// Hands the hits of value lookup `v` to `f`, with what the index holds
/// of their values, borrowed ([`urdr_index::ValueIndex::eq_each`]; only a
/// lookup that can stop gets the start of a cut value).
async fn value_hits(
    catalog: &urdr_catalog::Catalog<urdr_io::PoolFs>,
    snapshot: &urdr_txn::Snapshot,
    paths: &[urdr_index::PathId],
    v: &ValueLookup,
    only: Option<u64>,
    mut f: impl FnMut(urdr_index::ValueHit, urdr_index::HitValue<'_>),
    past: Option<Past<'_>>,
) -> Result<(), EngineError> {
    let form = if v.folded {
        KeyForm::Folded
    } else {
        KeyForm::Exact
    };
    let index = catalog.values();
    match v.test {
        ValueTest::Equal => {
            index
                .eq_each(snapshot, paths, &v.value, form, only, |h, v| {
                    f(h, hit_value(v));
                })
                .await
        }
        ValueTest::StartsWith => match past {
            Some(past) => {
                index
                    .starts_with_until(snapshot, paths, &v.value, form, only, f, past)
                    .await
            }
            None => {
                index
                    .starts_with_each(snapshot, paths, &v.value, form, only, |h, v| {
                        f(h, hit_value(v));
                    })
                    .await
            }
        },
    }
    .map_err(|e| crate::resources::storage_error(format!("value index: {e}")))
}

/// A document of a collection, as the catalog lists it.
#[derive(Debug, Clone, Copy)]
struct Entry {
    id: u64,
    version: u64,
    size: u64,
}

/// The XML documents of a collection and of the sub-collections the
/// query may read (its members), as one snapshot shows them.
#[derive(Debug)]
pub(crate) struct Listing {
    /// Each document's path, `collection/name`, sorted.
    paths: Arc<Vec<String>>,
    /// Each document's ID and size, in the order of `paths`.
    entries: Vec<Entry>,
    /// Where each document ID is in `paths`.
    by_id: HashMap<u64, usize>,
    /// The members that hold any of the documents.
    holding: Vec<String>,
}

impl Listing {
    /// Lists the XML documents of `members`.
    async fn read(
        catalog: &urdr_catalog::Catalog<urdr_io::PoolFs>,
        snapshot: &urdr_txn::Snapshot,
        members: &[String],
    ) -> Result<Self, EngineError> {
        let mut docs: Vec<(String, Entry)> = Vec::new();
        let mut holding = Vec::new();
        for m in members {
            let before = docs.len();
            for d in catalog
                .documents(snapshot, m)
                .await
                .map_err(crate::resources::catalog_error)?
            {
                if d.kind == DocumentKind::Xml {
                    let entry = Entry {
                        id: d.id,
                        version: d.version,
                        size: d.size,
                    };
                    docs.push((format!("{m}/{}", d.name), entry));
                }
            }
            if docs.len() > before {
                holding.push(m.clone());
            }
        }
        docs.sort_by(|a, b| a.0.cmp(&b.0));
        let by_id = docs
            .iter()
            .enumerate()
            .map(|(at, (_, e))| (e.id, at))
            .collect();
        let (paths, entries) = docs.into_iter().unzip();
        Ok(Self {
            paths: Arc::new(paths),
            entries,
            by_id,
            holding,
        })
    }

    fn entry(&self, path: &str) -> Option<Entry> {
        let at = self.paths.binary_search_by(|p| p.as_str().cmp(path)).ok()?;
        self.entries.get(at).copied()
    }

    fn path(&self, id: u64) -> Option<&str> {
        let at = *self.by_id.get(&id)?;
        self.paths.get(at).map(String::as_str)
    }

    /// The ID of the only document, if there is just one.
    fn only(&self) -> Option<u64> {
        match self.entries.as_slice() {
            [e] => Some(e.id),
            _ => None,
        }
    }
}

/// The most documents [`Listings`] keeps, about 30 MB of paths.
const LISTED_DOCS: usize = 1 << 18;

/// The most listings [`Listings`] keeps.
const LISTINGS: usize = 256;

/// The collection listings of one database, kept from query to query
/// until the next commit, so a lookup does not list every document of a
/// big collection each time (thousands of catalog entries).
///
/// A listing is kept with the commit timestamp of the snapshot it was
/// read in. Snapshots with the same timestamp see the same documents: the
/// visible timestamp moves only past commits that are all done, and the
/// catalog's documents change only in commits. Whether a collection's
/// value index may be used can change without a commit (a deferred index
/// is built in place), so that is read with each query.
#[derive(Debug, Default)]
pub(crate) struct Listings {
    /// The commit timestamp of the listings.
    ts: u64,
    /// By the member collections listed, in name order.
    lists: HashMap<Vec<String>, Arc<Listing>>,
    /// How many documents they hold.
    docs: usize,
}

impl Listings {
    /// The listing of `members` read at `ts`, if kept. Listings of another
    /// timestamp are dropped.
    fn get(&mut self, ts: u64, members: &[String]) -> Option<Arc<Listing>> {
        if self.ts != ts {
            self.clear(ts);
        }
        self.lists.get(members).cloned()
    }

    /// Keeps `listing` of `members`, read at `ts`, unless it is too big
    /// to keep. Makes room by dropping all others.
    fn put(&mut self, ts: u64, members: Vec<String>, listing: &Arc<Listing>) {
        let docs = listing.entries.len();
        if docs > LISTED_DOCS {
            return;
        }
        if self.ts != ts || self.docs + docs > LISTED_DOCS || self.lists.len() >= LISTINGS {
            self.clear(ts);
        }
        self.docs += docs;
        self.lists.insert(members, Arc::clone(listing));
    }

    fn clear(&mut self, ts: u64) {
        self.ts = ts;
        self.lists.clear();
        self.docs = 0;
    }
}

/// The documents one read knows, by path and by ID: those of the
/// collections it lists and the single documents it names.
#[derive(Debug, Default)]
struct Known {
    lists: Vec<Arc<Listing>>,
    singles: BTreeMap<String, Entry>,
    single_paths: HashMap<u64, String>,
}

impl Known {
    fn add(&mut self, path: &str, entry: Entry) {
        self.singles.insert(path.to_owned(), entry);
        self.single_paths.insert(entry.id, path.to_owned());
    }

    fn entry(&self, path: &str) -> Option<Entry> {
        self.singles
            .get(path)
            .copied()
            .or_else(|| self.lists.iter().find_map(|l| l.entry(path)))
    }

    fn path(&self, id: u64) -> Option<&str> {
        self.single_paths
            .get(&id)
            .map(String::as_str)
            .or_else(|| self.lists.iter().find_map(|l| l.path(id)))
    }
}

/// The documents an index scan looks at.
enum Scope<'a> {
    /// A collection's, with its sub-collections'.
    Listed(&'a Listing),
    /// One document's: its path and ID.
    One(&'a str, u64),
}

impl Scope<'_> {
    fn contains(&self, id: u64) -> bool {
        match self {
            Self::Listed(l) => l.by_id.contains_key(&id),
            Self::One(_, d) => *d == id,
        }
    }

    /// The only document, if there is just one.
    fn only(&self) -> Option<u64> {
        match self {
            Self::Listed(l) => l.only(),
            Self::One(_, d) => Some(*d),
        }
    }
}

/// Reads what `wanted` asks of database `db`. `memory` is the query's
/// memory limit, which the documents read must fit in. Runs on the
/// database's thread.
///
/// For the context document's database, `plan` is the query's plan and
/// the external variables bound to one atomic value: the plan is rewritten
/// for the context collection's declared range indexes (decision 56), and
/// the range scans looked up, in the same snapshot.
///
/// `kept` holds the documents earlier requests read, and the incarnation
/// of this database: a document it has is not fetched again (decision
/// `document-cache`). It is asked only for what this read found in the
/// catalog, in its own snapshot and among the collections `wanted` says
/// the user may read, and never in an open transaction.
pub(crate) async fn read(
    ctx: &crate::worker::Ctx,
    db: &str,
    wanted: &Wanted,
    memory: Option<usize>,
    plan: Option<(Op, &HashMap<VarName, AtomicValue>)>,
    (scope, user): (crate::txns::Scope, &str),
    kept: (&crate::doc_cache::DocCache, u64),
) -> Result<(Got, Option<Op>), EngineError> {
    use crate::resources::{bound_values, catalog_error, std_bound, storage_error};
    // In an open transaction, its snapshot, which sees its own changes
    // (U-05); listings are then neither kept nor taken, as no other
    // snapshot sees the same documents.
    let snapshot = crate::txns::snapshot(ctx, scope, user)?;
    let shared = scope == crate::txns::Scope::Auto;
    let ts = snapshot.ts();
    let catalog = &ctx.catalog;
    let mut got = Got::default();

    // Collections, with the documents of the ones the query names.
    let all: BTreeMap<String, CollectionInfo> = catalog
        .collections(&snapshot)
        .await
        .map_err(catalog_error)?
        .into_iter()
        .map(|c| (c.name.clone(), c))
        .collect();
    let mut known = Known::default();
    let mut listed: BTreeMap<String, Arc<Listing>> = BTreeMap::new();
    let mut collection_names: BTreeSet<&String> =
        wanted.collections.iter().chain(&wanted.listings).collect();
    for s in &wanted.scans {
        if let Over::Collection(c) = &s.over {
            collection_names.insert(c);
        }
    }
    for s in &wanted.searches {
        if let Over::Collection(c) = &s.over {
            collection_names.insert(c);
        }
    }
    for c in collection_names {
        let sub = format!("{c}/");
        let members: Vec<String> = all
            .keys()
            .filter(|n| {
                (c.is_empty() || *n == c || n.starts_with(&sub)) && wanted.readable.contains(*n)
            })
            .cloned()
            .collect();
        if !c.is_empty() && !members.contains(c) {
            got.collections
                .insert(c.clone(), Err(collection_error(db, c)));
            continue;
        }
        // Kept from an earlier query in a snapshot that sees the same
        // documents, or listed now (no borrow is held while reading).
        let kept = if shared {
            ctx.listings.borrow_mut().get(ts, &members)
        } else {
            None
        };
        let listing = match kept {
            Some(l) => l,
            None => {
                let l = Arc::new(Listing::read(catalog, &snapshot, &members).await?);
                if shared {
                    ctx.listings.borrow_mut().put(ts, members, &l);
                }
                l
            }
        };
        got.collections
            .insert(c.clone(), Ok(Arc::clone(&listing.paths)));
        known.lists.push(Arc::clone(&listing));
        listed.insert(c.clone(), listing);
    }

    // Single documents.
    let single = |path: &str| {
        let (coll, name) = path.rsplit_once('/')?;
        wanted
            .readable
            .contains(coll)
            .then(|| (coll.to_owned(), name.to_owned()))
    };
    let mut doc_paths: BTreeSet<&String> = wanted.docs.iter().collect();
    for s in &wanted.scans {
        if let Over::Doc(d) = &s.over {
            doc_paths.insert(d);
        }
    }
    for s in &wanted.searches {
        if let Over::Doc(d) = &s.over {
            doc_paths.insert(d);
        }
    }
    for path in doc_paths {
        let found = match single(path) {
            Some((coll, name)) => catalog
                .document(&snapshot, &coll, &name)
                .await
                .map_err(catalog_error)?
                .filter(|d| d.kind == DocumentKind::Xml),
            None => None,
        };
        match found {
            Some(d) => {
                known.add(
                    path,
                    Entry {
                        id: d.id,
                        version: d.version,
                        size: d.size,
                    },
                );
                got.doc_results.insert(path.clone(), Ok(()));
            }
            None => {
                got.doc_results
                    .insert(path.clone(), Err(doc_error(db, path)));
            }
        }
    }
    // The context document: an error here fails the query, as before
    // (the caller checked that the user may read it).
    if let Some(path) = &wanted.context {
        let (coll, name) = path
            .rsplit_once('/')
            .ok_or_else(|| crate::resources::not_found("document", path))?;
        let d = catalog
            .document(&snapshot, coll, name)
            .await
            .map_err(catalog_error)?
            .filter(|d| d.kind == DocumentKind::Xml)
            .ok_or_else(|| crate::resources::not_found("document", path))?;
        known.add(
            path,
            Entry {
                id: d.id,
                version: d.version,
                size: d.size,
            },
        );
    }

    // Index scans: which documents and nodes each finds.
    let value_index_current = catalog
        .values()
        .is_current(&snapshot)
        .await
        .map_err(|e| storage_error(format!("value index: {e}")))?;
    let indexed = |c: &str| all.get(c).is_some_and(CollectionInfo::has_value_index);
    for scan in &wanted.scans {
        let one = |path: &String| {
            let (path, entry) = known.singles.get_key_value(path)?;
            Some(Scope::One(path, entry.id))
        };
        let scope = match &scan.over {
            Over::Context => wanted.context.as_ref().and_then(one),
            Over::Doc(d) => one(d),
            Over::Collection(c) => listed.get(c).map(|l| Scope::Listed(l)),
        };
        let Some(scope) = scope else {
            continue;
        };
        // One document: ask the index for it alone.
        let only = scope.only();
        // The value index holds values only of collections that keep it,
        // and not while a bulk import defers it.
        let value_ok = value_index_current
            && match &scope {
                Scope::Listed(l) => l.holding.iter().all(|c| indexed(c)),
                Scope::One(path, _) => path.rsplit_once('/').is_some_and(|(c, _)| indexed(c)),
            };
        let mut hits: BTreeMap<u64, BTreeSet<OrdPath>> = BTreeMap::new();
        match scan.value.as_ref().filter(|_| value_ok) {
            Some(v) => {
                let paths = catalog.paths().match_paths(&v.steps);
                let top = scan.top.as_ref().filter(|_| !v.up);
                // In an ascending order, the first hits are kept as the
                // index hands them over, and only their values copied. The
                // hits come in ascending folded order, close to the
                // query's, so most are out after one comparison. In a
                // descending order most would go in and be pushed out
                // again, so those hits are collected and taken backwards.
                let mut kept = None;
                if let Some(keep) = top
                    .filter(|t| !t.descending)
                    .and_then(|t| Top::new(t, &known))
                {
                    // The index asks, now and then, whether it can stop.
                    let keep = RefCell::new(keep);
                    let past = |key: &[u8], fixed| keep.borrow().past(key, fixed);
                    value_hits(
                        catalog,
                        &snapshot,
                        &paths,
                        v,
                        only,
                        |h, value| {
                            if scope.contains(h.posting.doc) {
                                keep.borrow_mut().offer(h, value);
                            }
                        },
                        Some(&past),
                    )
                    .await?;
                    kept = Some(keep.into_inner().finish());
                }
                let found: Vec<urdr_index::ValueHit> = match kept {
                    // The first hits, and those the query must order
                    // itself (a long value, a wrapper element).
                    Some((best, others)) => {
                        best.into_iter().map(|(h, _)| h).chain(others).collect()
                    }
                    // No top N, or a descending one: every hit.
                    None => {
                        let mut found = Vec::new();
                        value_hits(
                            catalog,
                            &snapshot,
                            &paths,
                            v,
                            only,
                            |h, value| {
                                if scope.contains(h.posting.doc) {
                                    found.push((
                                        h,
                                        value.whole().filter(|_| top.is_some()).map(str::to_owned),
                                    ));
                                }
                            },
                            None,
                        )
                        .await?;
                        match top {
                            Some(top) => keep_top(found, top, &known),
                            None => found,
                        }
                        .into_iter()
                        .map(|(h, _)| h)
                        .collect()
                    }
                };
                // Whether the index decided every hit: they are then
                // exactly the nodes the scan's predicate keeps.
                let decided = v.plain && found.iter().all(|h| h.certain);
                for h in found {
                    let label = if v.up {
                        match h.posting.label.parent() {
                            Some(p) => p,
                            None => continue,
                        }
                    } else {
                        h.posting.label
                    };
                    hits.entry(h.posting.doc).or_default().insert(label);
                }
                // A scan the query never needs every node of
                // ([`crate::counted`]). A hit the index did not decide (a
                // long value, a wrapper element) needs its document, so
                // then every hit is read as before and the query filters
                // them.
                let total: usize = hits.values().map(BTreeSet::len).sum();
                match scan.uses.filter(|_| decided) {
                    Some(Use::Any | Use::Count) => {
                        got.scan_counts.push((scan.id, total));
                        continue;
                    }
                    Some(Use::First(n)) if total > n => {
                        let mut docs: Vec<(&str, u64)> = hits
                            .keys()
                            .filter_map(|doc| Some((known.path(*doc)?, *doc)))
                            .collect();
                        docs.sort_unstable();
                        let mut first = BTreeMap::new();
                        let mut left = n;
                        for (_, doc) in docs {
                            if left == 0 {
                                break;
                            }
                            let Some(labels) = hits.remove(&doc) else {
                                continue;
                            };
                            // In document order.
                            let labels: BTreeSet<OrdPath> = labels.into_iter().take(left).collect();
                            left -= labels.len();
                            first.insert(doc, labels);
                        }
                        hits = first;
                    }
                    Some(Use::First(_)) | None => {}
                }
            }
            None => {
                let path_error = |e| storage_error(format!("path index: {e}"));
                // A scan the query never needs every node of: how many
                // nodes it finds in each document, from the index
                // entries, without their labels.
                let mut counts: HashMap<u64, usize> = HashMap::new();
                let mut total = 0usize;
                // Not a scan the query filters by a value the index
                // could not look up: its predicate keeps fewer nodes.
                let uses = scan.uses.filter(|_| !scan.keyed);
                if let Some(uses) = uses {
                    catalog
                        .paths()
                        .count_each(&snapshot, &scan.steps, only, |doc, n| {
                            if scope.contains(doc) {
                                total = total.saturating_add(n);
                                if matches!(uses, Use::First(_)) {
                                    *counts.entry(doc).or_default() += n;
                                }
                            }
                            // Whether there is any is known at the first.
                            !(uses == Use::Any && total > 0)
                        })
                        .await
                        .map_err(path_error)?;
                }
                match uses {
                    // Only counted: the number is the answer, and no
                    // document is read for it.
                    Some(Use::Any | Use::Count) => {
                        got.scan_counts.push((scan.id, total));
                        continue;
                    }
                    // Only the first `n` nodes are used: the documents
                    // that hold them, the first in path order, the order
                    // the hits come out in.
                    Some(Use::First(n)) if total > n => {
                        let mut docs: Vec<(&str, u64)> = counts
                            .keys()
                            .filter_map(|doc| Some((known.path(*doc)?, *doc)))
                            .collect();
                        docs.sort_unstable();
                        let mut left = n;
                        for (_, doc) in docs {
                            if left == 0 {
                                break;
                            }
                            let found = catalog
                                .paths()
                                .find(&snapshot, &scan.steps, Some(doc))
                                .await
                                .map_err(path_error)?;
                            // In document order.
                            let first: BTreeSet<OrdPath> =
                                found.into_iter().take(left).map(|p| p.label).collect();
                            left -= first.len();
                            if !first.is_empty() {
                                hits.insert(doc, first);
                            }
                        }
                    }
                    // Every node, also when the first `n` are all there
                    // are.
                    Some(Use::First(_)) | None => {
                        let found = catalog
                            .paths()
                            .find(&snapshot, &scan.steps, only)
                            .await
                            .map_err(path_error)?;
                        for p in found {
                            if scope.contains(p.doc) {
                                hits.entry(p.doc).or_default().insert(p.label);
                            }
                        }
                    }
                }
            }
        }
        let mut out: Vec<(String, Vec<OrdPath>)> = hits
            .into_iter()
            .filter_map(|(doc, labels)| {
                known
                    .path(doc)
                    .map(|p| (p.to_owned(), labels.into_iter().collect()))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        if matches!(scan.over, Over::Context) {
            let labels = out.into_iter().flat_map(|(_, l)| l).collect();
            got.context_scans.push((scan.id, labels));
        } else {
            got.scans.push((scan.id, out));
        }
    }

    // The searches no index answers now, which search the nodes
    // directly. The plan chose the index in a job of its own
    // ([`crate::resources::Resources::use_fulltext`]), so it may have
    // stopped answering since: a document stored in batches defers the
    // collection's indexes until its entries are added, and an index can
    // be dropped. Their documents are read whole below.
    let mut walked: Vec<&Over> = Vec::new();
    for s in &wanted.searches {
        match search(catalog, &snapshot, s, &known, &wanted.readable).await? {
            Some(mut h) => {
                // Hits that every one passes can be counted without
                // reading their nodes.
                h.counted = s.counted && h.filter.is_none();
                got.searches.push(h);
            }
            None => walked.push(&s.over),
        }
    }

    // Declared range indexes of the context document's collection.
    let mut rewritten = None;
    if let (Some((plan, values)), Some(path)) = (plan, &wanted.context)
        && let (Some((coll, _)), Some(entry)) = (path.rsplit_once('/'), known.entry(path))
    {
        // A bulk import defers the indexes (decision `bulk-import`): the
        // scans walk instead until they are built.
        let deferred = catalog
            .collection(&snapshot, coll)
            .await
            .map_err(catalog_error)?
            .is_none_or(|c| c.indexes_deferred);
        let indexes = if deferred {
            Vec::new()
        } else {
            catalog
                .indexes(&snapshot, coll)
                .await
                .map_err(catalog_error)?
        };
        let specs = keys::specs(&indexes);
        let plan = use_range_indexes(plan, &specs);
        for r in range_scans(&plan) {
            let spec = &specs[r.index];
            // A variable without a usable value leaves the scan to its
            // fallback.
            let (Some(lower), Some(upper)) = (
                bound_values(r.lower, spec, values),
                bound_values(r.upper, spec, values),
            ) else {
                continue;
            };
            let handle = catalog
                .range_handle(&indexes[r.index])
                .map_err(catalog_error)?;
            let hits = match catalog
                .ranges()
                .range(
                    &snapshot,
                    &handle,
                    std_bound(r.lower, &lower),
                    std_bound(r.upper, &upper),
                    Some(entry.id),
                )
                .await
            {
                Ok(hits) => hits,
                // A bound with no key (NaN): walk instead.
                Err(urdr_index::IndexError::Definition(_)) => continue,
                Err(e) => return Err(storage_error(format!("range index: {e}"))),
            };
            got.context_scans
                .push((r.id, hits.into_iter().map(|h| h.posting.label).collect()));
        }
        rewritten = Some(plan);
    }

    // The scans that need the context document, when it can be read in
    // part for them: the index answered each.
    let (kept, incarnation) = kept;
    let in_part = wanted
        .context
        .as_ref()
        .filter(|_| wanted.context_partial)
        .filter(|path| {
            wanted.edits
                || known.entry(path).is_some_and(|e| {
                    // One an earlier request kept costs nothing more.
                    e.size >= CONTEXT_PART_FROM
                        && !(shared && kept.get(incarnation, e.version, &join(db, path)).is_some())
                })
        })
        .zip(rewritten.as_ref())
        .and_then(|(path, plan)| {
            let answered = |id| got.context_scans.iter().any(|(i, _)| *i == id);
            Some((path, context_scans(plan, &answered)?))
        });

    // The documents to read whole: the context document unless its scans
    // say what it is needed for, the ones `fn:doc` names, and whole
    // collections. A document read only for scan hits is read in part
    // when the query stays inside them, or whole otherwise.
    let mut whole: BTreeSet<String> = BTreeSet::new();
    if in_part.is_none() {
        whole.extend(wanted.context.iter().cloned());
    }
    for path in &wanted.docs {
        if got.doc_results.get(path).is_some_and(Result::is_ok) {
            whole.insert(path.clone());
        }
    }
    for c in &wanted.collections {
        if let Some(Ok(paths)) = got.collections.get(c) {
            whole.extend(paths.iter().cloned());
        }
    }
    // A search no index answered walks its documents, as `fn:collection`
    // and `fn:doc` give them (production audit S0).
    for over in walked {
        match over {
            Over::Collection(c) => {
                if let Some(Ok(paths)) = got.collections.get(c) {
                    whole.extend(paths.iter().cloned());
                }
            }
            Over::Doc(d) => {
                if got.doc_results.get(d).is_some_and(Result::is_ok) {
                    whole.insert(d.clone());
                }
            }
            Over::Context => {}
        }
    }
    let mut parts: BTreeMap<String, BTreeSet<OrdPath>> = BTreeMap::new();
    let search_hits = got
        .searches
        .iter()
        .filter(|s| !s.counted)
        .filter_map(|s| s.hits.as_ref().ok())
        .flatten()
        .map(|(path, label, _)| (path, std::slice::from_ref(label)));
    let scan_hits = got
        .scans
        .iter()
        .flat_map(|(_, hits)| hits)
        .map(|(path, labels)| (path, labels.as_slice()));
    // A partial read pays per hit for every record it reads, so with
    // many hits in one document reading it whole is faster. A document
    // moves to `whole` as soon as it has too many hits, so that the set
    // of its hits is never built past the limit only to be dropped.
    for (path, labels) in scan_hits.chain(search_hits) {
        if !wanted.partial {
            whole.insert(path.clone());
            continue;
        }
        if whole.contains(path) {
            continue;
        }
        let set = parts.entry(path.clone()).or_default();
        let many = labels.iter().any(|l| {
            set.insert(l.clone());
            set.len() > PARTIAL_READ_MAX_HITS
        });
        if many {
            parts.remove(path);
            whole.insert(path.clone());
        }
    }
    if let Some((path, scans)) = in_part.filter(|(path, _)| !whole.contains(*path)) {
        let set = parts.entry(path.clone()).or_default();
        let many = got
            .context_scans
            .iter()
            .filter(|(id, _)| scans.contains(id))
            .flat_map(|(_, labels)| labels)
            .any(|l| {
                set.insert(l.clone());
                set.len() > PARTIAL_READ_MAX_HITS
            });
        if many {
            parts.remove(path);
            whole.insert(path.clone());
        } else if set.is_empty() {
            // The query has its context item all the same.
            set.insert(nowhere());
        }
    }
    // A document an update may change is read around its hits, here, or
    // whole when that is no less work (decision `edit-reads`).
    let mut around: BTreeMap<String, Arc<StoredDocument>> = BTreeMap::new();
    if wanted.edits {
        for (path, labels) in &parts {
            // Nothing in it can be changed.
            if labels.contains(&nowhere()) {
                continue;
            }
            let Some(e) = known.entry(path) else {
                continue;
            };
            let labels: Vec<OrdPath> = labels.iter().cloned().collect();
            let read = catalog
                .nodes()
                .read_around(&snapshot, e.id, &labels)
                .await
                .map_err(|e| storage_error(e.to_string()))?;
            match read {
                Some(doc) => {
                    let doc = doc.with_version(e.version);
                    let doc = doc.with_document_uri(join(db, path));
                    around.insert(path.clone(), Arc::new(doc));
                }
                None => {
                    whole.insert(path.clone());
                }
            }
        }
        parts.retain(|path, labels| around.contains_key(path) || labels.contains(&nowhere()));
    }
    let mut needed: BTreeSet<String> = whole.clone();
    needed.extend(parts.keys().cloned());
    // The context document is not counted, as before this read existed
    // (decision 64 counts items, not the trees they live in); documents
    // the functions bring in are, so a query over a big collection that
    // no index narrows fails before it reads gigabytes. A document read in
    // part counts what it reads, not its whole size.
    let size = |p: &String, e: Entry| match parts.get(p) {
        Some(labels) => e
            .size
            .min(PARTIAL_READ_BYTES_PER_HIT.saturating_mul(labels.len() as u64)),
        None => e.size,
    };
    let sum = |paths: &BTreeSet<String>| -> u64 {
        paths
            .iter()
            .filter(|p| wanted.context.as_ref() != Some(*p))
            .filter_map(|p| Some(size(p, known.entry(p)?)))
            .sum()
    };
    let mut total = sum(&needed);
    // The documents the query has to have before it runs: the context
    // document, those `fn:doc` names, and those of full-text hits, which
    // come in the order of their scores. The others can wait until the
    // query comes to them (decision `collection-pieces`), and do when
    // they are more than a little. While a compaction waits for such
    // queries to end, only one that cannot have them all at once is let
    // begin another.
    if wanted.pieces
        && shared
        && (total > PIECES_FROM && !ctx.doc_reads.is_held()
            || memory.is_some_and(|max| total > max as u64))
    {
        let named = wanted
            .docs
            .iter()
            .filter(|d| got.doc_results.get(*d).is_some_and(Result::is_ok));
        let searched = got
            .searches
            .iter()
            .filter(|s| !s.counted)
            .filter_map(|s| s.hits.as_ref().ok())
            .flatten()
            .map(|(path, _, _)| path);
        let first: BTreeSet<String> = wanted
            .context
            .iter()
            .chain(named)
            .chain(searched)
            .filter(|p| needed.contains(*p))
            .cloned()
            .collect();
        if needed.len() > first.len() + 1 {
            got.listed = needed
                .iter()
                .filter_map(|p| {
                    let e = known.entry(p)?;
                    Some(crate::pieces::Listed {
                        path: p.clone(),
                        id: e.id,
                        version: e.version,
                        size: size(p, e),
                        part: parts.get(p).map(|labels| labels.iter().cloned().collect()),
                    })
                })
                .collect();
            total = sum(&first);
            needed = first;
        }
    }
    if let Some(max) = memory
        && total > max as u64
    {
        return Err(EngineError::new(
            ErrorCode::LIMT0001,
            format!(
                "the documents this query reads in database {db:?} take {total} bytes, \
                 over the query memory limit of {max} bytes; narrow the query so that \
                 an index can answer it"
            ),
        ));
    }
    // Only fetched here, as stored: the caller decodes them on its own
    // thread, and asks for the rest in batches when they are many or big
    // (decision `caller-thread-decode`).
    let mut paths = Vec::new();
    let mut wants = Vec::new();
    for path in needed {
        let Some(e) = known.entry(&path) else {
            continue;
        };
        let part = parts.remove(&path);
        // Read already, and like a kept document only given a tree of
        // the query's own.
        if let Some(doc) = around.remove(&path) {
            got.cached.push((path, doc));
            continue;
        }
        // A whole document an earlier request read is not read again. In
        // an open transaction every document is read: the transaction
        // may hold content of its own under a version nobody else sees.
        let keep = shared && part.is_none();
        if keep && let Some(doc) = kept.get(incarnation, e.version, &join(db, &path)) {
            got.cached.push((path, doc));
            continue;
        }
        wants.push(crate::doc_reads::Want {
            id: e.id,
            version: e.version,
            name: path.clone(),
            part: part.map(|labels| labels.into_iter().collect()),
        });
        got.keep.push(keep.then_some((e.version, e.size)));
        paths.push(path);
    }
    let first = crate::doc_reads::start(ctx, snapshot.clone(), scope, wants).await?;
    if (wanted.pin || !got.listed.is_empty()) && shared {
        let purpose = if wanted.pin {
            crate::late::PinFor::Late
        } else {
            crate::late::PinFor::Pieces
        };
        got.pin = Some(ctx.pins.open(snapshot, purpose));
    }
    got.fetched = Some((paths, first));
    Ok((got, rewritten))
}

/// The collection whose full-text indexes a search over `over` uses: the
/// collection itself, which must have no sub-collection the user may read
/// (each has indexes of its own), or a document's collection.
pub(crate) fn search_collection(over: &Over, readable: &BTreeSet<String>) -> Option<String> {
    let coll = match over {
        Over::Collection(c) => c.clone(),
        Over::Doc(d) => d.rsplit_once('/')?.0.to_owned(),
        Over::Context => return None,
    };
    if coll.is_empty() || !readable.contains(&coll) {
        return None;
    }
    if matches!(over, Over::Collection(_))
        && readable.iter().any(|n| n.starts_with(&format!("{coll}/")))
    {
        return None;
    }
    Some(coll)
}

/// Which index of `indexes` answers a search of `paths`: one whose units
/// include them all, preferring one whose units are exactly them.
pub(crate) fn choose_index<'i>(
    indexes: &'i [urdr_catalog::FullTextInfo],
    paths: &[IndexPath],
) -> Option<&'i urdr_catalog::FullTextInfo> {
    let steps: Vec<Vec<Step>> = paths.iter().map(keys::index_steps).collect();
    let covers = |i: &&urdr_catalog::FullTextInfo| steps.iter().all(|s| i.def.units.contains(s));
    let exact = |i: &&urdr_catalog::FullTextInfo| i.def.units.iter().all(|u| steps.contains(u));
    let mut fitting: Vec<&urdr_catalog::FullTextInfo> = indexes.iter().filter(covers).collect();
    fitting.sort_by_key(|i| (!exact(i), i.name.clone()));
    fitting.into_iter().next()
}

/// Answers one full-text search from its index, or `None` when no index
/// answers it in `snapshot`, so the query searches the nodes directly.
///
/// The plan chose the index in another snapshot
/// ([`crate::resources::Resources::use_fulltext`]), so everything it
/// checked there is checked again here: that the index still answers
/// (not deferred, not dropped, its units unchanged), and that a searched
/// collection still has no sub-collection the user may read, which its
/// index would not hold (`readable`, as [`search_collection`] asks).
async fn search(
    catalog: &urdr_catalog::Catalog<urdr_io::PoolFs>,
    snapshot: &urdr_txn::Snapshot,
    s: &Search,
    known: &Known,
    readable: &BTreeSet<String>,
) -> Result<Option<SearchHits>, EngineError> {
    use crate::resources::{catalog_error, storage_error};
    let Some(coll) = search_collection(&s.over, readable) else {
        return Ok(None);
    };
    // A bulk import defers the index (decision `bulk-import`): the search
    // reads the text instead until it is built.
    if catalog
        .collection(snapshot, &coll)
        .await
        .map_err(catalog_error)?
        .is_none_or(|c| c.indexes_deferred)
    {
        return Ok(None);
    }
    let Some(info) = catalog
        .fulltext_index(snapshot, &coll, &s.index)
        .await
        .map_err(catalog_error)?
    else {
        return Ok(None);
    };
    let steps: Vec<Vec<Step>> = s.paths.iter().map(keys::index_steps).collect();
    if !steps.iter().all(|p| info.def.units.contains(p)) {
        return Ok(None);
    }
    let all_units = info.def.units.iter().all(|u| steps.contains(u));
    let filter = (!all_units).then(|| s.paths.clone());
    let only = match &s.over {
        Over::Doc(d) => match known.entry(d) {
            Some(e) => Some(e.id),
            // No such document: no hits.
            None => {
                return Ok(Some(SearchHits {
                    id: s.id,
                    hits: Ok(Vec::new()),
                    filter,
                    limit: None,
                    cut: false,
                    counted: false,
                }));
            }
        },
        _ => None,
    };
    // An invalid query finds nothing here: the evaluator reads it again
    // and raises its error.
    let Some(query) = urdr_xq_functions::ft::parse_query(&s.query).ok() else {
        return Ok(Some(SearchHits {
            id: s.id,
            hits: Ok(Vec::new()),
            filter,
            limit: None,
            cut: false,
            counted: false,
        }));
    };
    let query = if s.lemma {
        urdr_xq_functions::ft::by_lemma(query)
    } else {
        query
    };
    let handle = catalog.fulltext_handle(&info).map_err(catalog_error)?;
    // How many of the best hits the query can use: those within its limit
    // when no hit is filtered out later, and one more than the first few
    // a top-N query reads first; otherwise all. The index breaks ties in
    // the order below, by document path, so it reads the labels of only
    // those.
    let mut wanted = [
        s.limit.filter(|_| filter.is_none()),
        s.top.map(|t| first_hits(t).saturating_add(1)),
    ]
    .into_iter()
    .flatten()
    .min()
    .filter(|_| only.is_none());
    let mut hits: Vec<(String, OrdPath, f64)> = loop {
        let index = catalog.fulltext();
        let found = match wanted {
            Some(n) => {
                index
                    .search_best_by(snapshot, &handle, &query, n, |doc| known.path(doc))
                    .await
            }
            None => index.search(snapshot, &handle, &query, usize::MAX).await,
        };
        let found = match found {
            Ok(found) => found,
            Err(urdr_index::IndexError::Definition(why)) => {
                return Ok(Some(SearchHits {
                    id: s.id,
                    hits: Err(why),
                    filter,
                    limit: None,
                    cut: false,
                    counted: false,
                }));
            }
            Err(e) => return Err(storage_error(format!("full-text index: {e}"))),
        };
        let total = found.len();
        let hits: Vec<(String, OrdPath, f64)> = found
            .into_iter()
            .filter(|h| only.is_none_or(|d| d == h.doc))
            .filter_map(|h| Some((known.path(h.doc)?.to_owned(), h.label, h.score)))
            .collect();
        // A hit in a document the query does not know is dropped; when
        // only the best were read, later ones may take its place.
        if wanted.is_some() && hits.len() < total {
            wanted = None;
            continue;
        }
        break hits;
    };
    // Ties in document order, as the evaluator gets the documents.
    hits.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    // The limit can cut the hits only when none is filtered out later.
    let limit = match (s.limit, &filter) {
        (Some(n), None) => {
            hits.truncate(n);
            None
        }
        (limit, _) => limit,
    };
    // A query that needs only a few hits to pass its filters gets the
    // best few first (decision `best-hits-first`), so only their
    // documents are read; if it runs past them, it runs again with all.
    let cut = match s.top.map(first_hits) {
        Some(first) if hits.len() > first => {
            hits.truncate(first);
            true
        }
        _ => false,
    };
    Ok(Some(SearchHits {
        id: s.id,
        hits: Ok(hits),
        filter,
        limit,
        cut,
        counted: false,
    }))
}

/// What the query sees: the documents read, by database and path.
#[derive(Debug, Default)]
pub(crate) struct Available {
    pub(crate) default: Option<Name>,
    pub(crate) databases: BTreeMap<String, Got>,
    /// Databases that could not be read, and why.
    pub(crate) failed: BTreeMap<String, DynamicError>,
    /// Files in the folders the server opens to queries, read as the
    /// query names them (`file:` URIs).
    pub(crate) outside: Option<crate::outside::Outside>,
    /// Stored documents the query names with addresses it computes, read
    /// when it asks for them (decision `late-reads`).
    pub(crate) late: Option<crate::late::LateReads>,
    /// The same, for a query that names none so: it only holds the
    /// snapshots of the documents the query reads as it comes to them.
    pub(crate) pinned: Option<crate::late::LateReads>,
}

fn bad_uri(code: &'static str, uri: &str) -> DynamicError {
    DynamicError::w3c(
        code,
        format!("{uri:?} does not name a database, collection or document"),
        urdr_xq_plan::Span::default(),
    )
}

fn not_read(uri: &str) -> DynamicError {
    unavailable(format!(
        "{uri:?} was not read before the query ran: name documents and collections \
         with a string literal or an external variable"
    ))
}

impl Available {
    /// Counts the bytes of the files the query reads against
    /// `interrupt`'s memory limit, with all the query holds.
    pub(crate) fn count_memory_in(&self, interrupt: &urdr_xq_exec::Interrupt) {
        if let Some(outside) = &self.outside {
            outside.count_memory_in(interrupt);
        }
        if let Some(late) = &self.late {
            late.count_memory_in(interrupt);
        }
    }

    /// Puts documents of collections back, and reads them again when they
    /// are looked at, where the query holds more than its memory limit
    /// has room for (decision `documents-put-back`). The caller keeps
    /// this for as long as it has the query's result, and looks at
    /// [`Self::failed`] before it gives any of it away.
    pub(crate) fn put_back_documents(&self, interrupt: &urdr_xq_exec::Interrupt) {
        for pieces in self
            .databases
            .values()
            .filter_map(|got| got.pieces.as_ref())
        {
            pieces.put_back_beyond(interrupt);
        }
    }

    /// Why a document could not be read back, if that happened.
    pub(crate) fn failed(&self) -> Option<&DynamicError> {
        self.databases
            .values()
            .find_map(|got| got.pieces.as_ref()?.failed())
    }

    /// Whether the result of the query, which has ended, may still read
    /// documents, because the query has put some back. Its snapshots are
    /// then kept for as long as the result is read.
    pub(crate) fn read_by_result(&self) -> bool {
        let puts_back = self
            .databases
            .values()
            .filter_map(|got| got.pieces.as_ref())
            .any(|pieces| pieces.puts_back());
        if puts_back {
            for reads in self.late.iter().chain(&self.pinned) {
                reads.only_results();
            }
        }
        puts_back
    }

    fn handle(&self, db: &str, path: &str) -> Option<NodeHandle> {
        let doc = self.databases.get(db)?.docs.get(path)?;
        let root = doc.root();
        let tree: Arc<dyn TreeSource> = Arc::clone(doc) as Arc<dyn TreeSource>;
        Some(NodeHandle::new(tree, root))
    }

    /// The document `path` of database `db`, if the query reads it: one it
    /// has, or one it reads now, as it comes to it.
    fn stored(&self, db: &str, path: &str) -> Option<Result<NodeHandle, DynamicError>> {
        if let Some(node) = self.handle(db, path) {
            return Some(Ok(node));
        }
        let pieces = self.databases.get(db)?.pieces.as_ref()?;
        Some(pieces.root(pieces.position(path)?, std::iter::empty()))
    }

    /// The scans whose hits the query reads as it comes to them.
    pub(crate) fn late_scans(&self) -> HashMap<usize, Arc<crate::pieces::Found>> {
        self.databases
            .values()
            .flat_map(|got| &got.found)
            .map(|(id, found)| (*id, Arc::clone(found)))
            .collect()
    }

    fn collection_paths(&self, uri: Option<&str>) -> Result<(String, &[String]), DynamicError> {
        let (db, path) = match uri {
            Some(u) => parse_uri(u).ok_or_else(|| bad_uri("FODC0004", u))?,
            None => self.default.clone().ok_or_else(|| {
                unavailable("there is no default collection: the query has no context document")
            })?,
        };
        if let Some(e) = self.failed.get(&db) {
            return Err(e.clone());
        }
        let shown = uri.map_or_else(|| join(&db, &path), str::to_owned);
        match self
            .databases
            .get(&db)
            .and_then(|g| g.collections.get(&path))
        {
            Some(Ok(paths)) => Ok((db, paths.as_slice())),
            Some(Err(e)) => Err(e.clone()),
            None => Err(not_read(&shown)),
        }
    }

    /// The full-text search results, by scan.
    pub(crate) fn fulltext_results(&self) -> HashMap<usize, Result<Vec<(SentNode, f64)>, String>> {
        let mut out = HashMap::new();
        for got in self.databases.values() {
            // Their documents were not read: the query gets only a count
            // (`fulltext_counts`).
            for s in got.searches.iter().filter(|s| !s.counted) {
                let hits = match &s.hits {
                    Ok(hits) => hits,
                    Err(why) => {
                        out.insert(s.id, Err(why.clone()));
                        continue;
                    }
                };
                let mut nodes: Vec<(SentNode, f64)> = Vec::with_capacity(hits.len());
                for (path, label, score) in hits {
                    let Some(doc) = got.docs.get(path) else {
                        continue;
                    };
                    let Some(k) = doc.find(label) else { continue };
                    let tree: Arc<dyn TreeSource> = Arc::clone(doc) as Arc<dyn TreeSource>;
                    let n = NodeHandle::new(tree, k);
                    if s.filter
                        .as_ref()
                        .is_some_and(|paths| !paths.iter().any(|p| p.matches(&n)))
                    {
                        continue;
                    }
                    nodes.push((n.to_sent(), *score));
                    if s.limit.is_some_and(|l| nodes.len() >= l) {
                        break;
                    }
                }
                out.insert(s.id, Ok(nodes));
            }
        }
        out
    }

    /// How many hits each full-text scan that the query only counts has
    /// ([`SearchHits::counted`]), or why the index refused the query.
    pub(crate) fn fulltext_counts(&self) -> HashMap<usize, Result<usize, String>> {
        self.databases
            .values()
            .flat_map(|got| &got.searches)
            .filter(|s| s.counted)
            .map(|s| (s.id, s.hits.as_ref().map(Vec::len).map_err(Clone::clone)))
            .collect()
    }

    /// How many nodes each scan the query only counts finds
    /// ([`Got::scan_counts`]).
    pub(crate) fn scan_counts(&self) -> HashMap<usize, usize> {
        let mut out = HashMap::new();
        for (id, n) in self.databases.values().flat_map(|got| &got.scan_counts) {
            *out.entry(*id).or_default() += n;
        }
        out
    }

    /// The full-text scans that got only their best hits, read first.
    pub(crate) fn cut_searches(&self) -> HashSet<usize> {
        self.databases
            .values()
            .flat_map(|got| &got.searches)
            .filter(|s| s.cut)
            .map(|s| s.id)
            .collect()
    }

    /// The index results for the scans of the plan, if any.
    pub(crate) fn scan_results(&self) -> HashMap<usize, Vec<SentNode>> {
        let mut out: HashMap<usize, Vec<SentNode>> = HashMap::new();
        for got in self.databases.values() {
            for (id, hits) in &got.scans {
                let nodes = out.entry(*id).or_default();
                for (path, labels) in hits {
                    let Some(doc) = got.docs.get(path) else {
                        continue;
                    };
                    let tree: Arc<dyn TreeSource> = Arc::clone(doc) as Arc<dyn TreeSource>;
                    nodes.extend(
                        labels
                            .iter()
                            .filter_map(|l| doc.find(l))
                            .map(|k| SentNode::new(Arc::clone(&tree), k)),
                    );
                }
            }
        }
        for nodes in out.values_mut() {
            nodes.sort();
            nodes.dedup();
        }
        out
    }
}

impl AvailableDocuments for Available {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        if let Some(outside) = crate::outside::Outside::for_uri(self.outside.as_ref(), uri)? {
            return outside.doc(uri);
        }
        let (db, path) = parse_uri(uri)
            .filter(|(_, p)| p.contains('/'))
            .ok_or_else(|| bad_uri("FODC0005", uri))?;
        if let Some(e) = self.failed.get(&db) {
            return Err(e.clone());
        }
        let got = self.databases.get(&db);
        match got.and_then(|g| g.doc_results.get(&path)) {
            Some(Err(e)) => return Err(e.clone()),
            Some(Ok(())) => {}
            // Read for another reason (the context document, a scan),
            // or named with an address the query computes.
            None => {
                if let Some(found) = self.stored(&db, &path) {
                    return found;
                }
                return match &self.late {
                    Some(late) => late.doc(&db, &path, uri),
                    None => Err(not_read(uri)),
                };
            }
        }
        self.stored(&db, &path)
            .unwrap_or_else(|| Err(not_read(uri)))
    }

    /// The documents read before the query ran, and those it has read
    /// since (late, or outside the database): each was read as the user
    /// may, and is the node `doc` gives again.
    fn doc_at_hand(&self, uri: &str) -> Option<NodeHandle> {
        if let Some(outside) = crate::outside::Outside::for_uri(self.outside.as_ref(), uri).ok()? {
            return outside.at_hand(uri);
        }
        let (db, path) = parse_uri(uri).filter(|(_, p)| p.contains('/'))?;
        if self.failed.contains_key(&db) {
            return None;
        }
        match self
            .databases
            .get(&db)
            .and_then(|g| g.doc_results.get(&path))
        {
            Some(Err(_)) => None,
            Some(Ok(())) => self.handle(&db, &path),
            None => self
                .handle(&db, &path)
                .or_else(|| {
                    let pieces = self.databases.get(&db)?.pieces.as_ref()?;
                    pieces.at_hand(pieces.position(&path)?)
                })
                .or_else(|| self.late.as_ref()?.at_hand(&db, &path)),
        }
    }

    /// A stored document or a file is read the same, and stands at the
    /// same place among the trees of the query, whichever thread asks
    /// for it first (decision `late-reads`); a document fetched from a
    /// host is asked for in turn.
    fn doc_out_of_turn(&self, uri: &str) -> bool {
        crate::outside::Outside::reads_out_of_turn(uri)
    }

    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        // A folder (decision `folder-collections`): each file is the
        // document `fn:doc` gives for its URI.
        if let Some((outside, uris)) = self.folder(uri)? {
            return uris.iter().map(|u| outside.doc(u)).collect();
        }
        if let Some(late) = self.collection_late(uri) {
            // Everything at once, for a caller that needs it so.
            return (0..late.len())
                .map(|at| Ok(late.read(at, 1)?.into_iter().next()))
                .filter_map(Result::transpose)
                .collect();
        }
        let (db, paths) = self.collection_paths(uri)?;
        paths
            .iter()
            .map(|p| {
                self.handle(&db, p)
                    .ok_or_else(|| not_read(uri.unwrap_or("the default collection")))
            })
            .collect()
    }

    /// The documents of a stored collection the query reads as it comes
    /// to them. A collection that is only counted or listed is not among
    /// those: its documents are not there, and the call fails as before.
    fn collection_late(&self, uri: Option<&str>) -> Option<Arc<dyn LateItems>> {
        if uri.is_some_and(|u| urdr_xq_exec::FolderCollection::parse(u).is_some()) {
            return None;
        }
        let (db, paths) = self.collection_paths(uri).ok()?;
        let got = self.databases.get(&db)?;
        let pieces = got.pieces.as_ref()?;
        let path = match uri {
            Some(u) => parse_uri(u)?.1,
            None => self.default.as_ref()?.1.clone(),
        };
        let mut members = got.members.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(documents) = members.get(&path) {
            return Some(Arc::clone(documents) as Arc<dyn LateItems>);
        }
        let which = paths
            .iter()
            .map(|p| pieces.position(p))
            .collect::<Option<Vec<_>>>()?;
        let documents = Arc::new(crate::pieces::Documents::new(Arc::clone(pieces), which));
        members.insert(path, Arc::clone(&documents));
        Some(documents)
    }

    /// The catalog's list of the collection's documents says how many
    /// there are, whether they were read or only listed.
    ///
    /// The files of a folder are counted by reading them, so a count
    /// fails for a file that is not XML as the collection itself does.
    fn collection_count(&self, uri: Option<&str>) -> Option<Result<usize, DynamicError>> {
        if uri.is_some_and(|u| urdr_xq_exec::FolderCollection::parse(u).is_some()) {
            return None;
        }
        Some(self.collection_paths(uri).map(|(_, paths)| paths.len()))
    }

    fn uri_collection(&self, uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        if let Some((_, uris)) = self.folder(uri)? {
            return Ok(uris);
        }
        let (db, paths) = self.collection_paths(uri)?;
        Ok(paths.iter().map(|p| join(&db, p)).collect())
    }

    fn unparsed_text(&self, uri: &str, encoding: Option<&str>) -> Result<String, DynamicError> {
        match crate::outside::Outside::for_uri(self.outside.as_ref(), uri)? {
            Some(outside) => outside.text(uri, encoding),
            None => Err(crate::outside::no_text(uri)),
        }
    }

    fn resource_bytes(&self, uri: &str) -> Result<Vec<u8>, DynamicError> {
        match crate::outside::Outside::for_uri(self.outside.as_ref(), uri)? {
            Some(outside) => outside.bytes(uri),
            None => Err(crate::outside::no_text(uri)),
        }
    }

    fn file_entry(&self, path: &Path) -> Result<Option<FileEntry>, DynamicError> {
        self.files(path)?.file_entry(path)
    }

    fn file_list(&self, path: &Path) -> Result<Vec<FileEntry>, DynamicError> {
        self.files(path)?.file_list(path)
    }

    fn file_bytes(&self, path: &Path) -> Result<Vec<u8>, DynamicError> {
        self.files(path)?.file_bytes(path)
    }

    fn file_text(
        &self,
        path: &Path,
        encoding: &str,
        fallback: bool,
    ) -> Result<String, DynamicError> {
        self.files(path)?.file_text(path, encoding, fallback)
    }

    fn file_write(
        &self,
        path: &Path,
        data: urdr_xq_exec::FileData<'_>,
        append: bool,
    ) -> Result<(), DynamicError> {
        self.files_to_change(path)?.file_write(path, data, append)
    }

    fn file_create_dir(&self, path: &Path) -> Result<(), DynamicError> {
        self.files_to_change(path)?.file_create_dir(path)
    }

    fn file_delete(&self, path: &Path, recursive: bool) -> Result<(), DynamicError> {
        self.files_to_change(path)?.file_delete(path, recursive)
    }

    fn file_move(&self, from: &Path, to: &Path) -> Result<(), DynamicError> {
        self.files_to_change(from)?.file_move(from, to)
    }
}

impl Available {
    /// The files of the folder that the collection URI `uri` names, with
    /// what reads them; `None` if `uri` is not a `file:` URI, so names a
    /// stored collection (decision `folder-collections`).
    fn folder(
        &self,
        uri: Option<&str>,
    ) -> Result<Option<(&crate::outside::Outside, Vec<String>)>, DynamicError> {
        let Some(uri) = uri else { return Ok(None) };
        let Some(folder) = urdr_xq_exec::FolderCollection::parse(uri) else {
            return Ok(None);
        };
        let folder = folder?;
        let Some(outside) = crate::outside::Outside::for_uri(self.outside.as_ref(), uri)? else {
            return Ok(None);
        };
        let uris = outside.folder_uris(uri, &folder)?;
        Ok(Some((outside, uris)))
    }

    /// [`files`](Self::files) for a function that changes them. After a
    /// document could not be read back the query goes on for a moment with
    /// an empty one in its place; nothing it makes then may replace a file,
    /// which unlike its result cannot be thrown away.
    fn files_to_change(&self, path: &Path) -> Result<&crate::outside::Outside, DynamicError> {
        match self.failed() {
            Some(e) => Err(e.clone()),
            None => self.files(path),
        }
    }

    /// The files and hosts open to the query, for the EXPath File
    /// functions.
    fn files(&self, path: &Path) -> Result<&crate::outside::Outside, DynamicError> {
        self.outside.as_ref().ok_or_else(|| {
            DynamicError::file(
                "io-error",
                format!(
                    "cannot use {}: no files are open to this query",
                    path.display()
                ),
                urdr_xq_plan::Span::default(),
            )
        })
    }
}

/// The error a document function raises for a database the query could
/// not read: `FODC0002` whether it is missing or not readable, so the
/// answer does not reveal database names (as `Session::collections`).
pub(crate) fn database_error(db: &str, e: &EngineError) -> DynamicError {
    unavailable(format!(
        "database {db:?} does not exist, or you may not read it ({})",
        e.code
    ))
}

/// Index results: the context document's scans by tree, and the scans
/// that start at a document function by number. Every thread of the query
/// reads them, so the nodes are kept in the form that crosses threads.
#[derive(Debug)]
pub(crate) struct Prefetched {
    pub(crate) context: Option<ContextScans>,
    pub(crate) sources: HashMap<usize, Vec<SentNode>>,
    /// The scans whose nodes are read as the query comes to them.
    pub(crate) late: HashMap<usize, Arc<crate::pieces::Found>>,
    /// The number of nodes of the scans the query only counts.
    pub(crate) scan_counts: HashMap<usize, usize>,
    pub(crate) fulltext: HashMap<usize, Result<Vec<(SentNode, f64)>, String>>,
    /// The number of hits of the full-text scans the query only counts.
    pub(crate) counts: HashMap<usize, Result<usize, String>>,
    /// The full-text scans that got only their best hits.
    pub(crate) cut: HashSet<usize>,
    /// Whether the query ran past the last hit of one of those: its
    /// result may be short, and it must run again with every hit.
    pub(crate) ran_out: AtomicBool,
}

impl Prefetched {
    /// Whether the query ran past the best hits of a full-text scan that
    /// got only those.
    pub(crate) fn ran_out(&self) -> bool {
        self.ran_out.load(Ordering::Relaxed)
    }
}

impl IndexResults for Prefetched {
    fn scan(
        &self,
        id: usize,
        root: &NodeHandle,
    ) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>> {
        let (tree, results, source) = self.context.as_ref()?;
        if root.tree().tree_id() != *tree {
            return None;
        }
        let keys = results.get(&id)?;
        let source = urdr_xdm::LocalTree::new(Arc::clone(source));
        Some(Box::new(keys.iter().map(move |k| source.node(*k))))
    }

    fn scan_source(&self, id: usize) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>> {
        Some(Box::new(
            self.sources.get(&id)?.iter().map(SentNode::to_local),
        ))
    }

    fn scan_late(&self, id: usize) -> Option<Arc<dyn LateItems>> {
        let found = Arc::clone(self.late.get(&id)?);
        Some(found)
    }

    fn scan_count(&self, id: usize) -> Option<usize> {
        self.scan_counts.get(&id).copied()
    }

    fn fulltext(&self, id: usize) -> Option<Result<Vec<(NodeHandle, f64)>, DynamicError>> {
        Some(match self.fulltext.get(&id)? {
            Ok(hits) => Ok(hits.iter().map(|(n, s)| (n.to_local(), *s)).collect()),
            Err(why) => Err(refused(why)),
        })
    }

    fn fulltext_count(&self, id: usize) -> Option<Result<usize, DynamicError>> {
        Some(self.counts.get(&id)?.clone().map_err(|why| refused(&why)))
    }

    fn fulltext_ran_out(&self, id: usize) {
        if self.cut.contains(&id) {
            self.ran_out.store(true, Ordering::Relaxed);
        }
    }
}

/// The error of a full-text query the index refused.
fn refused(why: &str) -> DynamicError {
    DynamicError::urdr(
        "FTQY0001",
        format!("invalid full-text query: {why}"),
        urdr_xq_plan::Span::default(),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;
    use urdr_index::{Posting, ValueHit};

    type Hit = (ValueHit, Option<String>);

    fn entry(id: u64) -> Entry {
        Entry {
            id,
            version: id,
            size: 1,
        }
    }

    /// A hit whose value the index holds only the start of is left out
    /// once that start sorts after the last of the first N, whether it
    /// comes before or after they are all found; the others are kept for
    /// the query to order.
    #[test]
    fn long_values_whose_start_sorts_last_are_left_out() {
        use urdr_index::HitValue::{Start, Whole};
        let mut known = Known::default();
        known.add("d.xml", entry(1));
        let top = crate::topn::TopN {
            n: 2,
            collation: Some("http://www.w3.org/2013/collation/UCA?lang=cs".to_owned()),
            descending: false,
        };
        let hit = |i: i64| ValueHit {
            posting: Posting {
                doc: 1,
                label: OrdPath::from_ordinals(&[1, 2 * i + 1]),
            },
            certain: true,
        };
        let mut keep = Top::new(&top, &known).unwrap();
        // Before two are kept, nothing is known to sort after them.
        keep.offer(hit(0), Start("čáp\n\t\tdlouhý"));
        keep.offer(hit(1), Whole("cb"));
        keep.offer(hit(2), Whole("ca"));
        // Now `cb` is the last: `č…` sorts after it, `ca …` may not, and
        // a start without white space says nothing.
        keep.offer(hit(3), Start("čtvrť a dál"));
        keep.offer(hit(4), Start("ca dlouhá"));
        keep.offer(hit(5), Start("čtvrťadál"));
        keep.offer(hit(6), Whole("cc"));
        let (best, others) = keep.finish();
        let best: Vec<&str> = best.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(best, ["ca", "cb"]);
        assert_eq!(others, [hit(4), hit(5)]);
    }

    /// Calls of declared functions keep partial reads on when every
    /// declared function's body stays inside the hits too.
    #[test]
    fn declared_functions_stay_inside_when_their_bodies_do() {
        let inside = |q: &str| stays_inside_hits(&crate::keys::compile(q).unwrap());
        let hits = "collection('d/c')//e[@a = 'x']";
        assert!(inside(hits));
        // The phrase lookup's helper, and a recursive function going down.
        assert!(inside(&format!(
            "declare function local:words($s as xs:string?) as xs:string {{ \
             normalize-space(replace($s, '[^\\p{{L}}\\p{{N}}]+', ' ')) }}; \
             {hits}[some $t in text() satisfies local:words($t) = 'x']"
        )));
        assert!(inside(&format!(
            "declare function local:down($n, $k) {{ \
             if ($k = 0) then $n else local:down($n/*, $k - 1) }}; {hits} ! local:down(., 2)"
        )));
        // A body that goes up, sideways or to the root, also through
        // another function, and one that is declared but not called.
        for body in [
            "$n/..",
            "$n/ancestor::*",
            "$n/following-sibling::*",
            "root($n)",
        ] {
            let q = format!("declare function local:f($n) {{ {body} }}; {hits} ! local:f(.)");
            assert!(!inside(&q), "{q}");
        }
        assert!(!inside(&format!(
            "declare function local:f($n) {{ local:other($n) }}; \
             declare function local:other($n) {{ $n/preceding::* }}; {hits} ! local:f(.)"
        )));
        assert!(!inside(&format!(
            "declare function local:up($n) {{ $n/.. }}; {hits}"
        )));
        // A path from the root looks at all of the hit's document, also
        // where the plan makes an index scan of it.
        let plan = |q: &str| urdr_xq_plan::use_path_index(crate::keys::compile(q).unwrap());
        let scanned = |q: &str| stays_inside_hits(&plan(q));
        assert!(scanned(hits));
        // Not the context document, which is another.
        assert!(scanned(&format!("//k/@n, {hits}")));
        for q in [
            format!("{hits}/count(//k)"),
            format!("{hits}[empty(//k[. = 'x'])]"),
            format!("{hits} ! /r/@n"),
            format!("{hits} ! Q{{urn:urdr:xpath}}evaluate('..', map {{ 'context-item': . }})"),
            format!("{hits} ! Q{{urn:urdr:validate}}schematron(., '')"),
            format!("declare function local:f($n) {{ $n/(//k) }}; {hits} ! local:f(.)"),
        ] {
            assert!(!scanned(&q), "{q}");
        }
        // A function item still turns partial reads off.
        assert!(!inside(&format!(
            "declare function local:f($n) {{ $n }}; {hits} ! local:f#1(.)"
        )));
    }

    /// Queries that change stored nodes in place read what is around
    /// those nodes too, since the changed document is built from the tree
    /// the query read; changes to copies need no more than other queries.
    #[test]
    fn updates_in_place_are_told_from_changes_to_copies() {
        let changes = |q: &str| {
            let mut context = urdr_xq_analyze::StaticContext::new(
                urdr_xq_syntax::Language::XQuery,
                urdr_xq_syntax::Version::V3_1,
            );
            context.update = true;
            let module =
                urdr_xq_analyze::analyze_query(q, &context, &urdr_xq_analyze::NoModules).unwrap();
            changes_nodes_in_place(&urdr_xq_plan::lower(&module).unwrap())
        };
        let hits = "doc('d/c/t.xml')//c";
        for q in [
            format!("replace value of node {hits} with 'X'"),
            format!("replace node {hits} with <x/>"),
            format!("insert node <x/> into {hits}"),
            format!("delete node {hits}"),
            format!("rename node {hits} as 'x'"),
            format!("for $c in {hits} return delete node $c"),
            format!("declare updating function local:f($n) {{ delete node $n }}; local:f({hits})"),
        ] {
            assert!(changes(&q), "{q}");
        }
        for q in [
            hits.to_owned(),
            format!("copy $c := {hits} modify delete node $c/y return $c"),
            format!("{hits} transform with {{ delete node y }}"),
            format!("put({hits}, 'd/c/u.xml')"),
        ] {
            assert!(!changes(&q), "{q}");
        }
    }

    /// `keep_top` gives the first `n` of sorting every hit it can order,
    /// whichever order the hits come in: the index's folded order, its
    /// reverse, or none. It gives every hit it cannot order (not certain,
    /// without a value, or in an unknown document) as well.
    #[test]
    fn keep_top_gives_the_first_of_the_whole_order() {
        let words = [
            "cedr", "Cesta", "cesta", "čáp", "čočka", "chata", "cibule", "hrad", "ceník", "Čech",
            "cín", "chléb", "řeka", "reka", "Řím", "rak", "zebra", "žába", "Žába",
        ];
        let paths: Vec<String> = (0..4).map(|i| format!("dict/w{i}.xml")).collect();
        let mut known = Known::default();
        for (p, id) in paths.iter().zip(10u64..) {
            known.add(p, entry(id));
        }
        let collations = [
            None,
            Some("http://www.w3.org/2013/collation/UCA?lang=cs".to_owned()),
            Some("urn:urdr:collation:fold".to_owned()),
        ];
        let mut seed = 7u64;
        let mut next = |m: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(seed >> 33).unwrap() % m
        };
        for round in 0..900 {
            let len = next(60);
            // Every third round, some hits cannot be ordered: not certain,
            // without a value, or in a document the read does not know.
            let odd = round % 9 >= 6;
            let mut found: Vec<Hit> = (0..len)
                .map(|i| {
                    let label = OrdPath::from_ordinals(&[1, 2 * i64::try_from(i).unwrap() + 1]);
                    let mut doc = 10 + u64::try_from(next(4)).unwrap();
                    let mut certain = true;
                    let mut value = Some(words[next(words.len())].to_owned());
                    if odd {
                        match next(12) {
                            0 => certain = false,
                            1 => value = None,
                            2 => doc = 99,
                            _ => {}
                        }
                    }
                    let hit = ValueHit {
                        posting: Posting { doc, label },
                        certain,
                    };
                    (hit, value)
                })
                .collect();
            let folded = |v: &Option<String>| urdr_collation::fold(v.as_deref().unwrap_or(""));
            match round % 3 {
                0 => found.sort_by_key(|(_, v)| folded(v)),
                1 => found.sort_by_key(|(_, v)| std::cmp::Reverse(folded(v))),
                _ => {}
            }
            let top = crate::topn::TopN {
                n: next(15),
                collation: collations[next(collations.len())].clone(),
                descending: next(2) == 1,
            };
            let collation = top.collation().unwrap();
            let mut got = keep_top(found.clone(), &top, &known);
            let mut want = found;
            if want.len() > top.n {
                let orderable =
                    |(h, v): &Hit| h.certain && v.is_some() && known.path(h.posting.doc).is_some();
                let (mut best, others): (Vec<Hit>, Vec<Hit>) =
                    want.into_iter().partition(orderable);
                best.sort_by(|(a, va), (b, vb)| {
                    top.compare(&collation, va.as_deref().unwrap(), vb.as_deref().unwrap())
                        .then_with(|| known.path(a.posting.doc).cmp(&known.path(b.posting.doc)))
                        .then_with(|| a.posting.label.cmp(&b.posting.label))
                });
                best.truncate(top.n);
                // The first hits come in the query's order; the others in
                // any, without their values.
                let mut rest = got.split_off(best.len().min(got.len()));
                rest.sort_by(|(a, _), (b, _)| a.posting.cmp(&b.posting));
                let mut others: Vec<Hit> = others.into_iter().map(|(h, _)| (h, None)).collect();
                others.sort_by(|(a, _), (b, _)| a.posting.cmp(&b.posting));
                got.extend(rest);
                best.extend(others);
                want = best;
            }
            assert_eq!(got, want, "round {round}: {top:?}");
        }
    }
}
