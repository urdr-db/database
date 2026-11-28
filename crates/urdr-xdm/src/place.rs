//! Where in a query a tree was made.
//!
//! A tree gets a number when it is made ([`TreeId`]), one more than the
//! tree before it, and trees of different documents are ordered by their
//! numbers. That order is the same at every run as long as one thread
//! makes the trees one after the other. Where the work of a query is
//! divided between threads (decision `query-cores`), the trees of one
//! part are made while those of another are, and a count of the process
//! would number them in whatever order the threads happened to run.
//!
//! So a part of a query that may run beside others makes its trees inside
//! a [`PlaceScope`]: each tree made there gets a [`Place`], a row of
//! numbers that says where in the query it was made (which loop, which
//! turn, and which count of that turn: a turn counts the trees it makes
//! and the nodes its constructors build into other trees). Places are ordered row
//! by row, and the order of two trees and the names `fn:generate-id`
//! gives their nodes come from the places, not from when the trees were
//! made. A tree made outside any scope has no place and is as before.
//!
//! The number of a tree with a place still tells it from every other
//! tree, and that is all it is used for.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::sync::Arc;

use crate::node::{TreeId, TreeSource};

/// Where in a query a tree was made: a row of numbers, ordered row by
/// row. The first number is the [`TreeId`] taken for the outermost
/// divided piece of work, which places every tree made under it among
/// the trees without a place; then come, for each piece of work inside,
/// the count at which it began and the turn, and at the end the count of
/// the tree in its turn.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place(Arc<[u64]>);

impl Place {
    /// The place with these numbers.
    #[must_use]
    pub fn new(numbers: &[u64]) -> Place {
        Place(Arc::from(numbers))
    }

    /// The numbers, outermost first.
    #[must_use]
    pub fn numbers(&self) -> &[u64] {
        &self.0
    }

    /// The place one step inside this one: its numbers and then `n`.
    #[must_use]
    pub fn then(&self, n: u64) -> Place {
        let mut numbers = Vec::with_capacity(self.0.len() + 1);
        numbers.extend_from_slice(&self.0);
        numbers.push(n);
        Place(Arc::from(numbers))
    }

