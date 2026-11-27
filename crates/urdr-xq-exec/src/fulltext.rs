//! `ft:search`, `ft:score`, `ft:snippet` (FT-03, decision
//! `fulltext-functions`) and `ft:locate` (FT-05, decision
//! `fulltext-locations`): full-text search over nodes.
//!
//! Each node `ft:search` is given is one *unit*, read as a full-text index
//! reads its units (`urdr_fulltext_core::read_unit`, with the default
//! definition: TEI inline elements join words, the language comes from
//! `xml:lang`) and ranked on its own by BM25 among the nodes given. The
//! query is in the search-box syntax of [`urdr_xq_functions::ft`].
//! `ft:search` remembers each hit's score for `ft:score` for the rest of
//! the query.

use std::collections::HashMap;
use std::sync::OnceLock;

use urdr_fulltext_core::{
    FtQuery, FullTextDef, Language, Location, Locator, TextSearch, UnitText, snippet,
};
use urdr_xdm::{AtomicType, AtomicValue, Item, NodeHandle, Payload, QName, XdmMap};
use urdr_xml_parse::TreeBuilder;
use urdr_xq_plan::Span;

use crate::DynamicError;
use crate::eval::{Cx, R, atomize_all};

/// Bytes of text a snippet holds by default.
const SNIPPET_WIDTH: usize = 160;

/// The analyzers of a search that no index answers: with the built-in
/// lemmas when `lemma` (option `lemma`, FT-07), and `language` for text
/// without `xml:lang` (option `language`).
fn unindexed(lemma: bool, language: Language) -> &'static TextSearch {
    static SEARCHES: [[OnceLock<TextSearch>; 4]; 2] = [
        [const { OnceLock::new() }; 4],
        [const { OnceLock::new() }; 4],
    ];
    let l = Language::ALL
        .iter()
        .position(|&l| l == language)
        .unwrap_or(Language::ALL.len() - 1);
    SEARCHES[usize::from(lemma)][l].get_or_init(|| {
        let mut def = FullTextDef::new(Vec::new());
        def.lemmas = lemma;
        def.language = language;
        TextSearch::new(def)
    })
}

/// Option `language`: the language of text without `xml:lang`, as an
/// `xml:lang` tag (`cs`, `la`, `en`); "other" when absent or unknown.
fn language_option(options: Option<&XdmMap>, span: Span) -> R<Language> {
    let Some(value) = options.and_then(|m| m.get(&AtomicValue::string("language"))) else {
        return Ok(Language::Other);
    };
    let atoms = atomize_all(Box::new(value.iter().cloned().map(Ok)), span)?;
    match atoms.as_slice() {
        [a] if a.type_annotation().is_subtype_of(AtomicType::String)
            || a.type_annotation() == AtomicType::UntypedAtomic =>
        {
            Ok(Language::from_tag(a.as_str().unwrap_or_default()))
        }
        _ => Err(type_error("option 'language' must be one string", span)),
    }
}

/// Option `lemma` (FT-07): whether words and phrases are searched by
/// their lemmas. The query is turned into that search.
fn lemma_option(options: Option<&XdmMap>, q: FtQuery, span: Span) -> R<(bool, FtQuery)> {
    let Some(value) = options.and_then(|m| m.get(&AtomicValue::string("lemma"))) else {
        return Ok((false, q));
    };
    let atoms = atomize_all(Box::new(value.iter().cloned().map(Ok)), span)?;
    match atoms.as_slice() {
        [a] if a.type_annotation().is_subtype_of(AtomicType::Boolean) => match a.payload() {
            Payload::Boolean(true) => Ok((true, urdr_xq_functions::ft::by_lemma(q))),
            _ => Ok((false, q)),
        },
        _ => Err(type_error("option 'lemma' must be one boolean", span)),
    }
}

fn type_error(message: impl Into<String>, span: Span) -> DynamicError {
    DynamicError::w3c("XPTY0004", message, span)
}

/// Runs one of the `ft` functions.
pub(crate) fn call(local: &str, args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    match local {
        "search" => search(args, cx, span),
        "score" => score(&args[0], cx, span),
        "snippet" => snippet_of(args, cx, span),
        "locate" => locate(args, cx, span),
        _ => Err(DynamicError::urdr(
            "NIMP0001",
            format!("ft:{local} is not implemented"),
            span,
        )),
    }
}

/// Reads a full-text query argument.
fn query(arg: &[Item], span: Span) -> R<FtQuery> {
    let atoms = atomize_all(Box::new(arg.iter().cloned().map(Ok)), span)?;
    let text = match atoms.as_slice() {
        [a] if [
            AtomicType::String,
            AtomicType::UntypedAtomic,
            AtomicType::AnyUri,
        ]
        .iter()
        .any(|t| a.type_annotation().is_subtype_of(*t)) =>
        {
            a.as_str().unwrap_or_default().to_owned()
        }
        _ => return Err(type_error("the full-text query must be one string", span)),
    };
    urdr_xq_functions::ft::parse_query(&text).map_err(|why| {
        DynamicError::urdr(
            "FTQY0001",
            format!("invalid full-text query '{text}': {why}"),
            span,
        )
    })
}

