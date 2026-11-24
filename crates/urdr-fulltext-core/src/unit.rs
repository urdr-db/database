//! Reading the text of one unit (FT-02).
//!
//! The text of a unit is cut into *runs*: stretches of text with no word
//! break inside. A run ends at the start and end of every element that is
//! not inline, around skipped elements, and wherever `xml:lang` changes.
//! Each run is analyzed on its own with the analyzer of its language, and
//! word positions continue from one run to the next, so a phrase can span
//! two runs. The unit's text is its runs joined by a space; the byte ranges
//! of its tokens point into it, for snippets.

use std::collections::HashMap;

use urdr_xdm::{NodeKey, NodeKind, TreeSource};

use crate::analysis::{AnalysisConfig, Analyzer, Scratch, Token};
use crate::def::{FullTextDef, name_matches};
use crate::milestone::{Mark, mark_of};

/// The XML namespace, of `xml:lang`.
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The text of one unit and its words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UnitText {
    /// The unit's text: its runs joined by a space.
    pub text: String,
    /// Its words, in order, with byte ranges into [`text`](Self::text).
    pub tokens: Vec<Token>,
    /// The page, column and line breaks inside it, in order (FT-05).
    pub marks: Vec<Mark>,
}

fn element_name<T: TreeSource + ?Sized>(tree: &T, k: NodeKey) -> Option<(String, String)> {
    let q = tree.name(k)?;
    Some((
        q.namespace().unwrap_or("").to_owned(),
        q.local_name().to_owned(),
    ))
}

/// On the `skip` list.
const SKIP: u8 = 1;
/// On the `inline` list.
const INLINE: u8 = 2;
/// On the `choice` list.
const CHOICE: u8 = 4;

/// The `skip`, `inline` and `choice` lists of a definition, sorted by
/// local name, so that an element's name is looked up once instead of
/// compared with every entry of every list.
#[derive(Debug, Clone, Default)]
pub struct NameLists {
    /// Per local name: the namespace of each entry (`None` for any) and
    /// its list.
    by_local: HashMap<String, Vec<(Option<String>, u8)>>,
    /// Entries for any local name.
    any_local: Vec<(Option<String>, u8)>,
}

impl NameLists {
    /// The lists of `def`.
    pub fn new(def: &FullTextDef) -> Self {
        let mut out = Self::default();
        for (list, bit) in [
            (&def.skip, SKIP),
            (&def.inline, INLINE),
            (&def.choice, CHOICE),
        ] {
            for t in list {
                let entry = (t.uri.clone(), bit);
                match &t.local {
                    Some(l) => out.by_local.entry(l.clone()).or_default().push(entry),
                    None => out.any_local.push(entry),
                }
            }
        }
        out
    }

    /// The lists element `{uri}local` is on, as bits.
    fn of(&self, uri: &str, local: &str) -> u8 {
        self.by_local
            .get(local)
            .into_iter()
            .flatten()
            .chain(&self.any_local)
            .filter(|(u, _)| u.as_deref().is_none_or(|u| u == uri))
            .fold(0, |bits, (_, b)| bits | b)
    }

    /// The lists element `k` is on.
    fn of_element<T: TreeSource + ?Sized>(&self, tree: &T, k: NodeKey) -> u8 {
        match tree.name(k) {
            Some(q) => self.of(q.namespace().unwrap_or(""), q.local_name()),
            None => self.of("", ""),
        }
    }
}

/// The `xml:lang` in force at nodes of one tree already looked at, so
/// that units sharing ancestors walk up through them once.
pub type Langs = HashMap<NodeKey, Option<String>, foldhash::fast::RandomState>;

/// The `xml:lang` attribute of element `k`, if it has one.
fn own_lang<T: TreeSource + ?Sized>(tree: &T, k: NodeKey) -> Option<String> {
    let mut a = tree.first_attribute(k);
    while let Some(x) = a {
        if let Some(q) = tree.name(x) {
            if q.namespace() == Some(XML_NS) && q.local_name() == "lang" {
                return Some(tree.string_value(x));
            }
        }
        a = tree.next_attribute(x);
    }
    None
}

