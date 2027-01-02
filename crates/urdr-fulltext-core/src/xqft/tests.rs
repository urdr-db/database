use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use super::*;

fn w(s: &str) -> Selection {
    Selection::Words {
        items: vec![s.into()],
        anyall: AnyAll::Any,
        times: None,
    }
}

fn words(items: &[&str], anyall: AnyAll) -> Selection {
    Selection::Words {
        items: items.iter().map(|s| (*s).to_owned()).collect(),
        anyall,
        times: None,
    }
}

fn times(s: &str, r: Range) -> Selection {
    Selection::Words {
        items: vec![s.into()],
        anyall: AnyAll::Any,
        times: Some(r),
    }
}

fn filtered(s: Selection, f: Filter) -> Selection {
    Selection::Filtered(Box::new(s), vec![f])
}

fn and(a: Selection, b: Selection) -> Selection {
    Selection::And(vec![a, b])
}

fn with(s: Selection, patch: OptionsPatch) -> Selection {
    Selection::WithOptions(Box::new(s), patch)
}

/// Whether `s` matches `text`, what that takes counted in `meter`.
fn evaluated(text: &str, s: &Selection, meter: &Meter<'_>) -> Result<bool, XqftError> {
    let t = SearchText::of_str(text, meter)?;
    Evaluator::new(&t, meter).contains(s, &Options::default())
}

fn holds(text: &str, s: &Selection) -> bool {
    evaluated(text, s, &Meter::unlimited()).expect("no error")
}

fn error(text: &str, s: &Selection) -> XqftError {
    evaluated(text, s, &Meter::unlimited()).expect_err("an error")
}

const TEXT: &str = "Improving the usability of a web site. Usability testing \
                    helps; users test the site.";

#[test]
fn words_and_phrases() {
    assert!(holds(TEXT, &w("usability")));
    assert!(holds(TEXT, &w("WEB site")));
    assert!(!holds(TEXT, &w("site web")));
    assert!(holds(TEXT, &words(&["nothing", "users"], AnyAll::Any)));
    assert!(!holds(TEXT, &words(&["nothing", "users"], AnyAll::All)));
    assert!(holds(TEXT, &words(&["nothing users"], AnyAll::AnyWord)));
    assert!(!holds(TEXT, &words(&["nothing users"], AnyAll::AllWords)));
    assert!(holds(TEXT, &words(&["web", "site"], AnyAll::Phrase)));
    // An empty query matches nothing.
    assert!(!holds(TEXT, &w("")));
}

#[test]
fn boolean_operators() {
    assert!(holds(TEXT, &and(w("web"), w("users"))));
    assert!(!holds(TEXT, &and(w("web"), w("nothing"))));
    assert!(holds(TEXT, &Selection::Or(vec![w("nothing"), w("users")])));
    assert!(holds(TEXT, &Selection::Not(Box::new(w("nothing")))));
    assert!(!holds(TEXT, &Selection::Not(Box::new(w("users")))));
    assert!(holds(
        TEXT,
        &and(w("web"), Selection::Not(Box::new(w("nothing"))))
    ));
}

#[test]
fn mild_not() {
    // "usability" occurs outside "usability testing" too.
    let s = Selection::MildNot(Box::new(w("usability")), Box::new(w("usability testing")));
    assert!(holds(TEXT, &s));
    let s = Selection::MildNot(Box::new(w("testing")), Box::new(w("usability testing")));
    assert!(!holds(TEXT, &s));
    let s = Selection::MildNot(
        Box::new(w("web")),
        Box::new(Selection::Not(Box::new(w("users")))),
    );
    assert!(matches!(error(TEXT, &s), XqftError::Code("FTDY0017", _)));
    // Only an exclude raises the error: `ftnot` of an absent word has none.
    let s = Selection::MildNot(
        Box::new(w("web")),
        Box::new(Selection::Not(Box::new(w("x")))),
    );
    assert!(holds(TEXT, &s));
}