fn nodes(arg: &[Item], what: &str, span: Span) -> R<Vec<NodeHandle>> {
    arg.iter()
        .map(|i| match i {
            Item::Node(n) => Ok(n.clone()),
            _ => Err(type_error(format!("{what} must be nodes"), span)),
        })
        .collect()
}

/// The options map argument, if given.
fn options(args: &[Vec<Item>], at: usize, span: Span) -> R<Option<XdmMap>> {
    match args.get(at).map(Vec::as_slice) {
        None => Ok(None),
        Some([Item::Map(m)]) => Ok(Some(m.clone())),
        Some(_) => Err(type_error("the options must be one map", span)),
    }
}

/// A numeric atomic value as a double.
fn as_double(a: &AtomicValue) -> Option<f64> {
    match a.payload() {
        Payload::Double(d) => Some(*d),
        Payload::Float(f) => Some(f64::from(*f)),
        Payload::Integer(i) => i.to_string().parse().ok(),
        Payload::Decimal(d) => d.to_string().parse().ok(),
        _ => None,
    }
}

/// Option `boost` (FT-04, decision `fulltext-boost-facets`): a map from
/// local names of elements or attributes to non-negative factors, which
/// multiply the score of units with that name.
fn boost_option(options: Option<&XdmMap>, span: Span) -> R<Option<HashMap<String, f64>>> {
    let Some(value) = options.and_then(|m| m.get(&AtomicValue::string("boost"))) else {
        return Ok(None);
    };
    let map = match value.iter().collect::<Vec<_>>().as_slice() {
        [Item::Map(m)] => m.clone(),
        _ => return Err(type_error("option 'boost' must be one map", span)),
    };
    let mut out = HashMap::new();
    for (k, v) in map.iter() {
        let name = match k.payload() {
            Payload::String(s) => s.to_string(),
            _ => return Err(type_error("the keys of option 'boost' must be names", span)),
        };
        let atoms = atomize_all(Box::new(v.iter().cloned().map(Ok)), span)?;
        let factor = match atoms.as_slice() {
            [a] => as_double(a).ok_or_else(|| type_error("a boost must be one number", span))?,
            _ => return Err(type_error("a boost must be one number", span)),
        };
        // NaN is not finite, so it is refused too.
        if !factor.is_finite() || factor < 0.0 {
            return Err(DynamicError::w3c(
                "FORG0001",
                format!("the boost of '{name}' must be a number of 0 or more"),
                span,
            ));
        }
        out.insert(name, factor);
    }
    Ok(Some(out))
}

/// Multiplies each hit's score by the boost of its node's local name,
/// then puts the hits best first again, ties in document order.
fn apply_boost<T: Ord>(
    hits: &mut [(T, f64)],
    boost: &HashMap<String, f64>,
    name: impl Fn(&T) -> Option<String>,
) {
    for (n, score) in hits.iter_mut() {
        if let Some(f) = name(n).and_then(|l| boost.get(&l)) {
            *score *= f;
        }
    }
    hits.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
}

fn local_name(n: &NodeHandle) -> Option<String> {
    n.tree().name(n.key()).map(|q| q.local_name().to_owned())
}

/// Option `key` of `options` as a non-negative integer, if present.
fn count_option(options: Option<&XdmMap>, key: &str, span: Span) -> R<Option<usize>> {
    let Some(value) = options.and_then(|m| m.get(&AtomicValue::string(key))) else {
        return Ok(None);
    };
    let atoms = atomize_all(Box::new(value.iter().cloned().map(Ok)), span)?;
    match atoms.as_slice() {
        [a] if a.type_annotation().is_subtype_of(AtomicType::Integer) => match a.payload() {
            Payload::Integer(i) => match i.to_i64() {
                Some(n) if n >= 0 => Ok(Some(usize::try_from(n).unwrap_or(usize::MAX))),
                _ => Err(DynamicError::w3c(
                    "FORG0001",
                    format!("option '{key}' must not be negative"),
                    span,
                )),
            },
            _ => Err(type_error(
                format!("option '{key}' must be an integer"),
                span,
            )),
        },
        _ => Err(type_error(
            format!("option '{key}' must be one integer"),
            span,
        )),
    }
}

fn read(node: &NodeHandle, handle: &TextSearch) -> UnitText {
    handle.read_tree(&**node.tree(), node.key())
}

