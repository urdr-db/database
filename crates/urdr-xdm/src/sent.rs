//! Values in the form that crosses from one thread to another.
//!
//! A query that runs on several threads must not have them write the
//! same reference counts: every take and drop of a node, a sequence or a
//! map then waits for the other threads, and four threads are slower
//! than one (decision `values-per-thread`). So a value belongs to the
//! thread that works with it ([`Item`], [`Sequence`], [`NodeHandle`],
//! [`XdmMap`], [`XdmArray`]), and takes one of the forms here wherever it
//! is handed to another thread or kept where several threads read it: a
//! table of the run, a compiled stylesheet, a cache.
//!
//! [`Sequence::to_sent`] makes the form, once, on the thread that has
//! the value; [`SentSequence::to_local`] makes a value of the reading
//! thread from it. Both walk the whole value, so a value is sent where
//! it is kept, not each time it is read: the reader keeps what
//! `to_local` gave for as long as it needs it.
//!
//! A large map is the exception: the reader's map reads the entries
//! where they are kept, and makes a value of an entry when it first
//! reads it ([`SentMap`]). A thread that looks a few keys up in the
//! table of a whole document, as every turn of a divided loop does with
//! the table of an `xsl:key`, then makes those few values and no copy of
//! the table.
//!
//! A value may hold the same storage in several places: a long sequence
//! bound to two variables, a map that is a member of two arrays, the
//! variables two inline functions close over. One sending ([`Sending`])
//! gives such storage its sent form once, and one reading ([`Reading`])
//! makes one value of it, so a value is as large on the other side as it
//! was, and takes as long to send as it is large.
//!
//! What stays the same on the way: the identity and order of nodes (a
//! node is its tree and its key in it, and the tree itself is not
//! copied), the order of a map's entries, and every atomic value. What
//! does not: the storage of a sequence ([`Sequence::identity`]), which a
//! reader's copy has to itself.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::ops::Range;
use std::sync::{Arc, OnceLock, Weak};

use crate::array::XdmArray;
use crate::atomic::AtomicValue;
use crate::function::{FunctionItem, SentFunction};
use crate::item::Item;
use crate::map::{MapKey, XdmMap};
use crate::node::{NodeHandle, NodeKey, TreeSource};
use crate::sequence::{Sequence, SequenceIdentity};

/// One sending of a value: which of its storage already has its sent
/// form.
///
/// Storage is told apart by its address, so everything sent in one
/// sending lives as long as it (`'a`): no address then names two things.
/// Only storage that something else holds too is remembered.
#[derive(Default)]
pub struct Sending<'a> {
    seen: Option<Box<Seen>>,
    crossed: Option<&'a RefCell<Crossed>>,
    lives: PhantomData<&'a ()>,
}

#[derive(Default)]
struct Seen {
    sequences: HashMap<(usize, Range<usize>), SentSequence>,
    maps: HashMap<usize, SentMap>,
    arrays: HashMap<usize, SentArray>,
    functions: HashMap<usize, SentFunction>,
    parts: HashMap<usize, Box<dyn Any>>,
}

impl<'a> Sending<'a> {
    /// A sending in which nothing was sent yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A sending by a thread that keeps what it sends and reads
    /// ([`Crossed`]): a long sequence it sent or read before is not sent
    /// again.
    pub fn with(crossed: &'a RefCell<Crossed>) -> Self {
        Sending {
            crossed: Some(crossed),
            ..Self::default()
        }
    }

    fn seen(&mut self) -> &mut Seen {
        self.seen.get_or_insert_default()
    }

    /// The sent form of `part`, a part of a function's body that several
    /// bodies may share, as [`Sending::keep`] remembered it.
    pub fn kept<P, T: Clone + 'static>(&self, part: &'a P) -> Option<T> {
        let kept = self.seen.as_ref()?.parts.get(&address(part))?;
        kept.downcast_ref::<T>().cloned()
    }

    /// Remembers the sent form of `part` for the rest of this sending.
    pub fn keep<P, T: 'static>(&mut self, part: &'a P, sent: T) {
        self.seen().parts.insert(address(part), Box::new(sent));
    }
}

/// One reading of a sent value: which of its storage the reading thread
/// already has a value of. As with [`Sending`], everything read in one
/// reading lives as long as it.
#[derive(Default)]
pub struct Reading<'a> {
    seen: Option<Box<Read>>,
    crossed: Option<&'a RefCell<Crossed>>,
    lives: PhantomData<&'a ()>,
}

