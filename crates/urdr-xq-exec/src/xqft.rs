//! `contains text` and full-text scores (XQuery and XPath Full Text 3.0,
//! FT-06).
//!
//! The plan keeps a full-text selection in the syntax tree's shape with
//! its expressions lowered. Here those expressions are evaluated (with
//! the focus of the `contains text` expression), the thesauri and
//! stop-word lists it names are read from the available documents, and
//! the result is matched by `urdr_fulltext_core::xqft` against the text
//! of each item searched.
//!
//! Text is cut into words as `xqft` does. Markup inside running text
//! does not split words or paragraphs: an element whose parent also has
//! text of its own (mixed content, as `<b>p</b>rototypes` in a `<p>`)
//! is read as part of that text. Any other element start or end is a
//! paragraph break, so `<title>Web</title><p>Site</p>` holds two words in
//! two paragraphs. Nodes named by `without content` are left out with
//! their descendants. Comments and processing instructions inside a node
//! are not part of its text.
//!
//! A thesaurus is the document at its URI, in the format of the W3C test
//! suite's `thesaurus.xsd` (`thesaurus/entry/term`, `synonym/term`,
//! `synonym/relationship`, in any namespace); a stop-word list is the
//! text resource at its URI, words separated by white space. Urdr has
//! no default thesaurus and no default stop words.

use std::cell::{Cell, LazyCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_fulltext_core::xqft::{
    AnyAll, Case, Content, Evaluator, Filter, Limits, Meter, Options, OptionsPatch, Range,
    SearchText, Selection, Stopped, Synonym, TextBuilder, Thesaurus, ThesaurusRef, Unit, XqftError,
};
use urdr_xdm::{AtomicType, AtomicValue, Item, NodeHandle, NodeKind, Payload};
use urdr_xq_plan::{Op, OpKind, Span};
use urdr_xq_syntax::ast::{
    FtAnyAll, FtBigUnit, FtCase, FtContent, FtLiteralRange, FtMatchOption, FtPosFilter, FtRange,
    FtSelection, FtSelectionKind, FtStopWordOption, FtStopWords, FtThesaurusOption, FtUnit,
    FtWordsValue,
};

use crate::eval::{Cx, Focus, R, atomize_all, ebv, eval, values};
use crate::{DynamicError, Interrupt, Reservation, StopReason};

/// Thesauri and stop-word lists read so far in a run, by URI.
#[derive(Default)]
pub(crate) struct FtResources {
    thesauri: HashMap<String, Arc<Thesaurus>>,
    stop_words: HashMap<String, Arc<Vec<String>>>,
}

/// The shared cache of a run.
pub(crate) type FtCache = crate::held::Held<FtResources>;

/// The largest weight, in absolute value (`FTDY0016` beyond it).
const MAX_WEIGHT: f64 = 1000.0;

fn type_error(message: impl Into<String>, span: Span) -> DynamicError {
    DynamicError::w3c("XPTY0004", message, span)
}

/// The limits of the running query, which hold while a selection is
/// matched too.
struct QueryLimits<'i> {
    interrupt: &'i Interrupt,
    span: Span,
    /// What the matching holds, once that is worth counting.
    held: RefCell<Option<Reservation>>,
    /// Why the query was stopped.
    stopped: Cell<Option<DynamicError>>,
}

impl<'i> QueryLimits<'i> {
    fn new(interrupt: &'i Interrupt, span: Span) -> Self {
        QueryLimits {
            interrupt,
            span,
            held: RefCell::new(None),
            stopped: Cell::new(None),
        }
    }

    fn noted(&self, r: R<()>) -> Result<(), Stopped> {
        r.map_err(|e| {
            self.stopped.set(Some(e));
            Stopped
        })
    }

    /// The error of the query for one of the matching.
    fn error(&self, e: XqftError) -> DynamicError {
        match e {
            XqftError::Code(code, message) => DynamicError::w3c(code, message, self.span),
            XqftError::TooManyMatches => DynamicError::urdr("LIMT0001", e.to_string(), self.span),
            XqftError::Stopped => self
                .stopped
                .take()
                .unwrap_or_else(|| DynamicError::stopped(StopReason::Cancelled, self.span)),
        }
    }
}