    /// The place under this one of a tree known by `name`, such as the
    /// address of a document a query reads when it first asks for it:
    /// this place's numbers, then the bytes of the name eight to a
    /// number, then how many bytes there are. Two names have the same
    /// place only if they are the same, and names without a zero byte
    /// stand in the order of their bytes. The place does not depend on
    /// where or when the tree is made, so trees with such places are
    /// ordered the same whichever thread makes each and in whatever
    /// order.
    #[must_use]
    pub fn named(&self, name: &str) -> Place {
        let bytes = name.as_bytes();
        let mut numbers = Vec::with_capacity(self.0.len() + bytes.len().div_ceil(8) + 1);
        numbers.extend_from_slice(&self.0);
        numbers.extend(bytes.chunks(8).map(|chunk| {
            let mut eight = [0; 8];
            eight[..chunk.len()].copy_from_slice(chunk);
            u64::from_be_bytes(eight)
        }));
        numbers.push(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        Place(Arc::from(numbers))
    }

    /// A place for a piece of work that is about to be divided, taken
    /// where the thread is now: the next count of the scope it is in, or
    /// a new [`TreeId`] outside any scope. Turn `t` of the work then
    /// makes its trees in a scope under `place.then(t)`.
    #[must_use]
    pub fn for_division() -> Place {
        match next_in_scope() {
            Some(place) => place,
            None => Place::new(&[TreeId::fresh_for_division().get()]),
        }
    }

    /// The count the scope this thread is in will give next, if the
    /// thread is in one: to put it back later ([`Self::count_back`]).
    #[inline]
    #[must_use]
    pub fn counted() -> Option<u64> {
        if !IN_SCOPE.with(Cell::get) {
            return None;
        }
        SCOPE.with(|scope| scope.borrow().as_ref().map(|scope| scope.next))
    }

    /// Puts the count of the scope this thread is in back to `count`,
    /// which [`Self::counted`] gave earlier in the same scope and the
    /// same turn. Only for a stretch of work that made no tree which
    /// anything still holds: the counts it took name nothing, and taking
    /// them again makes the places of the trees made from now on what
    /// they would be had the stretch not run. So work that is done or
    /// not done depending on what other threads did meanwhile (a result
    /// found kept or computed again) leaves no mark on the places.
    #[inline]
    pub fn count_back(count: Option<u64>) {
        let Some(count) = count else {
            return;
        };
        SCOPE.with(|scope| {
            if let Some(scope) = scope.borrow_mut().as_mut() {
                scope.next = count;
            }
        });
    }

    /// Takes the next count of the scope this thread is in, if it is in
    /// one, for a node that is built where another way of running the
    /// same code would make a tree for it. A constructor in the content
    /// of another may build its node straight into the open node, or
    /// make a tree that is then copied there; which of the two happens
    /// must not change the places of the trees made after it, so both
    /// take one count, when the constructor begins ([`TreeMark::early`]).
    #[inline]
    pub fn skip() {
        if IN_SCOPE.with(Cell::get) {
            SCOPE.with(|scope| {
                if let Some(scope) = scope.borrow_mut().as_mut() {
                    scope.next += 1;
                }
            });
        }
    }

    /// Makes every tree this thread marks ([`TreeMark::fresh`]) from now
    /// until the returned scope is dropped a tree with a place under
    /// `under`, counted from zero. The scope the thread was in, if any,
    /// goes on where it stopped when this one is dropped.
    #[must_use = "the scope ends when this is dropped"]
    pub fn enter(under: &Place) -> PlaceScope {
        entered(Scope {
            under: Some(under.clone()),
            more: [0; 2],
            more_len: 0,
            turn: None,
            next: 0,
        })
    }

    /// [`Self::enter`] for the turns of the divided work at `under`
    /// ([`Self::for_division`]), which this thread runs one after
    /// another: the scope is under `under.then(t)` for the turn `t` said
    /// last ([`PlaceScope::turn`]), without a new row of numbers for
    /// every turn. A turn that makes no tree costs two writes.
    #[must_use = "the scope ends when this is dropped"]
    pub fn enter_turns(under: &Place) -> PlaceScope {
        entered(Scope {
            under: Some(under.clone()),
            more: [0; 2],
            more_len: 0,
            turn: Some(0),
            next: 0,
        })
    }

    /// [`Self::enter_turns`] under the place [`Self::for_division`]
    /// would give here, which is taken as that function takes it but
    /// written out only when it is needed: for a tree a turn makes, for
    /// a piece of work divided inside a turn, or when it is asked for
    /// ([`PlaceScope::place`]). Most loops need none of the three, and
    /// their turns then cost no row of numbers at all.
    #[must_use = "the scope ends when this is dropped"]
    pub fn enter_turns_here() -> PlaceScope {
        let scope = SCOPE.with(|current| {
            let mut current = current.borrow_mut();
            let (under, more, more_len) = match current.as_mut() {
                None => (None, [TreeId::fresh_for_division().get(), 0], 1),
                Some(outer) => {
                    let under = Some(outer.place());
                    let count = outer.next;
                    outer.next += 1;
                    match outer.turn {
                        Some(turn) => (under, [turn, count], 2),
                        None => (under, [count, 0], 1),
                    }
                }
            };
            Scope {
                under,
                more,
                more_len,
                turn: Some(0),
                next: 0,
            }
        });
        entered(scope)
    }
}

/// Makes `scope` the scope of this thread until what is returned is
/// dropped.
fn entered(scope: Scope) -> PlaceScope {
    let outer = SCOPE.with(|current| current.replace(Some(scope)));
    IN_SCOPE.with(|inside| inside.set(true));
    PlaceScope {
        outer,
        not_send: std::marker::PhantomData,
    }
}

/// What a thread counts in the scope it is in.
#[derive(Debug)]
struct Scope {
    /// The place the scope is under is these numbers and then the first
    /// `more_len` of `more`: a scope entered where another was
    /// ([`Place::enter_turns_here`]) is under that one's place, its turn
    /// and its count, and the three are put into one row only when
    /// something asks for the place ([`Self::place`]).
    under: Option<Place>,
    more: [u64; 2],
    more_len: u8,
    /// The turn that runs, in a scope for the turns of divided work
    /// ([`Place::enter_turns`]): its number comes after those of `under`.
    turn: Option<u64>,
    /// The count of the next tree, or divided piece of work, made here.
    next: u64,
}

thread_local! {
    /// The scope this thread is in.
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
    /// Whether it is in one: read for every tree that is made, so kept
    /// beside the scope where it costs one load.
    static IN_SCOPE: Cell<bool> = const { Cell::new(false) };
}

impl Scope {
    /// The numbers of the place the scope is under.
    fn under(&self) -> impl Iterator<Item = u64> + '_ {
        let under = self.under.as_ref().map_or(&[][..], Place::numbers);
        let more = &self.more[..usize::from(self.more_len)];
        under.iter().chain(more).copied()
    }