#[derive(Default)]
struct Read {
    sequences: HashMap<usize, Sequence>,
    maps: HashMap<usize, XdmMap>,
    arrays: HashMap<usize, XdmArray>,
    functions: HashMap<usize, FunctionItem>,
    parts: HashMap<usize, Box<dyn Any>>,
}

impl std::fmt::Debug for Sending<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sending").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Reading<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reading").finish_non_exhaustive()
    }
}

impl<'a> Reading<'a> {
    /// A reading in which nothing was read yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A reading by a thread that keeps what it sends and reads
    /// ([`Crossed`]): a long sequence it read or sent before is the
    /// sequence it has, not a second one.
    pub fn with(crossed: &'a RefCell<Crossed>) -> Self {
        Reading {
            crossed: Some(crossed),
            ..Self::default()
        }
    }

    fn seen(&mut self) -> &mut Read {
        self.seen.get_or_insert_default()
    }

    /// The reading thread's value of `part`, a part of a function's sent
    /// body, as [`Reading::keep`] remembered it.
    pub fn kept<P, T: Clone + 'static>(&self, part: &'a P) -> Option<T> {
        let kept = self.seen.as_ref()?.parts.get(&address(part))?;
        kept.downcast_ref::<T>().cloned()
    }

    /// Remembers the reading thread's value of `part` for the rest of
    /// this reading.
    pub fn keep<P, T: 'static>(&mut self, part: &'a P, local: T) {
        self.seen().parts.insert(address(part), Box::new(local));
    }
}

/// What one thread has sent and read so far of the long sequences of
/// work that several threads do, a query's run for one: each sequence
/// with its sent form.
///
/// With it a sequence crosses once. A thread that sends the same
/// sequence again ([`Sending::with`]) gives the sent form it made the
/// first time, and a thread that reads a sent form again
/// ([`Reading::with`]) gets the sequence it made of it then, with the
/// same storage ([`Sequence::identity`]). A sequence read and sent on is
/// sent as the form it was read from, and a form that comes back to the
/// thread that made it is read as the sequence it was made of.
///
/// Nothing is kept alive for it: a pair is forgotten once the side it
/// was made from is gone, the thread's sequence for one it sent, the
/// sent form for one it read.
#[derive(Default)]
pub struct Crossed {
    /// By the storage of the thread's sequence.
    by_local: HashMap<(usize, Range<usize>), Pair>,
    /// By the storage of the sent form.
    by_sent: HashMap<usize, Pair>,
    /// How many pairs there may be before those that are gone are
    /// looked for.
    sweep_at: usize,
}

/// A sequence of the thread and its sent form. The one the pair was
/// made from is not kept alive, the other is, so neither address is
/// given to another sequence while the pair is here.
#[derive(Clone)]
enum Pair {
    /// The thread sent its sequence.
    Sent(SequenceIdentity, SentSequence),
    /// The thread read the sent form.
    Read(Weak<[SentItem]>, Sequence),
}

impl Pair {
    fn lives(&self) -> bool {
        match self {
            Pair::Sent(local, _) => local.lives(),
            Pair::Read(sent, _) => sent.strong_count() > 0,
        }
    }

    fn sent(&self) -> Option<SentSequence> {
        match self {
            Pair::Sent(_, sent) => Some(sent.clone()),
            Pair::Read(sent, _) => Some(SentSequence(Some(sent.upgrade()?))),
        }
    }

    fn local(&self) -> Option<Sequence> {
        match self {
            Pair::Sent(local, _) => local.sequence(),
            Pair::Read(_, local) => Some(local.clone()),
        }
    }
}

impl Crossed {
    /// The sent form of `local`, if the thread sent it or read it from
    /// one that still lives.
    pub fn sent(&self, local: &Sequence) -> Option<SentSequence> {
        let pair = self.by_local.get(&local.storage()?)?;
        pair.lives().then(|| pair.sent()).flatten()
    }

    /// The thread's sequence for `sent`, if it read it or made it of a
    /// sequence that still lives.
    pub fn local(&self, sent: &SentSequence) -> Option<Sequence> {
        let pair = self.by_sent.get(&address(&**sent.0.as_ref()?))?;
        pair.lives().then(|| pair.local()).flatten()
    }

