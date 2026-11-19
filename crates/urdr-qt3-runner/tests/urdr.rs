//! P1-03: the Urdr engine as a QT3 processor, on a small fixture catalog,
//! and the comparison code that grades its results.

#![allow(clippy::unwrap_used)] // Tests may unwrap.

use std::path::Path;

use urdr_qt3_runner::urdr::compare::{atomic_equal, deep_equal, permutation};
use urdr_qt3_runner::{Catalog, Outcome, RunOptions, Spec, UrdrProcessor, run_catalog};
use urdr_xdm::{AtomicValue, Item, Sequence};

#[test]
fn fixture_cases_grade_as_named() {
    let catalog =
        Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/engine"))
            .unwrap();
    let mut processor = UrdrProcessor::new();
    let results = run_catalog(&catalog, &RunOptions::new(Spec::XQ31), &mut processor);
    let mut checked = 0;
    for case in &results[0].cases {
        let should_fail = case.name.ends_with("-fail");
        match &case.outcome {
            Outcome::Pass => assert!(!should_fail, "{} passed", case.name),
            Outcome::Fail(why) => assert!(should_fail, "{} failed: {why}", case.name),
            other => panic!("{}: {other:?}", case.name),
        }
        checked += 1;
    }
    assert_eq!(checked, 10);
}

fn seq(items: Vec<AtomicValue>) -> Sequence {
    Sequence::from(items.into_iter().map(Item::Atomic).collect::<Vec<_>>())
}

#[test]
fn nan_equals_nan_in_checks() {
    let nan = AtomicValue::double(f64::NAN);
    assert!(atomic_equal(&nan, &nan));
    assert!(!atomic_equal(&nan, &AtomicValue::double(1.0)));
}

#[test]
fn equality_promotes_numbers_and_keeps_types_apart() {
    assert!(atomic_equal(
        &AtomicValue::integer(1),
        &AtomicValue::double(1.0)
    ));
    // Incomparable values are simply unequal, not an error.
    assert!(!atomic_equal(
        &AtomicValue::integer(1),
        &AtomicValue::string("1")
    ));
}

#[test]
fn deep_equal_and_permutation() {
    let a = seq(vec![AtomicValue::integer(1), AtomicValue::string("x")]);
    let b = seq(vec![AtomicValue::string("x"), AtomicValue::integer(1)]);
    assert!(deep_equal(&a, &a));
    assert!(!deep_equal(&a, &b));
    assert!(permutation(&a, &b));
    let c = seq(vec![AtomicValue::integer(1), AtomicValue::integer(1)]);
    let d = seq(vec![AtomicValue::integer(1), AtomicValue::integer(2)]);
    assert!(!permutation(&c, &d));
}