    /// The place the scope is under, written out once and kept.
    fn place(&mut self) -> Place {
        if self.more_len > 0 || self.under.is_none() {
            self.under = Some(Place(self.under().collect()));
            self.more_len = 0;
        }
        self.under.clone().unwrap_or_else(|| Place::new(&[]))
    }

    /// The next place in the scope.
    fn next(&mut self) -> Place {
        let place = Place(self.under().chain(self.turn).chain([self.next]).collect());
        self.next += 1;
        place
    }
}

/// The next place of the scope this thread is in, if it is in one.
fn next_in_scope() -> Option<Place> {
    if !IN_SCOPE.with(Cell::get) {
        return None;
    }
    SCOPE.with(|scope| scope.borrow_mut().as_mut().map(Scope::next))
}

/// A stretch of a thread's work in which the trees it makes get places
/// ([`Place::enter`]). It belongs to the thread that entered it.
#[derive(Debug)]
pub struct PlaceScope {
    /// The scope to go on with afterwards.
    outer: Option<Scope>,
    /// A scope is of its thread: dropped elsewhere it would end another
    /// thread's.
    not_send: std::marker::PhantomData<*const ()>,
}

impl PlaceScope {
    /// How many trees and divided pieces of work the scope has counted
    /// so far.
    #[must_use]
    pub fn counted(&self) -> u64 {
        SCOPE.with(|scope| scope.borrow().as_ref().map_or(0, |scope| scope.next))
    }

    /// The place this scope is under: the one it was entered with, or
    /// the one [`Place::enter_turns_here`] took for it. Call it while
    /// this is the scope the thread is in.
    #[must_use]
    pub fn place(&self) -> Place {
        SCOPE.with(|scope| {
            scope
                .borrow_mut()
                .as_mut()
                .map_or_else(|| Place::new(&[]), Scope::place)
        })
    }

    /// Begins turn `turn` of the divided work this scope was entered for
    /// ([`Place::enter_turns`]): what the thread makes from now on is
    /// counted from zero under that turn. Call it while this is the
    /// scope the thread is in.
    #[inline]
    pub fn turn(&mut self, turn: u64) {
        SCOPE.with(|scope| {
            if let Some(scope) = scope.borrow_mut().as_mut() {
                scope.turn = Some(turn);
                scope.next = 0;
            }
        });
    }

    /// Runs `outside` in the scope the thread was in before this one, or
    /// in none if it was in none, and then goes on in this one where it
    /// stopped. For what runs between the parts of a turn and does not
    /// belong to it: whoever takes the items a turn gives may make trees
    /// for each item, and those are counted where the taker is, whether
    /// the turn hands it the items one by one or all at its end.
    #[inline]
    pub fn outside<T>(&mut self, outside: impl FnOnce() -> T) -> T {
        self.swap();
        let out = outside();
        self.swap();
        out
    }

    /// Changes places between the scope the thread is in and the one
    /// kept here.
    #[inline]
    fn swap(&mut self) {
        SCOPE.with(|scope| std::mem::swap(&mut *scope.borrow_mut(), &mut self.outer));
        let inside = SCOPE.with(|scope| scope.borrow().is_some());
        IN_SCOPE.with(|flag| flag.set(inside));
    }
}