    fn keep(&mut self, local: &Sequence, sent: &SentSequence, pair: Pair) {
        let (Some(at), Some(items)) = (local.storage(), &sent.0) else {
            return;
        };
        if self.by_local.len() >= self.sweep_at.max(64) {
            self.by_local.retain(|_, pair| pair.lives());
            self.by_sent.retain(|_, pair| pair.lives());
            self.sweep_at = self.by_local.len() * 2;
        }
        self.by_local.insert(at, pair.clone());
        self.by_sent.insert(address(&**items), pair);
    }
}

impl std::fmt::Debug for Crossed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Crossed")
            .field("sequences", &self.by_local.len())
            .finish_non_exhaustive()
    }
}

/// Where `part` is, to tell it from other storage.
fn address<P: ?Sized>(part: &P) -> usize {
    std::ptr::from_ref(part).cast::<()>().addr()
}

/// The storage behind `shared`, if anything else holds it too.
fn held_elsewhere<P: ?Sized>(shared: &Arc<P>) -> Option<usize> {
    (Arc::strong_count(shared) > 1).then(|| address(&**shared))
}

/// A node, as it crosses threads: its tree and its key in it.
///
/// Equality, hashing and order are those of the node
/// ([`NodeHandle`]): identity and document order.
#[derive(Clone, Debug)]
pub struct SentNode {
    tree: Arc<dyn TreeSource>,
    key: NodeKey,
}

impl SentNode {
    /// The node `key` of `tree`.
    pub fn new(tree: Arc<dyn TreeSource>, key: NodeKey) -> Self {
        SentNode { tree, key }
    }

    /// The tree the node belongs to.
    pub fn tree(&self) -> &Arc<dyn TreeSource> {
        &self.tree
    }

    /// The node's key within its tree.
    pub fn key(&self) -> NodeKey {
        self.key
    }

    /// The node, for the thread that calls this. A thread that reads
    /// many nodes of one tree takes its hold on the tree once.
    pub fn to_local(&self) -> NodeHandle {
        NodeHandle::of(&self.tree, self.key)
    }
}

impl SentNode {
    fn at(&self) -> crate::node::At<'_> {
        crate::node::At(self.tree.as_ref(), self.key)
    }
}

impl PartialEq for SentNode {
    fn eq(&self, other: &Self) -> bool {
        self.at().is(other.at())
    }
}

impl Eq for SentNode {}

impl std::hash::Hash for SentNode {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.at().hash(state);
    }
}

impl Ord for SentNode {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.at().order(other.at())
    }
}

impl PartialOrd for SentNode {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq<NodeHandle> for SentNode {
    fn eq(&self, other: &NodeHandle) -> bool {
        self.at().is(other.at())
    }
}

impl NodeHandle {
    /// The node in the form that crosses threads.
    pub fn to_sent(&self) -> SentNode {
        SentNode {
            tree: Arc::clone(self.tree()),
            key: self.key(),
        }
    }
}

/// An item, as it crosses threads.
#[derive(Clone, Debug)]
pub enum SentItem {
    /// An atomic value.
    Atomic(AtomicValue),
    /// A node.
    Node(SentNode),
    /// A function item other than a map or an array.
    Function(crate::function::SentFunction),
    /// A map.
    Map(SentMap),
    /// An array.
    Array(SentArray),
}

impl SentItem {
    /// The item, for the thread that calls this.
    pub fn to_local(&self) -> Item {
        self.to_local_in(&mut Reading::new())
    }

    /// As [`SentItem::to_local`], as part of `reading`.
    pub fn to_local_in<'a>(&'a self, reading: &mut Reading<'a>) -> Item {
        match self {
            SentItem::Atomic(a) => Item::Atomic(a.clone()),
            SentItem::Node(n) => Item::Node(n.to_local()),
            SentItem::Function(f) => Item::Function(f.to_local_in(reading)),
            SentItem::Map(m) => Item::Map(m.to_local_in(reading)),
            SentItem::Array(a) => Item::Array(a.to_local_in(reading)),
        }
    }
}

impl Item {
    /// The item in the form that crosses threads.
    pub fn to_sent(&self) -> SentItem {
        self.to_sent_in(&mut Sending::new())
    }

    /// As [`Item::to_sent`], as part of `sending`.
    pub fn to_sent_in<'a>(&'a self, sending: &mut Sending<'a>) -> SentItem {
        match self {
            Item::Atomic(a) => SentItem::Atomic(a.clone()),
            Item::Node(n) => SentItem::Node(n.to_sent()),
            Item::Function(f) => SentItem::Function(f.to_sent_in(sending)),
            Item::Map(m) => SentItem::Map(m.to_sent_in(sending)),
            Item::Array(a) => SentItem::Array(a.to_sent_in(sending)),
        }
    }
}