impl Limits for QueryLimits<'_> {
    fn check(&self) -> Result<(), Stopped> {
        self.noted(self.interrupt.look(self.span))
    }

    fn hold(&self, bytes: usize) -> Result<(), Stopped> {
        let mut held = self.held.borrow_mut();
        self.noted(match held.as_mut() {
            Some(held) => held.resize(bytes, self.span),
            None => self
                .interrupt
                .reserve(bytes, self.span)
                .map(|r| *held = Some(r)),
        })
    }
}

/// `expr contains text selection without content ignore`.
pub(crate) fn contains(
    expr: &Op,
    selection: &FtSelection<Op>,
    ignore: Option<&Op>,
    cx: &Cx<'_>,
    span: Span,
) -> R<bool> {
    Ok(contains_score(expr, selection, ignore, cx, span)? > 0.0)
}

/// The score of `contains text`: 0 when it is false, otherwise a value
/// that grows with the number of ways the selection matches, below 1.
fn contains_score(
    expr: &Op,
    selection: &FtSelection<Op>,
    ignore: Option<&Op>,
    cx: &Cx<'_>,
    span: Span,
) -> R<f64> {
    let items = values(expr, cx)?;
    let ignored: HashSet<NodeHandle> = match ignore {
        None => HashSet::new(),
        Some(op) => values(op, cx)?
            .into_iter()
            .map(|i| match i {
                Item::Node(n) => Ok(n),
                _ => Err(type_error(
                    "the expression after 'without content' must give nodes",
                    op.span,
                )),
            })
            .collect::<R<_>>()?,
    };
    let selection = prepare(selection, cx)?;
    let options = Options::default();
    let interrupt = &cx.q.ctx.interrupt;
    let limits = QueryLimits::new(interrupt, span);
    let meter = Meter::new(&limits);
    let mut best = 0usize;
    for item in items {
        interrupt.check(span)?;
        let text = search_text(&item, &ignored, &limits, &meter)?;
        let m = Evaluator::new(&text, &meter)
            .evaluate(&selection, &options, 0)
            .map_err(|e| limits.error(e))?;
        let n = m
            .matches
            .iter()
            .filter(|m| m.iter().all(|s| s.include))
            .count();
        best = best.max(n);
        drop((m, text));
        meter.clear().map_err(|e| limits.error(e))?;
    }
    Ok(match best {
        0 => 0.0,
        n => {
            let n = f64::from(u32::try_from(n).unwrap_or(u32::MAX));
            1.0 - 0.5 / n
        }
    })
}

/// The text of one searched item.
fn search_text(
    item: &Item,
    ignored: &HashSet<NodeHandle>,
    limits: &QueryLimits<'_>,
    meter: &Meter<'_>,
) -> R<SearchText> {
    let mut b = TextBuilder::new(meter);
    let built = match item {
        Item::Node(n) if ignored.contains(n) => Ok(()),
        Item::Node(n) => {
            let in_text =
                n.kind() == NodeKind::Element && n.parent().is_some_and(|p| has_own_text(&p));
            node_text(n, in_text, ignored, meter, &mut b)
        }
        other => {
            let atoms = atomize_all(Box::new(std::iter::once(Ok(other.clone()))), limits.span)?;
            atoms.iter().enumerate().try_for_each(|(i, a)| {
                if i > 0 {
                    b.push_text(" ")?;
                }
                b.push_text(&string_of(a))
            })
        }
    };
    built.and_then(|()| b.finish()).map_err(|e| limits.error(e))
}

fn string_of(a: &AtomicValue) -> String {
    match a.as_str() {
        Some(s) => s.to_owned(),
        None => urdr_xsd_types::cast(a, AtomicType::String, &urdr_xsd_types::NoPrefixes)
            .ok()
            .and_then(|s| s.as_str().map(str::to_owned))
            .unwrap_or_default(),
    }
}

/// Adds the text of `n` to `b`. `in_text`: `n` is an element whose parent
/// has text of its own.
fn node_text(
    n: &NodeHandle,
    in_text: bool,
    ignored: &HashSet<NodeHandle>,
    meter: &Meter<'_>,
    b: &mut TextBuilder<'_>,
) -> Result<(), XqftError> {
    meter.work(1)?;
    match n.kind() {
        NodeKind::Document | NodeKind::Element => {
            let block = n.kind() == NodeKind::Element && !in_text;
            if block {
                b.paragraph_break()?;
            }
            // Looked up once for all children: it reads them all when
            // none is text.
            let own_text = LazyCell::new(|| has_own_text(n));
            for c in n.children() {
                if !ignored.contains(&c) {
                    let in_text = c.kind() == NodeKind::Element && *own_text;
                    node_text(&c, in_text, ignored, meter, b)?;
                }
            }
            if block {
                b.paragraph_break()?;
            }
            Ok(())
        }
        NodeKind::Text | NodeKind::Attribute => b.push_text(&n.string_value()),
        NodeKind::Comment | NodeKind::ProcessingInstruction | NodeKind::Namespace => {
            // As the searched node itself its string value is searched;
            // inside an element it is not part of the text.
            if n.parent().is_none_or(|p| p.kind() != NodeKind::Element) {
                b.push_text(&n.string_value())?;
            }
            Ok(())
        }
    }
}

