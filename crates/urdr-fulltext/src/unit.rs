//! Reading the text of one unit (FT-02).
//!
//! The text of a unit is cut into *runs*: stretches of text with no word
//! break inside. A run ends at the start and end of every element that is
//! not inline, around skipped elements, and wherever `xml:lang` changes.
//! Each run is analyzed on its own with the analyzer of its language, and
//! word positions continue from one run to the next, so a phrase can span
//! two runs. The unit's text is its runs joined by a space; the byte ranges
//! of its tokens point into it, for snippets.

use urdr_index::NameTest;
use urdr_xdm::{NodeKey, NodeKind, TreeSource};

use crate::analysis::{AnalysisConfig, Token};
use crate::def::{FullTextDef, name_matches};

/// The XML namespace, of `xml:lang`.
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The text of one unit and its words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UnitText {
    /// The unit's text: its runs joined by a space.
    pub text: String,
    /// Its words, in order, with byte ranges into [`text`](Self::text).
    pub tokens: Vec<Token>,
}

fn element_name<T: TreeSource + ?Sized>(tree: &T, k: NodeKey) -> Option<(String, String)> {
    let q = tree.name(k)?;
    Some((
        q.namespace().unwrap_or("").to_owned(),
        q.local_name().to_owned(),
    ))
}

fn any_matches(list: &[NameTest], name: &(String, String)) -> bool {
    list.iter().any(|t| name_matches(t, &name.0, &name.1))
}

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
fn inherited_lang<T: TreeSource + ?Sized>(tree: &T, k: NodeKey) -> Option<String> {
    let mut at = Some(k);
    while let Some(n) = at {
        if tree.kind(n) == NodeKind::Element {
            if let Some(l) = own_lang(tree, n) {
                return Some(l);
            }
        }
        at = tree.parent(n);
    }
    None
}

struct Runs<'a> {
    config: &'a AnalysisConfig,
    out: UnitText,
    run_start: usize,
    lang: Option<String>,
    position: u32,
}

impl Runs<'_> {
    /// Ends the current run: analyzes it and starts the next after a
    /// space.
    fn flush(&mut self) {
        if self.out.text.len() == self.run_start {
            return;
        }
        let run = &self.out.text[self.run_start..];
        let analyzer = self.config.analyzer_for(self.lang.as_deref());
        let first = self.out.tokens.len();
        analyzer.analyze_into(run, &mut self.position, &mut self.out.tokens);
        for t in &mut self.out.tokens[first..] {
            t.start += self.run_start;
            t.end += self.run_start;
        }
        self.out.text.push(' ');
        self.run_start = self.out.text.len();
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
    let mut runs = Runs {
        config,
        out: UnitText::default(),
        run_start: 0,
        lang: None,
        position: 0,
    };
    match tree.kind(node) {
        NodeKind::Element | NodeKind::Document => {
            runs.lang = tree.parent(node).and_then(|p| inherited_lang(tree, p));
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
                        NodeKind::Text => runs.out.text.push_str(&tree.string_value(k)),
                        NodeKind::Element => {
                            let name = element_name(tree, k).unwrap_or_default();
                            if any_matches(&def.skip, &name) {
                                runs.flush();
                                continue;
                            }
                            let breaks = !any_matches(&def.inline, &name);
                            if breaks {
                                runs.flush();
                            }
                            let outside = runs.lang.clone();
                            if let Some(l) = own_lang(tree, k) {
                                runs.set_lang(Some(l));
                            }
                            stack.push(Frame::Exit(breaks, outside));
                            if any_matches(&def.choice, &name) {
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
            runs.lang = tree.parent(node).and_then(|p| inherited_lang(tree, p));
            runs.out.text.push_str(&tree.string_value(node));
        }
        _ => {}
    }
    runs.flush();
    // The last run's separator.
    if runs.out.text.ends_with(' ') && runs.run_start == runs.out.text.len() {
        runs.out.text.pop();
    }
    runs.out
}

/// Pushes the children of `k` so that the first is entered first.
fn push_children<T: TreeSource + ?Sized>(tree: &T, k: NodeKey, stack: &mut Vec<Frame>) {
    let mut children = Vec::new();
    let mut c = tree.first_child(k);
    while let Some(x) = c {
        children.push(x);
        c = tree.next_sibling(x);
    }
    stack.extend(children.into_iter().rev().map(Frame::Enter));
}