/// A sequence, as it crosses threads. Cloning shares the items.
#[derive(Clone, Debug, Default)]
pub struct SentSequence(Option<Arc<[SentItem]>>);

impl SentSequence {
    /// The empty sequence.
    pub fn empty() -> Self {
        SentSequence(None)
    }

    /// The number of items.
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |items| items.len())
    }

    /// Returns `true` for the empty sequence.
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// The items.
    pub fn as_slice(&self) -> &[SentItem] {
        self.0.as_deref().unwrap_or(&[])
    }

    /// The sequence, for the thread that calls this.
    pub fn to_local(&self) -> Sequence {
        self.to_local_in(&mut Reading::new())
    }

    /// As [`SentSequence::to_local`], as part of `reading`.
    pub fn to_local_in<'a>(&'a self, reading: &mut Reading<'a>) -> Sequence {
        let Some(items) = &self.0 else {
            return Sequence::empty();
        };
        if let Some(crossed) = reading.crossed {
            if let Some(local) = crossed.borrow().local(self) {
                return local;
            }
            let local: Sequence = items.iter().map(|i| i.to_local_in(reading)).collect();
            let pair = Pair::Read(Arc::downgrade(items), local.clone());
            crossed.borrow_mut().keep(&local, self, pair);
            return local;
        }
        let shared = held_elsewhere(items);
        if let Some(at) = shared
            && let Some(read) = reading.seen.as_ref().and_then(|s| s.sequences.get(&at))
        {
            return read.clone();
        }
        let local: Sequence = items.iter().map(|i| i.to_local_in(reading)).collect();
        if let Some(at) = shared {
            reading.seen().sequences.insert(at, local.clone());
        }
        local
    }
}

impl FromIterator<SentItem> for SentSequence {
    fn from_iter<I: IntoIterator<Item = SentItem>>(iter: I) -> Self {
        let items: Arc<[SentItem]> = iter.into_iter().collect();
        SentSequence((!items.is_empty()).then_some(items))
    }
}

impl Sequence {
    /// The sequence in the form that crosses threads.
    pub fn to_sent(&self) -> SentSequence {
        self.to_sent_in(&mut Sending::new())
    }

    /// As [`Sequence::to_sent`], as part of `sending`.
    pub fn to_sent_in<'a>(&'a self, sending: &mut Sending<'a>) -> SentSequence {
        if let Some(crossed) = sending.crossed
            && let Some(identity) = self.identity()
        {
            if let Some(sent) = crossed.borrow().sent(self) {
                return sent;
            }
            let sent: SentSequence = self.iter().map(|i| i.to_sent_in(sending)).collect();
            let pair = Pair::Sent(identity, sent.clone());
            crossed.borrow_mut().keep(self, &sent, pair);
            return sent;
        }
        let shared = self.shared_storage();
        if let Some(at) = &shared
            && let Some(sent) = sending.seen.as_ref().and_then(|s| s.sequences.get(at))
        {
            return sent.clone();
        }
        let sent: SentSequence = self.iter().map(|i| i.to_sent_in(sending)).collect();
        if let Some(at) = shared {
            sending.seen().sequences.insert(at, sent.clone());
        }
        sent
    }
}

/// A map, as it crosses threads: its entries in their order.
///
/// A large one is not copied by the thread that reads it
/// ([`SentMap::to_local`]): that thread's map reads the entries here,
/// and finds a key by a table of the keys' places that the first thread
/// to look a key up makes for all of them.
#[derive(Clone, Debug, Default)]
pub struct SentMap(Arc<Entries>);

#[derive(Debug, Default)]
struct Entries {
    entries: Box<[(AtomicValue, SentSequence)]>,
    /// The place of each key in `entries`.
    places: OnceLock<HashMap<MapKey, usize>>,
}

impl SentMap {
    /// The number of entries.
    pub fn len(&self) -> usize {
        self.0.entries.len()
    }

    /// Returns `true` if the map has no entries.
    pub fn is_empty(&self) -> bool {
        self.0.entries.is_empty()
    }

    /// The entries in their order.
    pub(crate) fn entries(&self) -> &[(AtomicValue, SentSequence)] {
        &self.0.entries
    }