/// Whether an element has text children other than white space (mixed
/// content).
fn has_own_text(n: &NodeHandle) -> bool {
    n.kind() == NodeKind::Element
        && n.children()
            .any(|c| c.kind() == NodeKind::Text && !c.string_value().trim().is_empty())
}

/// Converts a selection, evaluating its expressions.
fn prepare(s: &FtSelection<Op>, cx: &Cx<'_>) -> R<Selection> {
    let span = s.span;
    Ok(match &s.kind {
        FtSelectionKind::Words {
            value,
            anyall,
            times,
        } => Selection::Words {
            items: match value {
                FtWordsValue::Literal(l) => vec![l.clone()],
                FtWordsValue::Expr(e) => strings(e, cx)?,
            },
            anyall: match anyall {
                FtAnyAll::Any => AnyAll::Any,
                FtAnyAll::AnyWord => AnyAll::AnyWord,
                FtAnyAll::All => AnyAll::All,
                FtAnyAll::AllWords => AnyAll::AllWords,
                FtAnyAll::Phrase => AnyAll::Phrase,
            },
            times: times.as_ref().map(|r| range(r, cx)).transpose()?,
        },
        FtSelectionKind::Or(ops) => {
            Selection::Or(ops.iter().map(|o| prepare(o, cx)).collect::<R<_>>()?)
        }
        FtSelectionKind::And(ops) => {
            Selection::And(ops.iter().map(|o| prepare(o, cx)).collect::<R<_>>()?)
        }
        FtSelectionKind::MildNot(a, b) => {
            Selection::MildNot(Box::new(prepare(a, cx)?), Box::new(prepare(b, cx)?))
        }
        FtSelectionKind::Not(a) => Selection::Not(Box::new(prepare(a, cx)?)),
        FtSelectionKind::WithOptions {
            selection,
            options,
            weight,
        } => {
            if let Some(w) = weight {
                let w = double(w, cx)?;
                if w.is_nan() || w.abs() > MAX_WEIGHT {
                    return Err(DynamicError::w3c(
                        "FTDY0016",
                        format!("the weight {w} is not between -1000 and 1000"),
                        w_span(weight.as_deref(), span),
                    ));
                }
            }
            let inner = prepare(selection, cx)?;
            if options.is_empty() {
                inner
            } else {
                Selection::WithOptions(Box::new(inner), patch(options, cx, span)?)
            }
        }
        FtSelectionKind::Filtered { selection, filters } => {
            let inner = prepare(selection, cx)?;
            let filters = filters
                .iter()
                .map(|f| filter(f, cx))
                .collect::<R<Vec<_>>>()?;
            Selection::Filtered(Box::new(inner), filters)
        }
        FtSelectionKind::Extension { selection, .. } => match selection {
            Some(s) => prepare(s, cx)?,
            None => {
                return Err(DynamicError::w3c(
                    "XQST0079",
                    "an extension selection without a supported pragma needs a selection",
                    span,
                ));
            }
        },
    })
}

fn w_span(op: Option<&Op>, span: Span) -> Span {
    op.map_or(span, |o| o.span)
}

/// The value of an expression as `xs:string*` (function conversion).
fn strings(op: &Op, cx: &Cx<'_>) -> R<Vec<String>> {
    let atoms = atomize_all(eval(op, cx.clone()), op.span)?;
    atoms
        .iter()
        .map(|a| {
            let t = a.type_annotation();
            if t.is_subtype_of(AtomicType::String)
                || t.is_subtype_of(AtomicType::UntypedAtomic)
                || t.is_subtype_of(AtomicType::AnyUri)
            {
                Ok(a.as_str().unwrap_or_default().to_owned())
            } else {
                Err(type_error(
                    format!("the words to search for must be strings, not {}", t.qname()),
                    op.span,
                ))
            }
        })
        .collect()
}

