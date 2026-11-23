//! `fn:random-number-generator` (Functions and Operators 3.1, section
//! 17.3): a map with a random `number`, a `next` function that gives the
//! next generator, and a `permute` function that shuffles a sequence.
//!
//! The generator is deterministic, as the specification requires: the same
//! seed gives the same numbers. Without a seed the query's current
//! date and time is the seed, so every call in one query agrees. The
//! numbers come from SplitMix64, which is fast and statistically sound but
//! not meant for cryptography.

use std::sync::Arc;

use urdr_xdm::{AtomicValue, FunctionItem, Item, QName, Sequence, XdmMap};
use urdr_xq_plan::Span;

use crate::eval::{Cx, R, atomize_all};
use crate::functions::Callable;

/// Runs `fn:random-number-generator`.
pub(crate) fn generator(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let seed = match args.first() {
        Some(a) => {
            let atoms = atomize_all(Box::new(a.iter().cloned().map(Ok)), span)?;
            match atoms.as_slice() {
                [] => None,
                [v] => Some(hash(&format!(
                    "{}\u{0}{}",
                    v.type_annotation().local_name(),
                    urdr_xsd_types::to_string(v)
                ))),
                _ => {
                    return Err(crate::DynamicError::w3c(
                        "XPTY0004",
                        "the seed must be at most one atomic value",
                        span,
                    ));
                }
            }
        }
        None => None,
    };
    let seed = seed.unwrap_or_else(|| hash(&format!("{:?}", cx.q.now().ok())));
    Ok(vec![Item::Map(state_map(seed))])
}

/// The generator map for one state.
pub(crate) fn state_map(state: u64) -> XdmMap {
    let (value, _) = next(state);
    // 53 random bits make a double in [0, 1).
    #[allow(clippy::cast_precision_loss)]
    let number = (value >> 11) as f64 / (1u64 << 53) as f64;
    let mut m = XdmMap::new();
    m.insert(
        AtomicValue::string("number"),
        Sequence::one(AtomicValue::double(number)),
    );
    m.insert(
        AtomicValue::string("next"),
        Sequence::one(Item::Function(FunctionItem::new(
            None::<QName>,
            0,
            Arc::new(Callable::RandomNext(state)),
        ))),
    );
    m.insert(
        AtomicValue::string("permute"),
        Sequence::one(Item::Function(FunctionItem::new(
            None::<QName>,
            1,
            Arc::new(Callable::RandomPermute(state)),
        ))),
    );
    m
}

/// The generator after the one with `state`.
pub(crate) fn next_generator(state: u64) -> Vec<Item> {
    let (_, s) = next(state);
    vec![Item::Map(state_map(s))]
}

/// The items of `items` in a random order chosen by `state`
/// (Fisher-Yates).
pub(crate) fn permute(state: u64, mut items: Vec<Item>) -> Vec<Item> {
    let mut s = state ^ 0x9E37_79B9_7F4A_7C15;
    for i in (1..items.len()).rev() {
        let (r, n) = next(s);
        s = n;
        let bound = u64::try_from(i + 1).unwrap_or(u64::MAX);
        let j = usize::try_from(r % bound).unwrap_or(0);
        items.swap(i, j);
    }
    items
}

/// One SplitMix64 step: the output and the next state.
fn next(state: u64) -> (u64, u64) {
    let s = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = s;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31), s)
}

/// FNV-1a: a stable hash of the seed, the same on every platform and run.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
    })
}