impl Drop for PlaceScope {
    fn drop(&mut self) {
        let outer = self.outer.take();
        IN_SCOPE.with(|inside| inside.set(outer.is_some()));
        SCOPE.with(|scope| scope.replace(outer));
    }
}

/// What a tree keeps to be told from other trees and ordered among
/// them: its number, and its place if it was made in a scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TreeMark {
    id: TreeId,
    place: Option<Place>,
}

impl TreeMark {
    /// The mark of a new tree: with a place if this thread is in a scope
    /// ([`Place::enter`]), and otherwise only a number greater than every
    /// number given before, as [`TreeId::fresh`] gives.
    #[must_use]
    pub fn fresh() -> TreeMark {
        match next_in_scope() {
            None => TreeMark {
                id: TreeId::fresh(),
                place: None,
            },
            Some(place) => TreeMark {
                id: TreeId::fresh_placed(),
                place: Some(place),
            },
        }
    }

    /// The mark of a tree that is only beginning to be made, for a
    /// thread that is in a scope; `None` outside any scope, where a tree
    /// is marked when it is finished ([`TreeMark::fresh`]), as it always
    /// was. Inside a scope a tree a constructor makes takes its count
    /// when the constructor begins, before the trees its content makes,
    /// which is also where a node built in place takes one
    /// ([`Place::skip`]).
    #[must_use]
    #[inline]
    pub fn early() -> Option<TreeMark> {
        if !IN_SCOPE.with(Cell::get) {
            return None;
        }
        Some(TreeMark::fresh())
    }

    /// The mark of a tree that stands at `place` wherever and whenever
    /// it is made: for a tree the threads of a query share and any of
    /// them may make first, such as a document read when the query first
    /// asks for it ([`Place::named`]). No scope is asked and none counts
    /// it, and it is not counted as a tree its thread made
    /// ([`TreeId::made_here`]).
    #[must_use]
    pub fn at(place: Place) -> TreeMark {
        TreeMark {
            id: TreeId::fresh_at_a_place(),
            place: Some(place),
        }
    }

    /// The tree's number ([`TreeSource::tree_id`]).
    #[must_use]
    pub fn id(&self) -> TreeId {
        self.id
    }

    /// The tree's place, if it has one ([`TreeSource::place`]).
    #[must_use]
    pub fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }
}

/// The order of two trees: by their numbers when neither has a place,
/// and otherwise by their places, where a tree without one stands where
/// its number does. Two trees are equal only when they are the same.
#[must_use]
pub fn tree_order(a: &dyn TreeSource, b: &dyn TreeSource) -> Ordering {
    let (x, y) = (a.tree_id(), b.tree_id());
    if !(x.is_placed() || y.is_placed()) {
        return x.get().cmp(&y.get());
    }
    let (own_x, own_y) = ([x.get()], [y.get()]);
    let row_x = a.place().map_or(&own_x[..], Place::numbers);
    let row_y = b.place().map_or(&own_y[..], Place::numbers);
    row_x.cmp(row_y).then_with(|| x.get().cmp(&y.get()))
}