/// One atomic value of an expression, as for an argument of `type`.
fn single(op: &Op, cx: &Cx<'_>, what: &str) -> R<AtomicValue> {
    let atoms = atomize_all(eval(op, cx.clone()), op.span)?;
    match <[AtomicValue; 1]>::try_from(atoms) {
        Ok([a]) => Ok(a),
        Err(_) => Err(type_error(
            format!("{what} must be a single value"),
            op.span,
        )),
    }
}

/// The value of an expression as `xs:integer`.
fn integer(op: &Op, cx: &Cx<'_>) -> R<i64> {
    let a = single(op, cx, "a full-text count")?;
    let t = a.type_annotation();
    let a = if t.is_subtype_of(AtomicType::UntypedAtomic) {
        urdr_xsd_types::cast(&a, AtomicType::Integer, &urdr_xsd_types::NoPrefixes)
            .map_err(|e| crate::eval::xdm_error(&e, op.span))?
    } else if t.is_subtype_of(AtomicType::Integer) {
        a
    } else {
        return Err(type_error(
            format!("a full-text count must be an integer, not {}", t.qname()),
            op.span,
        ));
    };
    match a.payload() {
        Payload::Integer(i) => {
            Ok(i.to_i64()
                .unwrap_or(if i.signum() < 0 { i64::MIN } else { i64::MAX }))
        }
        _ => Err(type_error("a full-text count must be an integer", op.span)),
    }
}

/// The value of an expression as `xs:double`.
fn double(op: &Op, cx: &Cx<'_>) -> R<f64> {
    let a = single(op, cx, "a weight")?;
    let t = a.type_annotation();
    if !(a.is_numeric() || t.is_subtype_of(AtomicType::UntypedAtomic)) {
        return Err(type_error(
            format!("a weight must be a number, not {}", t.qname()),
            op.span,
        ));
    }
    let d = urdr_xsd_types::cast(&a, AtomicType::Double, &urdr_xsd_types::NoPrefixes)
        .map_err(|e| crate::eval::xdm_error(&e, op.span))?;
    match d.payload() {
        Payload::Double(d) => Ok(*d),
        _ => Err(type_error("a weight must be a number", op.span)),
    }
}

fn range(r: &FtRange<Op>, cx: &Cx<'_>) -> R<Range> {
    Ok(match r {
        FtRange::Exactly(e) => Range::Exactly(integer(e, cx)?),
        FtRange::AtLeast(e) => Range::AtLeast(integer(e, cx)?),
        FtRange::AtMost(e) => Range::AtMost(integer(e, cx)?),
        FtRange::FromTo(a, b) => Range::FromTo(integer(a, cx)?, integer(b, cx)?),
    })
}

fn unit(u: FtUnit) -> Unit {
    match u {
        FtUnit::Words => Unit::Words,
        FtUnit::Sentences => Unit::Sentences,
        FtUnit::Paragraphs => Unit::Paragraphs,
    }
}

fn filter(f: &FtPosFilter<Op>, cx: &Cx<'_>) -> R<Filter> {
    Ok(match f {
        FtPosFilter::Ordered => Filter::Ordered,
        FtPosFilter::Window(e, u) => Filter::Window(integer(e, cx)?, unit(*u)),
        FtPosFilter::Distance(r, u) => Filter::Distance(range(r, cx)?, unit(*u)),
        FtPosFilter::Scope(same, big) => Filter::Scope {
            same: *same,
            paragraph: matches!(big, FtBigUnit::Paragraph),
        },
        FtPosFilter::Content(c) => Filter::Content(match c {
            FtContent::AtStart => Content::AtStart,
            FtContent::AtEnd => Content::AtEnd,
            FtContent::EntireContent => Content::EntireContent,
        }),
    })
}

/// The match options written on a selection.
fn patch(options: &[FtMatchOption], cx: &Cx<'_>, span: Span) -> R<OptionsPatch> {
    let mut p = OptionsPatch::default();
    for o in options {
        match o {
            FtMatchOption::Language(l) => p.language = Some(l.clone()),
            FtMatchOption::Wildcards(w) => p.wildcards = Some(*w),
            FtMatchOption::Stemming(s) => p.stemming = Some(*s),
            FtMatchOption::Diacritics(d) => p.diacritics_sensitive = Some(*d),
            FtMatchOption::Case(c) => {
                p.case = Some(match c {
                    FtCase::Insensitive => Case::Insensitive,
                    FtCase::Sensitive => Case::Sensitive,
                    FtCase::Lowercase => Case::Lowercase,
                    FtCase::Uppercase => Case::Uppercase,
                });
            }
            FtMatchOption::Thesaurus(t) => p.thesauri = Some(thesauri(t, cx, span)?),
            FtMatchOption::StopWords(s) => p.stop_words = Some(stop_words(s, cx, span)?),
            // An extension option Urdr does not know is ignored.
            FtMatchOption::Extension { .. } => {}
        }
    }
    Ok(p)
}