/// `ft:search($nodes, $query, $options?)`: the nodes matching the query,
/// best first, ties in document order, without duplicates; option `limit`
/// keeps only that many, option `boost` multiplies the scores of units
/// by their name, option `lemma` searches by lemma and option `language`
/// is the language of text without `xml:lang`.
fn search(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let mut units = nodes(&args[0], "the nodes to search", span)?;
    let q = query(&args[1], span)?;
    let options = options(args, 2, span)?;
    let limit = count_option(options.as_ref(), "limit", span)?;
    let (lemma, q) = lemma_option(options.as_ref(), q, span)?;
    units.sort();
    units.dedup();
    let handle = unindexed(lemma, language_option(options.as_ref(), span)?);
    let mut texts = Vec::with_capacity(units.len());
    for n in &units {
        cx.q.ctx.interrupt.check(span)?;
        texts.push(read(n, handle));
    }
    let mut hits = handle.search_units(&texts, &q).map_err(|e| {
        DynamicError::urdr("FTQY0001", format!("invalid full-text query: {e}"), span)
    })?;
    if let Some(boost) = boost_option(options.as_ref(), span)? {
        apply_boost(&mut hits, &boost, |&i| local_name(&units[i]));
    }
    let mut scores = cx.q.scores.lock();
    Ok(hits
        .into_iter()
        .take(limit.unwrap_or(usize::MAX))
        .map(|(i, score)| {
            let n = units[i].clone();
            let best = scores.entry(n.to_sent()).or_insert(score);
            *best = best.max(score);
            Item::Node(n)
        })
        .collect())
}

/// An `ft:search` the host's index answered with `hits`: the query is
/// still read, so an invalid one fails as it would without the index, and
/// the options' `limit` applies. Also whether every hit is kept, so that
/// running past the last one means asking the host for more.
pub(crate) fn indexed(
    hits: R<Vec<(NodeHandle, f64)>>,
    query_op: &urdr_xq_plan::Op,
    options_op: Option<&urdr_xq_plan::Op>,
    cx: &Cx<'_>,
    span: Span,
) -> R<(Vec<Item>, bool)> {
    let (limit, boost) = indexed_options(query_op, options_op, cx, span)?;
    let mut hits = hits?;
    if let Some(boost) = boost {
        // The host gave every hit (the plan passes no limit when the
        // options may boost).
        apply_boost(&mut hits, &boost, local_name);
    }
    let all = limit.is_none_or(|l| hits.len() <= l);
    let mut scores = cx.q.scores.lock();
    let items = hits
        .into_iter()
        .take(limit.unwrap_or(usize::MAX))
        .map(|(n, score)| {
            let best = scores.entry(n.to_sent()).or_insert(score);
            *best = best.max(score);
            Item::Node(n)
        })
        .collect();
    Ok((items, all))
}

/// How many hits an `ft:search` the host's index answered with `hits`
/// hits returns: as [`indexed`], the query is still read and the options'
/// `limit` applies.
pub(crate) fn indexed_count(
    hits: R<usize>,
    query_op: &urdr_xq_plan::Op,
    options_op: Option<&urdr_xq_plan::Op>,
    cx: &Cx<'_>,
    span: Span,
) -> R<usize> {
    let (limit, _) = indexed_options(query_op, options_op, cx, span)?;
    Ok(hits?.min(limit.unwrap_or(usize::MAX)))
}

/// Reads the query and options of an `ft:search` the host's index
/// answered, failing as the search without the index would: the options'
/// `limit` and `boost`.
#[allow(clippy::type_complexity)]
fn indexed_options(
    query_op: &urdr_xq_plan::Op,
    options_op: Option<&urdr_xq_plan::Op>,
    cx: &Cx<'_>,
    span: Span,
) -> R<(Option<usize>, Option<HashMap<String, f64>>)> {
    let q = crate::eval::values(query_op, cx)?;
    query(&q, span)?;
    let mut args = Vec::new();
    if let Some(o) = options_op {
        args.push(crate::eval::values(o, cx)?);
    }
    let options = options(&args, 0, span)?;
    let limit = count_option(options.as_ref(), "limit", span)?;
    // The host searched by lemma when the plan showed the option.
    lemma_option(options.as_ref(), FtQuery::Words(String::new()), span)?;
    // And picked an index of the option's language.
    language_option(options.as_ref(), span)?;
    let boost = boost_option(options.as_ref(), span)?;
    Ok((limit, boost))
}

/// `ft:score($node)`: the best score an `ft:search` of this query gave
/// the node, 0 if none found it; empty for an empty argument.
fn score(arg: &[Item], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let node = match arg {
        [] => return Ok(Vec::new()),
        [Item::Node(n)] => n,
        _ => return Err(type_error("ft:score takes one node", span)),
    };
    let score =
        cx.q.scores
            .lock()
            .get(&node.to_sent())
            .copied()
            .unwrap_or(0.0);
    Ok(vec![Item::Atomic(AtomicValue::double(score))])
}