#[test]
fn positional_filters() {
    let web_users = and(w("web"), w("users"));
    assert!(holds(
        TEXT,
        &filtered(web_users.clone(), Filter::Window(6, Unit::Words))
    ));
    assert!(!holds(
        TEXT,
        &filtered(web_users.clone(), Filter::Window(5, Unit::Words))
    ));
    assert!(holds(
        TEXT,
        &filtered(
            web_users.clone(),
            Filter::Distance(Range::Exactly(4), Unit::Words)
        )
    ));
    assert!(!holds(
        TEXT,
        &filtered(
            web_users.clone(),
            Filter::Distance(Range::AtMost(3), Unit::Words)
        )
    ));
    assert!(holds(TEXT, &filtered(web_users.clone(), Filter::Ordered)));
    assert!(!holds(
        TEXT,
        &filtered(and(w("users"), w("web")), Filter::Ordered)
    ));
    let different = Filter::Scope {
        same: false,
        paragraph: false,
    };
    let same = Filter::Scope {
        same: true,
        paragraph: false,
    };
    assert!(holds(TEXT, &filtered(web_users.clone(), different)));
    assert!(!holds(TEXT, &filtered(web_users, same)));
    assert!(holds(TEXT, &filtered(and(w("users"), w("site")), same)));
}

#[test]
fn content() {
    assert!(holds(
        TEXT,
        &filtered(w("improving"), Filter::Content(Content::AtStart))
    ));
    assert!(!holds(
        TEXT,
        &filtered(w("usability"), Filter::Content(Content::AtStart))
    ));
    assert!(holds(
        TEXT,
        &filtered(w("the site"), Filter::Content(Content::AtEnd))
    ));
    let entire = Filter::Content(Content::EntireContent);
    assert!(holds("web site", &filtered(w("web site"), entire)));
    assert!(holds(
        "web site",
        &filtered(and(w("web"), w("site")), entire)
    ));
    assert!(!holds("web site now", &filtered(w("web site"), entire)));
}

#[test]
fn occurs_times() {
    // "usability" twice, "site" twice, "web" once.
    assert!(holds(TEXT, &times("usability", Range::Exactly(2))));
    assert!(!holds(TEXT, &times("usability", Range::Exactly(1))));
    assert!(holds(TEXT, &times("usability", Range::AtLeast(2))));
    assert!(!holds(TEXT, &times("usability", Range::AtLeast(3))));
    assert!(holds(TEXT, &times("web", Range::AtMost(1))));
    assert!(!holds(TEXT, &times("site", Range::AtMost(1))));
    assert!(holds(TEXT, &times("nothing", Range::AtMost(1))));
    assert!(holds(TEXT, &times("site", Range::FromTo(1, 3))));
    assert!(!holds(TEXT, &times("site", Range::FromTo(3, 1))));
    // Inside a window only the occurrences in it count.
    assert!(holds(
        TEXT,
        &filtered(
            times("usability", Range::Exactly(1)),
            Filter::Window(3, Unit::Words)
        )
    ));
    let not = Selection::Words {
        items: vec![],
        anyall: AnyAll::Any,
        times: None,
    };
    let s = Selection::Not(Box::new(not));
    assert!(holds(TEXT, &s));
}

#[test]
fn match_options() {
    let sensitive = OptionsPatch {
        case: Some(Case::Sensitive),
        ..OptionsPatch::default()
    };
    assert!(holds(TEXT, &with(w("Usability"), sensitive.clone())));
    assert!(!holds(TEXT, &with(w("USABILITY"), sensitive)));
    let upper = OptionsPatch {
        case: Some(Case::Uppercase),
        ..OptionsPatch::default()
    };
    assert!(!holds(TEXT, &with(w("web"), upper)));
    let stemming = OptionsPatch {
        stemming: Some(true),
        ..OptionsPatch::default()
    };
    assert!(holds(TEXT, &with(w("improves"), stemming.clone())));
    assert!(holds(TEXT, &with(w("tests"), stemming)));
    assert!(!holds(TEXT, &w("improves")));
    let diacritics = OptionsPatch {
        diacritics_sensitive: Some(true),
        ..OptionsPatch::default()
    };
    assert!(holds("Un café", &w("cafe")));
    assert!(!holds("Un café", &with(w("cafe"), diacritics)));
}