fn thesauri(t: &FtThesaurusOption, cx: &Cx<'_>, span: Span) -> R<Option<Arc<Vec<ThesaurusRef>>>> {
    let FtThesaurusOption::Thesauri { ids, .. } = t else {
        return Ok(None);
    };
    // `default` names no thesaurus: Urdr has none.
    let mut refs = Vec::with_capacity(ids.len());
    for id in ids {
        let thesaurus = load_thesaurus(&id.uri, cx, id.span)?;
        let (min_levels, max_levels) = match id.levels {
            None => (0, u64::MAX),
            Some(FtLiteralRange::Exactly(n)) => (n, n),
            Some(FtLiteralRange::AtLeast(n)) => (n, u64::MAX),
            Some(FtLiteralRange::AtMost(n)) => (0, n),
            Some(FtLiteralRange::FromTo(m, n)) => (m, n),
        };
        refs.push(ThesaurusRef {
            thesaurus,
            relationship: id.relationship.clone(),
            min_levels,
            max_levels,
        });
    }
    let _ = span;
    Ok(if refs.is_empty() {
        None
    } else {
        Some(Arc::new(refs))
    })
}

fn load_thesaurus(uri: &str, cx: &Cx<'_>, span: Span) -> R<Arc<Thesaurus>> {
    let cache = &cx.q.ft;
    if let Some(t) = cache.lock().thesauri.get(uri) {
        return Ok(Arc::clone(t));
    }
    let missing = || {
        DynamicError::w3c(
            "FTST0018",
            format!("there is no thesaurus at '{uri}'"),
            span,
        )
    };
    let documents = cx.q.ctx.documents.as_deref().ok_or_else(missing)?;
    let doc = documents.doc(uri).map_err(|_| missing())?;
    let t = Arc::new(read_thesaurus(&doc));
    cache.lock().thesauri.insert(uri.to_owned(), Arc::clone(&t));
    Ok(t)
}

fn child_elements<'n>(n: &'n NodeHandle, local: &'n str) -> impl Iterator<Item = NodeHandle> + 'n {
    n.children().filter(move |c| {
        c.kind() == NodeKind::Element && c.name().is_some_and(|q| q.local_name() == local)
    })
}

/// A thesaurus document: `thesaurus/entry`, each a `term` with
/// `synonym`s, each a `term` with `relationship`s.
fn read_thesaurus(doc: &NodeHandle) -> Thesaurus {
    let mut t = Thesaurus::new();
    let roots: Vec<NodeHandle> = if doc.kind() == NodeKind::Document {
        doc.children()
            .filter(|c| c.kind() == NodeKind::Element)
            .collect()
    } else {
        vec![doc.clone()]
    };
    for root in &roots {
        for entry in child_elements(root, "entry") {
            let Some(term) = child_elements(&entry, "term").next() else {
                continue;
            };
            let synonyms = child_elements(&entry, "synonym")
                .filter_map(|s| {
                    let term = child_elements(&s, "term").next()?.string_value();
                    let relationships = child_elements(&s, "relationship")
                        .map(|r| r.string_value().trim().to_owned())
                        .collect();
                    Some(Synonym {
                        term,
                        relationships,
                    })
                })
                .collect();
            t.add(&term.string_value(), synonyms);
        }
    }
    t
}

fn stop_words(s: &FtStopWordOption, cx: &Cx<'_>, span: Span) -> R<Option<Arc<HashSet<String>>>> {
    let FtStopWordOption::StopWords { base, changes } = s else {
        return Ok(None);
    };
    // `default` (no base) starts from Urdr's default list, which is empty.
    let mut set: HashSet<String> = match base {
        Some(b) => words_of(b, cx, span)?.into_iter().collect(),
        None => HashSet::new(),
    };
    for (union, list) in changes {
        let words = words_of(list, cx, span)?;
        if *union {
            set.extend(words);
        } else {
            for w in words {
                set.remove(&w);
            }
        }
    }
    Ok(Some(Arc::new(set)))
}