    /// The place of the entry for `key` in [`Self::entries`], if there
    /// is one.
    pub(crate) fn place(&self, key: &MapKey) -> Option<usize> {
        let places = self.0.places.get_or_init(|| {
            let entries = self.0.entries.iter().enumerate();
            entries
                .map(|(at, (key, _))| (MapKey::new(key.clone()), at))
                .collect()
        });
        places.get(key).copied()
    }

    /// The map, for the thread that calls this.
    pub fn to_local(&self) -> XdmMap {
        self.to_local_in(&mut Reading::new())
    }

    /// As [`SentMap::to_local`], as part of `reading`.
    pub fn to_local_in<'a>(&'a self, reading: &mut Reading<'a>) -> XdmMap {
        let shared = held_elsewhere(&self.0);
        if let Some(at) = shared
            && let Some(read) = reading.seen.as_ref().and_then(|s| s.maps.get(&at))
        {
            return read.clone();
        }
        let local: XdmMap = if self.len() > crate::map::SMALL {
            // Read where it is: the reader makes values of the entries
            // it reads, when it reads them.
            XdmMap::far(self.clone())
        } else {
            let entries = self.0.entries.iter();
            entries
                .map(|(key, value)| (key.clone(), value.to_local_in(reading)))
                .collect()
        };
        if let Some(at) = shared {
            reading.seen().maps.insert(at, local.clone());
        }
        local
    }
}

impl XdmMap {
    /// The map in the form that crosses threads.
    pub fn to_sent(&self) -> SentMap {
        self.to_sent_in(&mut Sending::new())
    }

    /// As [`XdmMap::to_sent`], as part of `sending`.
    pub fn to_sent_in<'a>(&'a self, sending: &mut Sending<'a>) -> SentMap {
        if let Some(sent) = self.as_far() {
            // Read from this form and not changed since.
            return sent.clone();
        }
        let shared = self.shared_storage();
        if let Some(at) = shared
            && let Some(sent) = sending.seen.as_ref().and_then(|s| s.maps.get(&at))
        {
            return sent.clone();
        }
        let entries = self
            .iter()
            .map(|(key, value)| (key.clone(), value.to_sent_in(sending)))
            .collect();
        let sent = SentMap(Arc::new(Entries {
            entries,
            places: OnceLock::new(),
        }));
        if let Some(at) = shared {
            sending.seen().maps.insert(at, sent.clone());
        }
        sent
    }
}

/// An array, as it crosses threads: its members in their order.
#[derive(Clone, Debug, Default)]
pub struct SentArray(Arc<[SentSequence]>);

impl SentArray {
    /// The number of members.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the array has no members.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The array, for the thread that calls this.
    pub fn to_local(&self) -> XdmArray {
        self.to_local_in(&mut Reading::new())
    }

    /// As [`SentArray::to_local`], as part of `reading`.
    pub fn to_local_in<'a>(&'a self, reading: &mut Reading<'a>) -> XdmArray {
        let shared = held_elsewhere(&self.0);
        if let Some(at) = shared
            && let Some(read) = reading.seen.as_ref().and_then(|s| s.arrays.get(&at))
        {
            return read.clone();
        }
        let local: XdmArray = self.0.iter().map(|m| m.to_local_in(reading)).collect();
        if let Some(at) = shared {
            reading.seen().arrays.insert(at, local.clone());
        }
        local
    }
}

impl XdmArray {
    /// The array in the form that crosses threads.
    pub fn to_sent(&self) -> SentArray {
        self.to_sent_in(&mut Sending::new())
    }

    /// As [`XdmArray::to_sent`], as part of `sending`.
    pub fn to_sent_in<'a>(&'a self, sending: &mut Sending<'a>) -> SentArray {
        let shared = self.shared_storage();
        if let Some(at) = shared
            && let Some(sent) = sending.seen.as_ref().and_then(|s| s.arrays.get(&at))
        {
            return sent.clone();
        }
        let sent = SentArray(
            self.members()
                .iter()
                .map(|m| m.to_sent_in(sending))
                .collect(),
        );
        if let Some(at) = shared {
            sending.seen().arrays.insert(at, sent.clone());
        }
        sent
    }
}

impl SentFunction {
    /// The function item, for the thread that calls this.
    pub fn to_local(&self) -> FunctionItem {
        self.to_local_in(&mut Reading::new())
    }