/// The `xml:lang` in force at `k`: its own, or the nearest ancestor's.
/// Remembered in `langs` for `k` and the ancestors walked through.
fn inherited_lang<T: TreeSource + ?Sized>(
    tree: &T,
    k: NodeKey,
    langs: &mut Langs,
) -> Option<String> {
    let mut walked = Vec::new();
    let mut at = Some(k);
    let found = loop {
        let Some(n) = at else { break None };
        if let Some(l) = langs.get(&n) {
            break l.clone();
        }
        walked.push(n);
        if tree.kind(n) == NodeKind::Element {
            if let Some(l) = own_lang(tree, n) {
                break Some(l);
            }
        }
        at = tree.parent(n);
    };
    for n in walked {
        langs.insert(n, found.clone());
    }
    found
}

/// Takes the words of a unit as [`read_into`] finds them.
pub trait Words {
    /// A word: the analyzer that read it, its search form, its byte range
    /// in the unit's text and its position.
    fn word(&mut self, analyzer: &Analyzer, term: &str, start: usize, end: usize, position: u32);
}

impl Words for Vec<Token> {
    fn word(&mut self, analyzer: &Analyzer, term: &str, start: usize, end: usize, position: u32) {
        self.push(analyzer.token(term, start, end, position));
    }
}

/// Where [`read_into`] puts a unit: its text, its words, and buffers kept
/// from one unit to the next.
pub struct Out<W> {
    /// The unit's text: its runs, each followed by a space.
    pub text: String,
    /// Takes the words.
    pub words: W,
    /// The page, column and line breaks, at byte offsets of
    /// [`text`](Self::text).
    pub marks: Vec<Mark>,
    scratch: Scratch,
}

impl<W> std::fmt::Debug for Out<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Out")
            .field("text", &self.text)
            .finish_non_exhaustive()
    }
}

impl<W> Out<W> {
    /// Empty buffers giving words to `words`.
    pub fn new(words: W) -> Self {
        Out {
            text: String::new(),
            words,
            marks: Vec::new(),
            scratch: Scratch::default(),
        }
    }
}

struct Runs<'a, W> {
    config: &'a AnalysisConfig,
    out: &'a mut Out<W>,
    run_start: usize,
    lang: Option<String>,
    position: u32,
    /// After a milestone with `break="no"`: whitespace at the start of
    /// the next text is dropped.
    glue: bool,
}

impl<W: Words> Runs<'_, W> {
    /// Appends text, dropping its leading whitespace after a milestone
    /// with `break="no"`.
    fn push_text(&mut self, text: &str) {
        let text = if self.glue {
            let t = text.trim_start();
            if !t.is_empty() {
                self.glue = false;
            }
            t
        } else {
            text
        };
        self.out.text.push_str(text);
    }

    /// Records milestone `k`, if it is one, at the end of the text so far.
    fn mark<T: TreeSource + ?Sized>(&mut self, tree: &T, k: NodeKey) {
        if let Some((kind, n)) = mark_of(tree, k) {
            let at = self.out.text.len();
            self.out.marks.push(Mark { at, kind, n });
        }
    }

    /// A milestone with `break="no"`: the word before it goes on after
    /// it. Whitespace and a hyphen at the end of the run so far are
    /// dropped, and so is whitespace at the start of the next text.
    fn join(&mut self) {
        let text = &mut self.out.text;
        let keep = text[self.run_start..]
            .trim_end()
            .trim_end_matches(HYPHENS)
            .len();
        text.truncate(self.run_start + keep);
        self.glue = true;
    }

    /// Ends the current run: analyzes it and starts the next after a
    /// space.
    fn flush(&mut self) {
        self.glue = false;
        let out = &mut *self.out;
        if out.text.len() == self.run_start {
            return;
        }
        let run = &out.text[self.run_start..];
        let analyzer = self.config.analyzer_for(self.lang.as_deref());
        let at = self.run_start;
        let words = &mut out.words;
        analyzer.words(
            run,
            &mut self.position,
            &mut out.scratch,
            |term, start, end, p| {
                words.word(analyzer, term, at + start, at + end, p);
            },
        );
        out.text.push(' ');
        self.run_start = out.text.len();
    }

    fn set_lang(&mut self, lang: Option<String>) {
        if lang != self.lang {
            self.flush();
            self.lang = lang;
        }
    }
}

enum Frame {
    Enter(NodeKey),
    /// Leaving an element: whether it broke words, and the language
    /// outside it.
    Exit(bool, Option<String>),
}

/// Hyphens a transcription may keep at a line end inside a word, dropped
/// before a milestone with `break="no"`.
const HYPHENS: &[char] = &['-', '\u{2010}', '\u{00AC}', '\u{2E17}', '='];