/// The tree's part of the name `fn:generate-id` gives its nodes, made of
/// ASCII letters and digits and different for every tree: `d` and the
/// number of a tree without a place, or `d` and the numbers of the place
/// with `p` between them.
#[must_use]
pub fn tree_name(tree: &dyn TreeSource) -> String {
    use std::fmt::Write as _;
    let Some(place) = tree.place() else {
        return format!("d{}", tree.tree_id().get());
    };
    let mut name = String::from("d");
    for (i, n) in place.numbers().iter().enumerate() {
        if i > 0 {
            name.push('p');
        }
        // Writing to a string cannot fail.
        let _ = write!(name, "{n}");
    }
    name
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use super::*;
    use crate::node::{NodeKey, NodeKind};
    use crate::qname::QName;

    /// A tree that is nothing but its mark.
    #[derive(Debug)]
    struct Marked(TreeMark);

    impl TreeSource for Marked {
        fn tree_id(&self) -> TreeId {
            self.0.id()
        }
        fn place(&self) -> Option<&Place> {
            self.0.place()
        }
        fn root(&self) -> NodeKey {
            NodeKey(0)
        }
        fn kind(&self, _: NodeKey) -> NodeKind {
            NodeKind::Document
        }
        fn name(&self, _: NodeKey) -> Option<QName> {
            None
        }
        fn parent(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn first_child(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn next_sibling(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn first_attribute(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn next_attribute(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn in_scope_namespaces(&self, _: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
            Vec::new()
        }
        fn string_value(&self, _: NodeKey) -> String {
            String::new()
        }
        fn base_uri(&self, _: NodeKey) -> Option<Arc<str>> {
            None
        }
        fn document_uri(&self, _: NodeKey) -> Option<Arc<str>> {
            None
        }
        fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
            a.cmp(&b)
        }
    }

    fn tree() -> Marked {
        Marked(TreeMark::fresh())
    }

    #[test]
    fn a_tree_made_outside_any_scope_has_no_place() {
        let (one, two) = (tree(), tree());
        assert!(one.place().is_none() && two.place().is_none());
        assert!(!one.tree_id().is_placed());
        assert!(one.tree_id().get() < two.tree_id().get());
        assert_eq!(tree_order(&one, &two), Ordering::Less);
        assert_eq!(tree_order(&two, &one), Ordering::Greater);
        assert_eq!(tree_order(&one, &one), Ordering::Equal);
        assert_eq!(tree_name(&one), format!("d{}", one.tree_id().get()));
    }

    #[test]
    fn a_tree_made_in_a_scope_is_counted_under_its_place() {
        let under = Place::new(&[40, 2]);
        let scope = Place::enter(&under);
        let (one, two) = (tree(), tree());
        assert_eq!(scope.counted(), 2);
        drop(scope);
        let after = tree();
        assert_eq!(one.place().unwrap().numbers(), [40, 2, 0]);
        assert_eq!(two.place().unwrap().numbers(), [40, 2, 1]);
        assert!(after.place().is_none());
        assert!(one.tree_id().is_placed() && two.tree_id().is_placed());
        assert_ne!(one.tree_id(), two.tree_id());
        assert_eq!(tree_name(&one), "d40p2p0");
        assert_eq!(tree_name(&two), "d40p2p1");
    }

    /// A scope entered inside another counts on its own, and the outer
    /// one goes on where it stopped. A piece of work divided inside a
    /// scope takes the scope's next count.
    #[test]
    fn scopes_nest_and_the_outer_one_goes_on() {
        let outer = Place::enter(&Place::new(&[9, 0]));
        let first = tree();
        let division = Place::for_division();
        assert_eq!(division.numbers(), [9, 0, 1]);
        {
            let _turn = Place::enter(&division.then(5));
            assert_eq!(tree().place().unwrap().numbers(), [9, 0, 1, 5, 0]);
            assert_eq!(tree().place().unwrap().numbers(), [9, 0, 1, 5, 1]);
        }
        let second = tree();
        assert_eq!(first.place().unwrap().numbers(), [9, 0, 0]);
        assert_eq!(second.place().unwrap().numbers(), [9, 0, 2]);
        assert_eq!(outer.counted(), 3);
        drop(outer);
        // Outside any scope the division takes a number of its own,
        // between the trees made before it and after it.
        let before = tree();
        let division = Place::for_division();
        let after = tree();
        let [n] = division.numbers() else {
            panic!("{division:?}")
        };
        assert!(before.tree_id().get() < *n && *n < after.tree_id().get());
    }

    /// Trees are ordered by where they were made, not by when: the turns
    /// of a divided piece of work may make their trees in any order and
    /// on any thread.
    #[test]
    fn trees_are_ordered_by_their_places_whenever_they_were_made() {
        let before = tree();
        let division = Place::for_division();
        let turn = |t: u64| {
            let under = division.then(t);
            std::thread::spawn(move || {
                let _scope = Place::enter(&under);
                (tree(), tree())
            })
            .join()
            .unwrap()
        };
        // The last turn first.
        let (c0, c1) = turn(2);
        let (b0, b1) = turn(1);
        let (a0, a1) = turn(0);
        let after = tree();
        let in_order = [&before, &a0, &a1, &b0, &b1, &c0, &c1, &after];
        for (i, one) in in_order.iter().enumerate() {
            for (j, other) in in_order.iter().enumerate() {
                assert_eq!(tree_order(*one, *other), i.cmp(&j), "{i} and {j}");
            }
        }
        // The numbers alone would say otherwise.
        assert!(c0.tree_id().get() < a0.tree_id().get());
    }

    /// Two trees with the same place (which a query never makes, since
    /// every divided piece of work has a number of its own) are still
    /// two trees, in some order.
    #[test]
    fn trees_with_one_place_are_still_apart() {
        let under = Place::new(&[7]);
        let one = {
            let _scope = Place::enter(&under);
            tree()
        };
        let two = {
            let _scope = Place::enter(&under);
            tree()
        };
        assert_eq!(one.place(), two.place());
        assert_ne!(tree_order(&one, &two), Ordering::Equal);
        assert_eq!(tree_order(&one, &two), tree_order(&two, &one).reverse());
    }

    /// A node built in place takes a count and gets nothing, and a tree
    /// marked early has the count of the moment it was begun, before
    /// the trees made while it was built.
    #[test]
    fn a_count_can_be_taken_before_a_tree_is_made_or_for_none() {
        // Outside any scope neither does anything.
        Place::skip();
        assert!(TreeMark::early().is_none());
        let scope = Place::enter(&Place::new(&[11]));
        let early = TreeMark::early().unwrap();
        let inner = tree();
        Place::skip();
        let after = tree();
        assert_eq!(scope.counted(), 4);
        drop(scope);
        assert_eq!(early.place().unwrap().numbers(), [11, 0]);
        assert_eq!(inner.place().unwrap().numbers(), [11, 1]);
        assert_eq!(after.place().unwrap().numbers(), [11, 3]);
        // The tree begun first stands first, though it was finished last.
        let outer = Marked(early);
        assert_eq!(tree_order(&outer, &inner), Ordering::Less);
    }

    /// A stretch of work that made no tree can give its counts back,
    /// and a number taken for a division is not a tree a thread made.
    #[test]
    fn counts_of_work_that_made_no_tree_can_be_taken_back() {
        assert_eq!(Place::counted(), None);
        Place::count_back(Some(7));
        let made = TreeId::made_here();
        let outside = Place::for_division();
        assert_eq!(outside.numbers().len(), 1);
        assert_eq!(TreeId::made_here(), made);
        let scope = Place::enter(&outside);
        let _first = tree();
        assert_eq!(TreeId::made_here(), made + 1);
        let mark = Place::counted();
        assert_eq!(mark, Some(1));
        // A division inside takes a count and makes no tree.
        let inner = Place::for_division();
        assert_eq!(inner.numbers().last(), Some(&1));
        Place::skip();
        assert_eq!(Place::counted(), Some(3));
        assert_eq!(TreeId::made_here(), made + 1);
        Place::count_back(mark);
        let second = tree();
        assert_eq!(second.place().unwrap().numbers().last(), Some(&1));
        drop(scope);
        // What other threads made for this one counts as made here, and
        // work that is to count as not done is taken off again.
        TreeId::made_for_here(3);
        assert_eq!(TreeId::made_here(), made + 5);
        TreeId::made_here_back(made);
        assert_eq!(TreeId::made_here(), made);
    }

    /// The places of the trees a loop inside a loop makes, with the
    /// place of each loop taken by `enter` and written out at once
    /// (`eager`) or only when it is needed.
    fn places_of_nested_turns(eager: bool) -> Vec<Vec<u64>> {
        let enter = || {
            if eager {
                Place::enter_turns(&Place::for_division())
            } else {
                Place::enter_turns_here()
            }
        };
        let mut places = Vec::new();
        let mut note = |t: Marked| places.push(t.place().unwrap().numbers()[1..].to_vec());
        let _all = Place::enter(&Place::new(&[5]));
        note(tree());
        let mut outer = enter();
        for turn in 0..3 {
            outer.turn(turn);
            Place::skip();
            note(tree());
            let mut inner = enter();
            for turn in 0..2 {
                inner.turn(turn);
                // A turn that makes no tree, one that makes two, and a
                // loop inside it that makes none.
                if turn == 1 {
                    note(tree());
                    drop(enter());
                    note(tree());
                }
            }
            drop(inner);
            note(tree());
            // What takes the items of a turn makes its trees outside.
            note(outer.outside(tree));
        }
        let under = outer.place().numbers().to_vec();
        drop(outer);
        note(tree());
        places.push(under);
        places
    }

    #[test]
    fn a_place_written_out_late_is_the_one_taken_at_once() {
        let late = places_of_nested_turns(false);
        assert_eq!(late, places_of_nested_turns(true));
        assert_eq!(late[0], [0]);
        // Turn 1 of the loop at count 1, its inner loop at count 2, the
        // inner loop's turn 1, the tree at count 0 there.
        assert!(late.contains(&vec![1, 1, 2, 1, 0]), "{late:?}");
        // Outside any scope the loop's place is a number of its own.
        let scope = Place::enter_turns_here();
        let under = scope.place();
        assert_eq!(under.numbers().len(), 1);
        let first = tree();
        assert_eq!(first.place().unwrap().numbers()[..1], *under.numbers());
        assert_eq!(first.place().unwrap().numbers()[1..], [0, 0]);
    }

    #[test]
    fn named_places_stand_in_the_order_of_their_names() {
        let under = Place::new(&[7]);
        let names = [
            "",
            "a",
            "a/b",
            "aaaaaaaa",
            "aaaaaaaab",
            "ab",
            "db/c/1.xml",
            "db/c/10.xml",
            "db/c/2.xml",
            "db/d",
            "\u{e9}",
        ];
        let places: Vec<Place> = names.iter().map(|n| under.named(n)).collect();
        for (i, a) in places.iter().enumerate() {
            assert_eq!(a.numbers()[0], 7);
            for (j, b) in places.iter().enumerate() {
                assert_eq!(
                    a.cmp(b),
                    names[i].cmp(names[j]),
                    "{} {}",
                    names[i],
                    names[j]
                );
            }
        }
        // A zero byte at the end is told from the padding.
        assert_ne!(under.named("a"), under.named("a\0"));
        assert_ne!(under.named("aaaaaaaa"), under.named("aaaaaaaa\0"));
    }

    #[test]
    fn a_tree_at_a_place_is_ordered_by_it_wherever_it_is_made() {
        let before = tree();
        let under = Place::new(&[TreeId::fresh_for_division().get()]);
        // Made in the other order, and one of them inside a scope.
        let made = TreeId::made_here();
        let second = Marked(TreeMark::at(under.named("b")));
        let first = {
            let _scope = Place::enter(&Place::new(&[3]));
            let first = Marked(TreeMark::at(under.named("a")));
            // Neither the scope nor the thread counted it.
            assert_eq!(TreeId::made_here(), made);
            assert_eq!(tree().place().unwrap().numbers(), [3, 0]);
            first
        };
        assert_eq!(first.place().unwrap(), &under.named("a"));
        assert_eq!(tree_order(&first, &second), Ordering::Less);
        assert_eq!(tree_order(&second, &first), Ordering::Greater);
        // A tree without a place stands where its number does: one made
        // before the place under them was taken is before both, and one
        // made since is after both, however late they were made.
        let after = tree();
        assert_eq!(tree_order(&before, &first), Ordering::Less);
        assert_eq!(tree_order(&second, &after), Ordering::Less);
        assert_ne!(tree_name(&first), tree_name(&second));
    }

    #[test]
    fn every_new_tree_is_counted() {
        let before = TreeId::allocated();
        let _plain = tree();
        let _placed = {
            let _scope = Place::enter(&Place::new(&[3]));
            tree()
        };
        assert!(TreeId::allocated() - before >= 2);
    }
}