/// The words of a stop-word list, case-folded.
fn words_of(s: &FtStopWords, cx: &Cx<'_>, span: Span) -> R<Vec<String>> {
    let raw: Vec<String> = match s {
        FtStopWords::List(l) => l.clone(),
        FtStopWords::At(uri, uri_span) => {
            let _ = span;
            load_stop_words(uri, cx, *uri_span)?.as_ref().clone()
        }
    };
    Ok(raw
        .iter()
        .map(|w| urdr_collation::fold(w.trim()))
        .filter(|w| !w.is_empty())
        .collect())
}

fn load_stop_words(uri: &str, cx: &Cx<'_>, span: Span) -> R<Arc<Vec<String>>> {
    let cache = &cx.q.ft;
    if let Some(t) = cache.lock().stop_words.get(uri) {
        return Ok(Arc::clone(t));
    }
    let missing = || {
        DynamicError::w3c(
            "FTST0008",
            format!("there is no stop-word list at '{uri}'"),
            span,
        )
    };
    let documents = cx.q.ctx.documents.as_deref().ok_or_else(missing)?;
    let text = documents.unparsed_text(uri, None).map_err(|_| missing())?;
    let words = Arc::new(text.split_whitespace().map(str::to_owned).collect());
    cache
        .lock()
        .stop_words
        .insert(uri.to_owned(), Arc::clone(&words));
    Ok(words)
}

/// The score of an expression's value (`let score $s := op`): of a
/// `contains text`, how well it matches; of `and`, `or` and `fn:not`,
/// the scores of their operands combined; of a path or filter, the best
/// score of its items (see [`item_scores`]); of anything else, 1 if its
/// effective boolean value is true and 0 if it is false or the value is
/// empty.
pub(crate) fn score(op: &Op, cx: &Cx<'_>) -> R<f64> {
    match &op.kind {
        OpKind::FtContains {
            expr,
            selection,
            ignore,
        } => contains_score(expr, selection, ignore.as_deref(), cx, op.span),
        OpKind::And(a, b) => Ok(score(a, cx)?.min(score(b, cx)?)),
        OpKind::Or(a, b) => Ok(score(a, cx)?.max(score(b, cx)?)),
        OpKind::Call { function, args }
            if function.namespace == urdr_xq_functions::Namespace::Fn
                && function.local == "not"
                && args.len() == 1 =>
        {
            Ok(1.0 - score(&args[0], cx)?)
        }
        OpKind::Path { .. } | OpKind::Filter { .. } | OpKind::AxisStep { .. } => {
            Ok(item_scores(op, cx)?
                .into_iter()
                .map(|(_, s)| s)
                .fold(0.0, f64::max))
        }
        _ => {
            let v = values(op, cx)?;
            if v.is_empty() {
                return Ok(0.0);
            }
            // A value without an effective boolean value (several
            // atomic values) still counts as found.
            Ok(match ebv(Box::new(v.into_iter().map(Ok)), op.span) {
                Ok(false) => 0.0,
                _ => 1.0,
            })
        }
    }
}

/// The items of `op` with the score of each (`for $x score $s in op`):
/// an item a predicate selected has the score of that predicate (its
/// last one, for a step with several); any other item has score 1.
pub(crate) fn item_scores(op: &Op, cx: &Cx<'_>) -> R<Vec<(Item, f64)>> {
    let predicate = match &op.kind {
        OpKind::Filter { predicate, .. } => Some(predicate.as_ref()),
        OpKind::Path { step, .. } => match &step.kind {
            OpKind::AxisStep { predicates, .. } => predicates.last(),
            OpKind::Filter { predicate, .. } => Some(predicate.as_ref()),
            _ => None,
        },
        OpKind::AxisStep { predicates, .. } => predicates.last(),
        _ => None,
    };
    let items = values(op, cx)?;
    let size = items.len();
    items
        .into_iter()
        .enumerate()
        .map(|(i, item)| {
            let s = match predicate {
                Some(p) if p.kind.is_boolean() || scored(p) => {
                    score(p, &cx.with_focus(Focus::sized(item.clone(), i + 1, size)))?
                }
                _ => 1.0,
            };
            Ok((item, s))
        })
        .collect()
}

/// Whether an expression's score can differ from its truth.
fn scored(op: &Op) -> bool {
    urdr_xq_plan::any_operator(op, &|o| matches!(o.kind, OpKind::FtContains { .. }))
}