/// Milestone elements that may carry `break="no"` (TEI `att.breaking`).
const MILESTONES: &[&str] = &["lb", "pb", "cb", "gb", "milestone"];

/// Whether `k` is a TEI milestone (`lb`, `pb`, `cb`, `gb`, `milestone`,
/// in the TEI namespace or none) with `break="no"`, inside a word.
fn joins_words<T: TreeSource + ?Sized>(tree: &T, k: NodeKey) -> bool {
    let Some(q) = tree.name(k) else { return false };
    let uri = q.namespace().unwrap_or("");
    if !(uri.is_empty() || uri == crate::def::TEI_NS) || !MILESTONES.contains(&q.local_name()) {
        return false;
    }
    let mut a = tree.first_attribute(k);
    while let Some(x) = a {
        if let Some(n) = tree.name(x) {
            if n.namespace().is_none_or(str::is_empty) && n.local_name() == "break" {
                return tree.string_value(x).trim() == "no";
            }
        }
        a = tree.next_attribute(x);
    }
    false
}

/// The children of choice element `k` that are read: the most preferred
/// reading, or the first element child when none is preferred.
fn reading<T: TreeSource + ?Sized>(tree: &T, def: &FullTextDef, k: NodeKey) -> Option<NodeKey> {
    let mut children = Vec::new();
    let mut c = tree.first_child(k);
    while let Some(x) = c {
        if tree.kind(x) == NodeKind::Element {
            children.push((x, element_name(tree, x)));
        }
        c = tree.next_sibling(x);
    }
    for want in &def.prefer {
        for (x, name) in &children {
            if name
                .as_ref()
                .is_some_and(|n| name_matches(want, &n.0, &n.1))
            {
                return Some(*x);
            }
        }
    }
    children.first().map(|(x, _)| *x)
}

/// The text and words of unit `node` of `tree`, read as `def` says and
/// analyzed with `config`. An attribute unit is its value.
pub fn read_unit<T: TreeSource + ?Sized>(
    tree: &T,
    node: NodeKey,
    def: &FullTextDef,
    config: &AnalysisConfig,
) -> UnitText {
    read(
        tree,
        node,
        def,
        &NameLists::new(def),
        config,
        &mut Langs::default(),
    )
}

/// [`read_unit`], with `def`'s lists sorted out in `lists` and the
/// languages of `tree` met so far in `langs`.
pub fn read<T: TreeSource + ?Sized>(
    tree: &T,
    node: NodeKey,
    def: &FullTextDef,
    lists: &NameLists,
    config: &AnalysisConfig,
    langs: &mut Langs,
) -> UnitText {
    let mut out = Out::new(Vec::new());
    read_into(tree, node, def, lists, config, langs, &mut out);
    let mut text = out.text;
    // The last run's separator.
    text.pop();
    UnitText {
        text,
        tokens: out.words,
        marks: out.marks,
    }
}

/// [`read`], giving the words to `out.words` and the text to `out.text`
/// (cleared first; each run followed by a space), so reading many units
/// can reuse its buffers.
pub fn read_into<T: TreeSource + ?Sized, W: Words>(
    tree: &T,
    node: NodeKey,
    def: &FullTextDef,
    lists: &NameLists,
    config: &AnalysisConfig,
    langs: &mut Langs,
    out: &mut Out<W>,
) {
    out.text.clear();
    out.marks.clear();
    let mut runs = Runs {
        config,
        out,
        run_start: 0,
        lang: None,
        position: 0,
        glue: false,
    };
    match tree.kind(node) {
        NodeKind::Element | NodeKind::Document => {
            runs.lang = tree
                .parent(node)
                .and_then(|p| inherited_lang(tree, p, langs));
            if tree.kind(node) == NodeKind::Element {
                if let Some(l) = own_lang(tree, node) {
                    runs.lang = Some(l);
                }
            }
            let mut stack: Vec<Frame> = Vec::new();
            push_children(tree, node, &mut stack);
            while let Some(f) = stack.pop() {
                match f {
                    Frame::Enter(k) => match tree.kind(k) {
                        NodeKind::Text => runs.push_text(&tree.string_value(k)),
                        NodeKind::Element => {
                            let on = lists.of_element(tree, k);
                            if on & SKIP != 0 {
                                runs.flush();
                                continue;
                            }
                            if joins_words(tree, k) {
                                runs.join();
                                runs.mark(tree, k);
                                continue;
                            }
                            let breaks = on & INLINE == 0;
                            if breaks {
                                runs.flush();
                            }
                            runs.mark(tree, k);
                            let outside = runs.lang.clone();
                            if let Some(l) = own_lang(tree, k) {
                                runs.set_lang(Some(l));
                            }
                            stack.push(Frame::Exit(breaks, outside));
                            if on & CHOICE != 0 {
                                if let Some(r) = reading(tree, def, k) {
                                    stack.push(Frame::Enter(r));
                                }
                            } else {
                                push_children(tree, k, &mut stack);
                            }
                        }
                        _ => {}
                    },
                    Frame::Exit(breaks, outside) => {
                        if breaks {
                            runs.flush();
                        }
                        runs.set_lang(outside);
                    }
                }
            }
        }
        NodeKind::Attribute | NodeKind::Text => {
            runs.lang = tree
                .parent(node)
                .and_then(|p| inherited_lang(tree, p, langs));
            runs.out.text.push_str(&tree.string_value(node));
        }
        _ => {}
    }
    runs.flush();
}