    /// As [`SentFunction::to_local`], as part of `reading`.
    pub fn to_local_in<'a>(&'a self, reading: &mut Reading<'a>) -> FunctionItem {
        let shared = self.shared_storage();
        if let Some(at) = shared
            && let Some(read) = reading.seen.as_ref().and_then(|s| s.functions.get(&at))
        {
            return read.clone();
        }
        let local = self.read(reading);
        if let Some(at) = shared {
            reading.seen().functions.insert(at, local.clone());
        }
        local
    }
}

impl FunctionItem {
    /// The function item in the form that crosses threads.
    pub fn to_sent(&self) -> SentFunction {
        self.to_sent_in(&mut Sending::new())
    }

    /// As [`FunctionItem::to_sent`], as part of `sending`.
    pub fn to_sent_in<'a>(&'a self, sending: &mut Sending<'a>) -> SentFunction {
        let shared = self.shared_storage();
        if let Some(at) = shared
            && let Some(sent) = sending.seen.as_ref().and_then(|s| s.functions.get(&at))
        {
            return sent.clone();
        }
        let sent = self.send(sending);
        if let Some(at) = shared {
            sending.seen().functions.insert(at, sent.clone());
        }
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The forms here are what may cross threads, whatever a value of
    /// one thread holds.
    #[test]
    fn the_sent_forms_cross_threads() {
        fn crosses<T: Send + Sync>() {}
        crosses::<SentNode>();
        crosses::<SentItem>();
        crosses::<SentSequence>();
        crosses::<SentMap>();
        crosses::<SentArray>();
        crosses::<SentFunction>();
    }

    fn numbers(n: i64) -> Sequence {
        (1..=n)
            .map(|n| Item::Atomic(AtomicValue::integer(n)))
            .collect()
    }

    /// Whether two sequences are one storage.
    fn one_storage(a: &Sequence, b: &Sequence) -> bool {
        a.identity().is_some_and(|a| a.is(b))
    }

    /// What a value holds in several places is one thing on the other
    /// side too: a sequence, a map, an array, a function item.
    #[test]
    fn what_a_value_holds_twice_is_sent_once() {
        let long = numbers(50);
        let mut map = XdmMap::new();
        map.insert(AtomicValue::string("k"), long.clone());
        let array = XdmArray::from(vec![long.clone(), long.clone()]);
        let function = FunctionItem::new(None, 0, std::rc::Rc::new(()));
        let all: Sequence = [
            Item::Array(array.clone()),
            Item::Map(map.clone()),
            Item::Map(map),
            Item::Array(array),
            Item::Function(function.clone()),
            Item::Function(function),
        ]
        .into_iter()
        .collect();
        let back = all.to_sent().to_local();
        let (Some(Item::Array(a)), Some(Item::Map(m)), Some(Item::Map(m2)), Some(Item::Array(a2))) =
            (back.get(0), back.get(1), back.get(2), back.get(3))
        else {
            panic!("the items come back as what they were");
        };
        let key = AtomicValue::string("k");
        let (Some(first), Some(second), Some(in_map), Some(in_other)) =
            (a.get(0), a.get(1), m.get(&key), m2.get(&key))
        else {
            panic!("the members and entries come back");
        };
        assert_eq!(first, &long);
        assert!(one_storage(first, second));
        assert!(one_storage(first, in_map));
        assert!(one_storage(first, in_other));
        assert!(a2.get(0).is_some_and(|again| one_storage(first, again)));
        // The two function items are clones of one item, as they were;
        // a second reading makes another item.
        assert_eq!(back.get(4), back.get(5));
        assert_ne!(back.get(4), all.get(4));
        // Without anything held twice nothing is remembered.
        let three = numbers(3);
        let mut sending = Sending::new();
        let _ = three.to_sent_in(&mut sending);
        assert!(sending.seen.is_none());
    }