/// `ft:snippet($node, $query, $options?)`: a `snippet` element with about
/// `width` bytes (option, default 160) of the node's text around its
/// first matching word, each matching word in a `mark` element, and `…`
/// where text was left out. Empty for an empty node argument.
fn snippet_of(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let node = match nodes(&args[0], "the node of a snippet", span)?.as_slice() {
        [] => return Ok(Vec::new()),
        [n] => n.clone(),
        _ => return Err(type_error("ft:snippet takes one node", span)),
    };
    let q = query(&args[1], span)?;
    let options = options(args, 2, span)?;
    let width = count_option(options.as_ref(), "width", span)?.unwrap_or(SNIPPET_WIDTH);
    let (lemma, q) = lemma_option(options.as_ref(), q, span)?;
    let handle = unindexed(lemma, language_option(options.as_ref(), span)?);
    let unit = read(&node, handle);
    let terms = handle.highlight_terms(&q);
    let s = snippet(&unit, &terms, width);
    // Where the first matching word is, as the snippet starts there.
    let location = unit
        .tokens
        .iter()
        .find(|t| terms.matches_token(t))
        .map(|t| Locator::new(&**node.tree(), node.key(), &unit).at(t.start))
        .unwrap_or_default();
    let failed = |e: urdr_xml_parse::XmlError| {
        DynamicError::w3c("FOER0000", format!("cannot build a snippet: {e}"), span)
    };
    let mut tree = TreeBuilder::fragment().with_base_uri(cx.base_uri().map(|b| &**b));
    start(&mut tree, "snippet", &location, None).map_err(failed)?;
    if s.cut_before {
        tree.text("…");
    }
    let mut at = 0;
    for h in &s.highlights {
        tree.text(&s.text[at..h.start]);
        tree.start_element(QName::local("mark"), Vec::new())
            .map_err(failed)?;
        tree.text(&s.text[h.clone()]);
        tree.end().map_err(failed)?;
        at = h.end;
    }
    tree.text(&s.text[at..]);
    if s.cut_after {
        tree.text("…");
    }
    tree.end().map_err(failed)?;
    let tree = tree.finish().map_err(failed)?;
    Ok(vec![Item::Node(tree.root_handle())])
}

/// Starts element `name` with the `page`, `column` and `line` attributes
/// of `at`, those it has, and `word` when given.
fn start(
    tree: &mut TreeBuilder,
    name: &str,
    at: &Location,
    word: Option<u32>,
) -> Result<(), urdr_xml_parse::XmlError> {
    tree.start_element(QName::local(name), Vec::new())?;
    for (name, value) in [
        ("page", &at.page),
        ("column", &at.column),
        ("line", &at.line),
    ] {
        if let Some(v) = value {
            tree.attribute(QName::local(name), v)?;
        }
    }
    if let Some(w) = word {
        tree.attribute(QName::local("word"), &w.to_string())?;
    }
    Ok(())
}

/// `ft:locate($node, $query, $options?)`: a `location` element for each word of the
/// node that matches the query (each word `ft:snippet` would mark), in
/// text order. Each holds the word as written and has the attributes
/// `page`, `column` and `line` it is on, those the text marks, and `word`,
/// its number in the node counting from 1. Empty for an empty node
/// argument.
fn locate(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let node = match nodes(&args[0], "the node to locate words in", span)?.as_slice() {
        [] => return Ok(Vec::new()),
        [n] => n.clone(),
        _ => return Err(type_error("ft:locate takes one node", span)),
    };
    let q = query(&args[1], span)?;
    let options = options(args, 2, span)?;
    let (lemma, q) = lemma_option(options.as_ref(), q, span)?;
    let handle = unindexed(lemma, language_option(options.as_ref(), span)?);
    let unit = read(&node, handle);
    let terms = handle.highlight_terms(&q);
    let locator = Locator::new(&**node.tree(), node.key(), &unit);
    let failed = |e: urdr_xml_parse::XmlError| {
        DynamicError::w3c("FOER0000", format!("cannot build a location: {e}"), span)
    };
    let mut out = Vec::new();
    for t in unit.tokens.iter().filter(|t| terms.matches_token(t)) {
        let mut tree = TreeBuilder::fragment().with_base_uri(cx.base_uri().map(|b| &**b));
        start(
            &mut tree,
            "location",
            &locator.at(t.start),
            Some(t.position + 1),
        )
        .map_err(failed)?;
        tree.text(&unit.text[t.start..t.end]);
        tree.end().map_err(failed)?;
        let tree = tree.finish().map_err(failed)?;
        out.push(Item::Node(tree.root_handle()));
    }
    Ok(out)
}