/// Pushes the children of `k` so that the first is entered first.
fn push_children<T: TreeSource + ?Sized>(tree: &T, k: NodeKey, stack: &mut Vec<Frame>) {
    let from = stack.len();
    let mut c = tree.first_child(k);
    while let Some(x) = c {
        stack.push(Frame::Enter(x));
        c = tree.next_sibling(x);
    }
    stack[from..].reverse();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use crate::path::NameTest;
    use urdr_xml_parse::{ParseOptions, parse_tree};

    use super::*;
    use crate::def::TEI_NS;

    #[test]
    fn name_lists_give_what_the_lists_say() {
        let t = |uri: Option<&str>, local: Option<&str>| NameTest {
            uri: uri.map(str::to_owned),
            local: local.map(str::to_owned),
        };
        let mut def = FullTextDef::elements("e");
        def.skip = vec![t(None, Some("note")), t(Some("urn:x"), None)];
        def.inline.push(t(Some(""), Some("note")));
        def.choice.push(t(Some("urn:y"), Some("hi")));
        let lists = NameLists::new(&def);
        for uri in ["", TEI_NS, "urn:x", "urn:y"] {
            for local in ["note", "hi", "choice", "expan", "e"] {
                let on = |list: &[NameTest], bit: u8| {
                    if list.iter().any(|n| name_matches(n, uri, local)) {
                        bit
                    } else {
                        0
                    }
                };
                let want = on(&def.skip, SKIP) | on(&def.inline, INLINE) | on(&def.choice, CHOICE);
                assert_eq!(lists.of(uri, local), want, "{{{uri}}}{local}");
            }
        }
    }

    #[test]
    fn remembered_languages_read_every_unit_as_alone() {
        let xml = "<r xml:lang='la'><a><e>caelum vita</e><b xml:lang='cs'><e>caelum</e>\
                   <c><e>caelum <s xml:lang='la'>vita</s></e></c></b><e>caelum</e></a>\
                   <e xml:lang='cs'>caelum</e><d xml:lang=''><e>caelum</e></d></r>";
        let tree = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
        // Every `e`, in document order.
        let mut units = Vec::new();
        let mut stack = vec![tree.root()];
        while let Some(k) = stack.pop() {
            if tree.name(k).is_some_and(|q| q.local_name() == "e") {
                units.push(k);
            }
            let from = stack.len();
            let mut c = tree.first_child(k);
            while let Some(x) = c {
                stack.push(x);
                c = tree.next_sibling(x);
            }
            stack[from..].reverse();
        }
        assert_eq!(units.len(), 6);
        let def = FullTextDef::elements("e");
        let config = def.analysis();
        let lists = NameLists::new(&def);
        let reversed: Vec<NodeKey> = units.iter().rev().copied().collect();
        for order in [&units, &reversed] {
            let mut langs = Langs::default();
            for &u in order {
                let alone = read_unit(&*tree, u, &def, &config);
                assert_eq!(read(&*tree, u, &def, &lists, &config, &mut langs), alone);
            }
        }
        // Latin rules where Latin is inherited, not under Czech.
        let first = |u: NodeKey| read_unit(&*tree, u, &def, &config).tokens[0].term.clone();
        assert_eq!(first(units[0]), "celum");
        assert_eq!(first(units[1]), "caelum");
        assert_eq!(first(units[3]), "celum");
        assert_eq!(first(units[4]), "caelum");
    }
}