    /// A thread that keeps what crosses sends a long sequence once and
    /// reads it once, and knows either form by the other.
    #[test]
    fn a_thread_that_keeps_what_crosses_sends_and_reads_a_sequence_once() {
        let here = RefCell::new(Crossed::default());
        let there = RefCell::new(Crossed::default());
        let long = numbers(40);
        let sent = long.to_sent_in(&mut Sending::with(&here));
        let again = long.clone().to_sent_in(&mut Sending::with(&here));
        assert!(std::ptr::eq(sent.as_slice(), again.as_slice()));
        // The other side: one sequence however often the form is read,
        // and the form it was read from when it is sent on.
        let read = sent.to_local_in(&mut Reading::with(&there));
        let read_again = again.to_local_in(&mut Reading::with(&there));
        assert_eq!(read, long);
        assert!(one_storage(&read, &read_again));
        let sent_on = read.to_sent_in(&mut Sending::with(&there));
        assert!(std::ptr::eq(sent.as_slice(), sent_on.as_slice()));
        // Back where it came from it is the sequence it was made of.
        let back = sent_on.to_local_in(&mut Reading::with(&here));
        assert!(one_storage(&back, &long));
        // A part of the sequence is another sequence.
        let part = long.subsequence(0, 10);
        let sent_part = part.to_sent_in(&mut Sending::with(&here));
        assert_eq!(sent_part.len(), 10);
        // Single items and the empty sequence are not kept.
        let before = here.borrow().by_local.len();
        let _ = numbers(1).to_sent_in(&mut Sending::with(&here));
        let _ = Sequence::empty().to_sent_in(&mut Sending::with(&here));
        assert_eq!(here.borrow().by_local.len(), before);
    }

    /// Nothing lives longer for having crossed: a pair is forgotten when
    /// the side it was made from is gone.
    #[test]
    fn what_crossed_is_forgotten_when_it_is_gone() {
        let here = RefCell::new(Crossed::default());
        let there = RefCell::new(Crossed::default());
        let kept = numbers(5);
        let kept_sent = kept.to_sent_in(&mut Sending::with(&here));
        let kept_read = kept_sent.to_local_in(&mut Reading::with(&there));
        for n in 0..1000 {
            let gone = numbers(2 + n % 7);
            let sent = gone.to_sent_in(&mut Sending::with(&here));
            let _ = sent.to_local_in(&mut Reading::with(&there));
        }
        assert!(here.borrow().by_local.len() < 200);
        assert!(here.borrow().by_sent.len() < 200);
        assert!(there.borrow().by_local.len() < 200);
        assert!(there.borrow().by_sent.len() < 200);
        // What is still held is still known.
        let again = kept.to_sent_in(&mut Sending::with(&here));
        assert!(std::ptr::eq(kept_sent.as_slice(), again.as_slice()));
        let read_again = again.to_local_in(&mut Reading::with(&there));
        assert!(one_storage(&kept_read, &read_again));
        // Once the sequence is gone, its sent form no longer finds one.
        drop((kept, again));
        assert!(here.borrow().local(&kept_sent).is_none());
    }

    #[test]
    fn atomic_values_maps_and_arrays_come_back_as_they_were() {
        let text = |s: &str| Sequence::one(AtomicValue::string(s));
        let numbers: Sequence = (1..=3)
            .map(|n| Item::Atomic(AtomicValue::integer(n)))
            .collect();
        let mut map = XdmMap::new();
        map.insert(AtomicValue::string("b"), numbers.clone());
        map.insert(AtomicValue::string("a"), text("x"));
        map.insert(AtomicValue::integer(7), Sequence::empty());
        let array = XdmArray::from(vec![numbers.clone(), Sequence::empty(), text("y")]);
        let all: Sequence = [
            Item::Map(map.clone()),
            Item::Array(array.clone()),
            Item::Atomic(AtomicValue::boolean(true)),
        ]
        .into_iter()
        .collect();

        let sent = all.to_sent();
        assert_eq!(sent.len(), 3);
        let back = std::thread::scope(|threads| {
            // Read on another thread, and sent back from it.
            threads
                .spawn(|| sent.to_local().to_sent())
                .join()
                .map(|sent| sent.to_local())
        })
        .expect("the reading thread ends");
        assert_eq!(back, all);
        let Some(Item::Map(back_map)) = back.get(0) else {
            panic!("a map comes back as a map");
        };
        // The entries keep their order.
        let keys: Vec<_> = back_map.keys().cloned().collect();
        let before: Vec<_> = map.keys().cloned().collect();
        assert_eq!(keys, before);

        assert!(Sequence::empty().to_sent().is_empty());
        assert!(SentSequence::empty().to_local().is_empty());
        assert_eq!(text("z").to_sent().to_local(), text("z"));
    }

    /// A map of `n` entries: the key `k` (an integer) has the numbers
    /// from 1 to `k % 4`.
    fn table(n: i64) -> XdmMap {
        (0..n)
            .map(|k| (AtomicValue::integer(k), numbers(k % 4)))
            .collect()
    }