#[test]
fn wildcards() {
    let wild = OptionsPatch {
        wildcards: Some(true),
        ..OptionsPatch::default()
    };
    assert!(holds(TEXT, &with(w("improv.*"), wild.clone())));
    assert!(holds(TEXT, &with(w("us.{4,8}ty"), wild.clone())));
    assert!(!holds(TEXT, &with(w("us.{1,3}ty"), wild.clone())));
    assert!(holds(TEXT, &with(w("web s.te"), wild.clone())));
    assert!(!holds(TEXT, &w("improv.*")));
    assert!(matches!(
        error(TEXT, &with(w("a.{3,1}"), wild)),
        XqftError::Code("FTDY0020", _)
    ));
}

#[test]
fn stop_words() {
    let stop: HashSet<String> = ["the", "a"].iter().map(|s| (*s).to_owned()).collect();
    let patch = OptionsPatch {
        stop_words: Some(Some(Arc::new(stop))),
        ..OptionsPatch::default()
    };
    // A stop word in the query matches any one word.
    assert!(holds(TEXT, &with(w("usability of the web"), patch.clone())));
    assert!(!holds(TEXT, &w("usability of the web")));
    assert!(!holds(TEXT, &with(w("usability the web"), patch)));
}

#[test]
fn thesaurus() {
    let mut t = Thesaurus::new();
    t.add(
        "web site",
        vec![Synonym {
            term: "website".into(),
            relationships: vec!["UF".into()],
        }],
    );
    t.add(
        "users",
        vec![Synonym {
            term: "people".into(),
            relationships: vec!["BT".into()],
        }],
    );
    let refs = vec![ThesaurusRef {
        thesaurus: Arc::new(t),
        relationship: None,
        min_levels: 0,
        max_levels: u64::MAX,
    }];
    let patch = OptionsPatch {
        thesauri: Some(Some(Arc::new(refs))),
        ..OptionsPatch::default()
    };
    assert!(holds(
        "Visit our website",
        &with(w("web site"), patch.clone())
    ));
    assert!(!holds("Visit our website", &w("web site")));
    assert!(holds("Some people", &with(w("users"), patch.clone())));
    assert!(holds("Some users", &with(w("users"), patch)));
}

#[test]
fn too_many_matches() {
    let text = "a ".repeat(400);
    let s = and(and(w("a"), w("a")), w("a"));
    assert_eq!(error(&text, &s), XqftError::TooManyMatches);
}

/// Limits that stop an evaluation after some checks, or past some bytes.
struct Budget {
    checks: Cell<usize>,
    bytes: usize,
    most: Cell<usize>,
    now: Cell<usize>,
}

impl Budget {
    fn new(checks: usize, bytes: usize) -> Budget {
        Budget {
            checks: Cell::new(checks),
            bytes,
            most: Cell::new(0),
            now: Cell::new(0),
        }
    }
}

impl Limits for Budget {
    fn check(&self) -> Result<(), Stopped> {
        let left = self.checks.get().checked_sub(1).ok_or(Stopped)?;
        self.checks.set(left);
        Ok(())
    }

    fn hold(&self, bytes: usize) -> Result<(), Stopped> {
        self.now.set(bytes);
        self.most.set(self.most.get().max(bytes));
        if bytes > self.bytes {
            return Err(Stopped);
        }
        Ok(())
    }
}

const MIB: usize = 1024 * 1024;

fn with_wildcards(s: Selection) -> Selection {
    with(
        s,
        OptionsPatch {
            wildcards: Some(true),
            ..OptionsPatch::default()
        },
    )
}

#[test]
fn what_takes_long_is_stopped() {
    let many = "a ".repeat(50_000);
    let phrase = format!("{}b", "a ".repeat(25_000));
    let word = "a".repeat(50_000);
    let pattern = format!("{}b", ".*a".repeat(25_000));
    let not_in = Selection::MildNot(
        Box::new(w("a")),
        Box::new(filtered(w("a"), Filter::Content(Content::AtStart))),
    );
    let all_in = Selection::MildNot(Box::new(w("a")), Box::new(w("a")));
    for (name, text, s) in [
        ("a long phrase", &many, w(&phrase)),
        ("a long pattern", &word, with_wildcards(w(&pattern))),
        ("a long 'not in'", &many, all_in),
    ] {
        // Enough for the text and its keys, far from enough for the rest.
        let budget = Budget::new(1_000, usize::MAX);
        assert_eq!(
            evaluated(text, &s, &Meter::new(&budget)),
            Err(XqftError::Stopped),
            "{name}"
        );
    }
    // The same text with less to do is done within as many checks.
    let budget = Budget::new(1_000, usize::MAX);
    assert_eq!(evaluated(&many, &not_in, &Meter::new(&budget)), Ok(true));
}

