//! Where a word is in the source: folio, column and line (FT-05).
//!
//! Editions mark where a page, column or line of the manuscript starts
//! with empty *milestone* elements: TEI `pb`, `cb` and `lb`, or
//! `milestone` with `unit="page"` (or `folio`, `leaf`), `unit="column"`
//! or `unit="line"`. A word is on the page of the last `pb` before it,
//! in the column of the last `cb` after that page, and on the line of the
//! last `lb` after that column, as a printed book is cited "folio 47r,
//! line 12".
//!
//! A page or column is named by its `n` attribute. A line is named by its
//! `n` when it has one; otherwise it is numbered by counting the `lb`
//! elements since the last page or column break, the first being line 1.
//! Text before the first `lb` of a page has no line.
//!
//! Reading a unit ([`crate::unit::read`]) records the milestones inside
//! it as [`Mark`]s at byte offsets of its text. [`Locator::new`] adds
//! the location at the unit's start, found by walking the milestones of
//! the document before it, so its cost grows with the part of the
//! document before the unit.

use urdr_xdm::{NodeKey, NodeKind, TreeSource};

use crate::def::TEI_NS;
use crate::unit::UnitText;

/// What a milestone starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// A page or folio side (`pb`).
    Page,
    /// A column (`cb`).
    Column,
    /// A line (`lb`).
    Line,
}

/// A milestone inside a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// Byte offset in the unit's text where the new page, column or line
    /// starts.
    pub at: usize,
    /// What starts there.
    pub kind: MarkKind,
    /// Its `n` attribute.
    pub n: Option<String>,
}

/// Where a word is: the page, column and line it is on, each `None`
/// when the text marks none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Location {
    /// The page or folio (`pb/@n`), such as `47r`.
    pub page: Option<String>,
    /// The column (`cb/@n`).
    pub column: Option<String>,
    /// The line: `lb/@n`, or its number counted from the last page or
    /// column break.
    pub line: Option<String>,
}

/// A location and the lines counted since the last page or column break.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct State {
    loc: Location,
    lines: u64,
}

impl State {
    fn apply(&mut self, kind: MarkKind, n: Option<&str>) {
        match kind {
            MarkKind::Page => {
                self.loc = Location {
                    page: n.map(str::to_owned),
                    column: None,
                    line: None,
                };
                self.lines = 0;
            }
            MarkKind::Column => {
                self.loc.column = n.map(str::to_owned);
                self.loc.line = None;
                self.lines = 0;
            }
            MarkKind::Line => {
                self.lines += 1;
                self.loc.line = Some(n.map_or_else(|| self.lines.to_string(), str::to_owned));
            }
        }
    }
}

/// The attribute `local` in no namespace of element `k`.
fn attribute<T: TreeSource + ?Sized>(tree: &T, k: NodeKey, local: &str) -> Option<String> {
    let mut a = tree.first_attribute(k);
    while let Some(x) = a {
        if let Some(q) = tree.name(x) {
            if q.namespace().is_none_or(str::is_empty) && q.local_name() == local {
                return Some(tree.string_value(x));
            }
        }
        a = tree.next_attribute(x);
    }
    None
}

/// What milestone element `k` starts, and its `n`; `None` for any other
/// node. Only elements in the TEI namespace or none count.
pub fn mark_of<T: TreeSource + ?Sized>(tree: &T, k: NodeKey) -> Option<(MarkKind, Option<String>)> {
    if tree.kind(k) != NodeKind::Element {
        return None;
    }
    let q = tree.name(k)?;
    let uri = q.namespace().unwrap_or("");
    if !(uri.is_empty() || uri == TEI_NS) {
        return None;
    }
    let kind = match q.local_name() {
        "pb" => MarkKind::Page,
        "cb" => MarkKind::Column,
        "lb" => MarkKind::Line,
        "milestone" => match attribute(tree, k, "unit")?.trim() {
            "page" | "folio" | "leaf" => MarkKind::Page,
            "column" => MarkKind::Column,
            "line" => MarkKind::Line,
            _ => return None,
        },
        _ => return None,
    };
    Some((kind, attribute(tree, k, "n").map(|n| n.trim().to_owned())))
}

/// The state at the start of `unit`: the milestones before it in
/// document order, walked from the root.
fn state_before<T: TreeSource + ?Sized>(tree: &T, unit: NodeKey) -> State {
    let mut state = State::default();
    let mut stack = vec![tree.root()];
    while let Some(k) = stack.pop() {
        if k == unit {
            break;
        }
        match tree.kind(k) {
            NodeKind::Element | NodeKind::Document => {
                if let Some((kind, n)) = mark_of(tree, k) {
                    state.apply(kind, n.as_deref());
                }
                let from = stack.len();
                let mut c = tree.first_child(k);
                while let Some(x) = c {
                    stack.push(x);
                    c = tree.next_sibling(x);
                }
                stack[from..].reverse();
            }
            _ => {}
        }
    }
    state
}

/// Finds the location of words of one unit.
#[derive(Debug, Clone)]
pub struct Locator {
    start: State,
    marks: Vec<Mark>,
}

impl Locator {
    /// A locator for `text`, the text of `unit` of `tree` as read by
    /// [`crate::unit::read`].
    ///
    /// An attribute or text unit is located where it sits: at the
    /// milestones before its element.
    pub fn new<T: TreeSource + ?Sized>(tree: &T, unit: NodeKey, text: &UnitText) -> Self {
        let at = match tree.kind(unit) {
            NodeKind::Attribute => tree.parent(unit).unwrap_or(unit),
            _ => unit,
        };
        Locator {
            start: state_before(tree, at),
            marks: text.marks.clone(),
        }
    }

    /// The location at byte `offset` of the unit's text, such as a word's
    /// start: the milestones before the offset, and one at it, count.
    pub fn at(&self, offset: usize) -> Location {
        let mut state = self.start.clone();
        for m in self.marks.iter().take_while(|m| m.at <= offset) {
            state.apply(m.kind, m.n.as_deref());
        }
        state.loc
    }
}