    /// A large map is not copied by the thread that reads it: it is
    /// read where it is kept, and is the same map to look at.
    #[test]
    fn a_large_map_is_read_where_it_is_kept() {
        let map = table(100);
        let sent = map.to_sent();
        let far = sent.to_local();
        assert!(far.as_far().is_some());
        // A small one is read whole, as it costs less than a table.
        assert!(table(32).to_sent().to_local().as_far().is_none());

        assert_eq!(far.len(), 100);
        assert!(!far.is_empty());
        for k in 0..100 {
            assert_eq!(far.get(&AtomicValue::integer(k)), Some(&numbers(k % 4)));
        }
        // A key is found as in any map: by `op:same-key`.
        assert_eq!(far.get(&AtomicValue::double(7.0)), Some(&numbers(3)));
        assert_eq!(far.get(&AtomicValue::integer(100)), None);
        assert_eq!(far.get(&AtomicValue::string("7")), None);
        assert!(far.contains_key(&AtomicValue::integer(99)));
        // An entry read twice is one value of the reader.
        let long = AtomicValue::integer(3);
        assert!(
            far.get(&long)
                .zip(far.get(&long))
                .is_some_and(|(once, again)| one_storage(once, again))
        );

        // The entries in their order, and equal to the map it was.
        let keys: Vec<_> = far.keys().cloned().collect();
        let before: Vec<_> = map.keys().cloned().collect();
        assert_eq!(keys, before);
        let values: Vec<_> = far.iter().map(|(_, v)| v.clone()).collect();
        let values_before: Vec<_> = map.iter().map(|(_, v)| v.clone()).collect();
        assert_eq!(values, values_before);
        assert_eq!(far.iter().len(), 100);
        assert_eq!(far, map);
        assert_eq!(map, far);
        assert_ne!(far, table(101));

        // Sent on, it is the form it was read from.
        assert!(Arc::ptr_eq(&far.to_sent().0, &sent.0));
        // And read on another thread it is the same map.
        let there = std::thread::scope(|threads| {
            threads
                .spawn(|| {
                    let far = sent.to_local();
                    let seven = far.get(&AtomicValue::integer(7)).map(Sequence::len);
                    (seven, far.len(), far.to_sent())
                })
                .join()
        })
        .expect("the reading thread ends");
        assert_eq!((there.0, there.1), (Some(3), 100));
        assert_eq!(there.2.to_local(), map);
    }

    /// A map read where it is kept becomes a map of the thread when it
    /// is changed, with every entry in its place; the map it was read
    /// from, and other holders of it, see no change.
    #[test]
    fn a_map_read_where_it_is_kept_is_changed_as_any_map() {
        let map = table(100);
        let far = map.to_sent().to_local();
        let seven = AtomicValue::integer(7);
        let _ = far.get(&seven);

        let mut put = far.clone();
        put.insert(AtomicValue::double(7.0), numbers(9));
        put.insert(AtomicValue::string("new"), Sequence::empty());
        assert!(put.as_far().is_none());
        assert_eq!(put.len(), 101);
        assert_eq!(put.get(&seven), Some(&numbers(9)));
        let mut expected = map.clone();
        expected.insert(AtomicValue::double(7.0), numbers(9));
        expected.insert(AtomicValue::string("new"), Sequence::empty());
        let keys: Vec<_> = put.keys().cloned().collect();
        let expected_keys: Vec<_> = expected.keys().cloned().collect();
        assert_eq!(keys, expected_keys);
        assert_eq!(put, expected);

        let mut removed = far.clone();
        assert_eq!(removed.remove(&seven), Some(numbers(3)));
        assert_eq!(removed.remove(&seven), None);
        assert_eq!(removed.remove(&AtomicValue::integer(500)), None);
        assert_eq!(removed.len(), 99);
        let keys: Vec<_> = removed.keys().cloned().collect();
        let mut expected = map.clone();
        expected.remove(&seven);
        let expected_keys: Vec<_> = expected.keys().cloned().collect();
        assert_eq!(keys, expected_keys);
        assert_eq!(removed, expected);

        // The map that was read is as it was.
        assert!(far.as_far().is_some());
        assert_eq!(far, map);
        // A removal that finds nothing changes nothing.
        let mut same = far.clone();
        assert_eq!(same.remove(&AtomicValue::integer(500)), None);
        assert!(same.as_far().is_some());
    }
}