#[test]
fn what_takes_much_memory_is_stopped() {
    let many = "a ".repeat(20_000);
    let a_lot = "a ".repeat(MIB);
    let any = words(&vec!["a"; 1_000], AnyAll::Any);
    let exclude = and(w("c"), Selection::Not(Box::new(w("a"))));
    let windows = filtered(exclude, Filter::Window(90_000, Unit::Words));
    let mut text = many.clone();
    text.insert_str(0, "c ");
    for (name, text, s) in [
        // Every way with everything that must not occur: 20,000 times
        // 20,000 string matches.
        ("exactly", &many, times("a", Range::Exactly(1))),
        ("at most", &many, times("a", Range::AtMost(1))),
        ("at least", &many, times("a", Range::AtLeast(19_999))),
        ("any", &many, any),
        ("window", &text, windows),
        ("the text", &a_lot, w("b")),
        ("the query", &"a".to_owned(), w(&a_lot)),
        (
            "a pattern",
            &"a".to_owned(),
            with_wildcards(w(&".".repeat(2 * MIB))),
        ),
    ] {
        let budget = Budget::new(usize::MAX, 32 * MIB);
        assert_eq!(
            evaluated(text, &s, &Meter::new(&budget)),
            Err(XqftError::Stopped),
            "{name}"
        );
        // It was stopped before it took much more.
        assert!(budget.most.get() < 64 * MIB, "{name}");
    }
}

#[test]
fn memory_is_given_back() {
    let text = "a ".repeat(20_000);
    let budget = Budget::new(usize::MAX, 64 * MIB);
    let meter = Meter::new(&budget);
    let chain = |n: usize| {
        Selection::And(
            std::iter::once(w("a"))
                .chain((0..n).map(|_| filtered(w("a"), Filter::Content(Content::AtStart))))
                .collect(),
        )
    };
    // 20,000 matches of 11 string matches are 14 MB. Those of every step
    // on the way would be 83 MB, but each is gone when the next is made.
    assert_eq!(evaluated(&text, &chain(10), &meter), Ok(true));
    meter.clear().expect("it holds less");
    // With 101 string matches they are 129 MB.
    assert_eq!(
        evaluated(&text, &chain(100), &meter),
        Err(XqftError::Stopped)
    );
    meter.clear().expect("it holds less");
    assert!(budget.now.get() < MIB);
    for _ in 0..50 {
        assert_eq!(evaluated(&text, &w("a"), &meter), Ok(true));
        meter.clear().expect("it holds less");
    }
    assert!(budget.now.get() < MIB);
}

#[test]
fn many_matches_are_quick_where_they_can_be() {
    // `ftnot` of 99,999 matches copied them 99,999 times, and a set of
    // 99,999 matches was made by as many nested calls.
    let text = "a ".repeat(99_999);
    assert!(!holds(&text, &Selection::Not(Box::new(w("a")))));
    assert!(holds(&text, &times("a", Range::AtLeast(99_999))));
    assert!(!holds(&text, &times("a", Range::AtLeast(100_000))));
    assert!(holds(
        &text,
        &filtered(
            times("a", Range::AtLeast(99_999)),
            Filter::Content(Content::EntireContent)
        )
    ));
}

#[test]
fn sets_come_in_order() {
    let sets = |n: usize, k: usize| {
        let mut set: Vec<usize> = (0..k).collect();
        let mut out = vec![set.clone()];
        while next_set(&mut set, n) {
            out.push(set.clone());
        }
        out
    };
    assert_eq!(sets(4, 2), [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]]);
    assert_eq!(sets(3, 3), [[0, 1, 2]]);
    assert_eq!(sets(3, 0), [Vec::<usize>::new()]);
    assert_eq!(sets(5, 1).len(), 5);
    assert!(count_sets(100_000, 1).is_ok());
    assert!(count_sets(100_001, 100_000).is_err());
    assert!(count_sets(448, 2).is_err());
    assert!(count_sets(447, 445).is_ok());
}
