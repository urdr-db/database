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

fn holds(text: &str, s: &Selection) -> bool {
    let t = SearchText::of_str(text);
    Evaluator::new(&t)
        .contains(s, &Options::default())
        .expect("no error")
}

fn error(text: &str, s: &Selection) -> XqftError {
    let t = SearchText::of_str(text);
    Evaluator::new(&t)
        .contains(s, &Options::default())
        .expect_err("an error")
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
