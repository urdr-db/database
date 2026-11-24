//! Analyzers (FT-01): from text to the search forms of its words.
//!
//! Text goes through four steps:
//!
//! 1. **Words.** The text is cut at Unicode word boundaries (UAX #29, the
//!    `unicode-segmentation` crate, with a faster path for plain Latin
//!    text giving the same words); pieces with a letter or digit in them
//!    are words, the rest (spaces, punctuation) is dropped. `Rakousko-Uhersko`
//!    is two words, `1850` and `don't` are one each.
//! 2. **Folding.** Each word is folded by [`urdr_collation::fold`]
//!    (decision 43): accents removed and case folded, so `Nebesa` and
//!    `nebesa` share a search form, and the forms match the value index's
//!    folded keys.
//! 3. **Spelling rules.** Optional rewrite [`Rule`]s per language bring
//!    spelling variants together, such as medieval Latin `caelum` and
//!    `celum` ([`medieval_latin_rules`], on for Latin by default).
//! 4. **Stop words.** Very common words (`a`, `v`, `the`, `et`) are marked
//!    [`Token::stop`]. They stay in the index, so phrases with them can be
//!    found exactly; searches may ignore them when ranking plain word
//!    searches (decision `fulltext-stop-words`).
//!
//! Every word keeps its position (the count of words before it), so
//! phrases can be checked, and its byte range in the text, for snippets.
//!
//! The language comes from the inherited `xml:lang` ([`Language::from_tag`]);
//! an [`AnalysisConfig`] holds one analyzer per language for a collection.
//! A [`Lemmatizer`] can add base forms next to each word (FT-07).

pub mod lemma;
mod stop;
mod words;

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use urdr_collation::fold_into;

/// Version of the analysis rules beyond folding: word boundaries, the
/// built-in spelling rules and stop-word lists. An index stores it next to
/// `urdr_collation::FOLD_VERSION` and rebuilds when either changes. Bump it
/// whenever [`Analyzer::analyze`] would give other terms for the same text
/// (the golden tests in `tests/golden.rs` fail when that happens), or the
/// built-in lemma lists would give other lemmas.
pub const ANALYZER_VERSION: u32 = 2;

/// How many times rules are applied at most until the term stops changing.
const MAX_RULE_PASSES: usize = 8;

/// A language with its own analysis. Text in other languages is analyzed
/// by words and folding alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Language {
    /// Czech (`cs`, `ces`, `cze`).
    Czech,
    /// Latin (`la`, `lat`).
    Latin,
    /// English (`en`, `eng`).
    English,
    /// Any other language, or none given.
    Other,
}

impl Language {
    /// Every language, in a fixed order.
    pub const ALL: [Language; 4] = [
        Language::Czech,
        Language::Latin,
        Language::English,
        Language::Other,
    ];

    /// The language of an `xml:lang` value: its primary subtag, as a
    /// two-letter (ISO 639-1) or three-letter (ISO 639-2) code, in any case.
    /// `cs-CZ`, `cze` and `CES` are Czech; an empty or unknown tag is
    /// [`Language::Other`].
    pub fn from_tag(tag: &str) -> Language {
        let primary = tag.trim().split(['-', '_']).next().unwrap_or("");
        match primary.to_ascii_lowercase().as_str() {
            "cs" | "ces" | "cze" => Language::Czech,
            "la" | "lat" => Language::Latin,
            "en" | "eng" => Language::English,
            _ => Language::Other,
        }
    }

    /// A short name: `cs`, `la`, `en` or `other`.
    pub fn code(self) -> &'static str {
        match self {
            Language::Czech => "cs",
            Language::Latin => "la",
            Language::English => "en",
            Language::Other => "other",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// An error in an analysis setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalysisError {
    /// A spelling rule that does not parse: the text and why.
    BadRule(String, &'static str),
}

impl fmt::Display for AnalysisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRule(rule, why) => write!(f, "bad spelling rule {rule:?}: {why}"),
        }
    }
}

impl std::error::Error for AnalysisError {}

/// A spelling rule: replace `from` by `to` in a folded word, optionally
/// only before a vowel (`a e i o u y j v`, the letters that are or become
/// vowels under the built-in rules).
///
/// Written as `from>to`, or `from>to/_V` for "only before a vowel":
/// `ae>e`, `ti>ci/_V`, `h>` (drop `h`). Rules apply to folded text, so
/// write them in lower case without accents.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Rule {
    from: String,
    to: String,
    before_vowel: bool,
}

impl Rule {
    /// A rule replacing `from` by `to` everywhere.
    pub fn new(from: &str, to: &str) -> Result<Rule, AnalysisError> {
        Self::make(from, to, false)
    }

    /// A rule replacing `from` by `to` only before a vowel.
    pub fn before_vowel(from: &str, to: &str) -> Result<Rule, AnalysisError> {
        Self::make(from, to, true)
    }

    fn make(from: &str, to: &str, before_vowel: bool) -> Result<Rule, AnalysisError> {
        let text = || Self::text(from, to, before_vowel);
        if from.is_empty() {
            return Err(AnalysisError::BadRule(text(), "nothing to replace"));
        }
        for part in [from, to] {
            let mut folded = String::new();
            fold_into(part, &mut folded);
            if folded != part {
                return Err(AnalysisError::BadRule(
                    text(),
                    "write rules in folded form: lower case, no accents",
                ));
            }
            if part.chars().any(|c| !c.is_alphanumeric()) {
                return Err(AnalysisError::BadRule(
                    text(),
                    "rules may only hold letters and digits",
                ));
            }
        }
        Ok(Rule {
            from: from.to_owned(),
            to: to.to_owned(),
            before_vowel,
        })
    }

    fn text(from: &str, to: &str, before_vowel: bool) -> String {
        format!("{from}>{to}{}", if before_vowel { "/_V" } else { "" })
    }

    /// Parses `from>to` or `from>to/_V`.
    pub fn parse(s: &str) -> Result<Rule, AnalysisError> {
        let (body, before_vowel) = match s.strip_suffix("/_V") {
            Some(b) => (b, true),
            None => (s, false),
        };
        let Some((from, to)) = body.split_once('>') else {
            return Err(AnalysisError::BadRule(s.to_owned(), "expected from>to"));
        };
        Self::make(from, to, before_vowel)
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&Self::text(&self.from, &self.to, self.before_vowel))
    }
}

/// The spelling rules for medieval Latin, on for Latin text unless a
/// collection turns them off (decision `medieval-latin-rules`): `ae` and
/// `oe` become `e` (`caelum`, `coelum`, `celum`), `j` becomes `i`, `v`
/// becomes `u` (`invidia`, `inuidia`), `y` becomes `i` (`hymnus`,
/// `himnus`), and `ti` before a vowel becomes `ci` (`ratio`, `racio`).
pub fn medieval_latin_rules() -> Vec<Rule> {
    [
        ("ae", "e", false),
        ("oe", "e", false),
        ("j", "i", false),
        ("v", "u", false),
        ("y", "i", false),
        ("ti", "ci", true),
    ]
    .into_iter()
    .filter_map(|(from, to, v)| Rule::make(from, to, v).ok())
    .collect()
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'j' | 'v')
}

/// Writes `word` with `rules` applied once into `out`, left to right: at
/// each position the first rule that matches replaces its text, else the
/// character is copied.
fn apply_once(rules: &[Rule], word: &str, out: &mut String) {
    out.clear();
    let mut rest = word;
    'outer: while let Some(c) = rest.chars().next() {
        for r in rules {
            if let Some(after) = rest.strip_prefix(r.from.as_str())
                && (!r.before_vowel || after.chars().next().is_some_and(is_vowel))
            {
                out.push_str(&r.to);
                rest = after;
                continue 'outer;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
}

/// Applies `rules` to `word` until it stops changing (at most a few
/// passes), so applying them to a result gives it back unchanged in
/// practice. `spare` is a buffer for the passes.
fn apply_rules(rules: &[Rule], word: &mut String, spare: &mut String) {
    for _ in 0..MAX_RULE_PASSES {
        apply_once(rules, word, spare);
        if spare == word {
            break;
        }
        std::mem::swap(word, spare);
    }
}

/// Buffers that [`Analyzer::words`] reuses from one word to the next, so
/// reading text allocates nothing per word.
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    term: String,
    spare: String,
    classes: Vec<(usize, words::Class)>,
}

/// Gives base forms (lemmas) of a word, such as `nebe` for `nebesa`. The
/// plug-in point for FT-07; analyzers have none by default.
pub trait Lemmatizer: Send + Sync {
    /// Base forms of `term` (already folded and normalized) in `language`.
    /// They are folded and normalized again by the analyzer.
    fn lemmas(&self, language: Language, term: &str) -> Vec<String>;
}

/// One word of a text, in search form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// The search form: folded, with the spelling rules applied.
    pub term: String,
    /// How many words came before it (stop words included).
    pub position: u32,
    /// Byte range of the word in the analyzed text.
    pub start: usize,
    /// End of that range.
    pub end: usize,
    /// A stop word: in the index, but ignored when ranking word searches.
    pub stop: bool,
    /// Base forms from the lemmatizer, in search form; empty without one.
    pub lemmas: Vec<String>,
}

/// Turns text of one language into [`Token`]s.
#[derive(Clone)]
pub struct Analyzer {
    language: Language,
    rules: Vec<Rule>,
    stop_words: HashSet<String, foldhash::fast::RandomState>,
    lemmatizer: Option<Arc<dyn Lemmatizer>>,
}

impl fmt::Debug for Analyzer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Analyzer")
            .field("language", &self.language)
            .field("rules", &self.rules)
            .field("stop_words", &self.stop_words.len())
            .field("lemmatizer", &self.lemmatizer.is_some())
            .finish()
    }
}

impl Analyzer {
    /// The analyzer for `language` with its default rules: the medieval
    /// rules for Latin, none for the others.
    pub fn new(language: Language) -> Analyzer {
        let rules = match language {
            Language::Latin => medieval_latin_rules(),
            _ => Vec::new(),
        };
        Self::with_rules(language, rules)
    }

    /// The analyzer for `language` with these spelling rules.
    pub fn with_rules(language: Language, rules: Vec<Rule>) -> Analyzer {
        let mut a = Analyzer {
            language,
            rules,
            stop_words: HashSet::default(),
            lemmatizer: None,
        };
        // Stop words are compared in search form, so they go through the
        // same folding and rules.
        a.stop_words = stop::words(language)
            .iter()
            .map(|w| a.normalize(w))
            .collect();
        a
    }

    /// The same analyzer, adding base forms from `lemmatizer`.
    pub fn with_lemmatizer(mut self, lemmatizer: Arc<dyn Lemmatizer>) -> Analyzer {
        self.lemmatizer = Some(lemmatizer);
        self
    }

    /// The language.
    pub fn language(&self) -> Language {
        self.language
    }

    /// The spelling rules.
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// The search form of one word: folded, with the spelling rules
    /// applied. Search input goes through this (or [`analyze`](Self::analyze))
    /// so it matches indexed words.
    pub fn normalize(&self, word: &str) -> String {
        let mut out = String::with_capacity(word.len());
        self.normalize_into(word, &mut out, &mut String::new());
        out
    }

    /// [`normalize`](Self::normalize) into `out`, which is cleared first;
    /// `spare` is a buffer for the spelling rules.
    fn normalize_into(&self, word: &str, out: &mut String, spare: &mut String) {
        out.clear();
        fold_into(word, out);
        if !self.rules.is_empty() {
            apply_rules(&self.rules, out, spare);
        }
    }

    /// Whether `term` (in search form) is a stop word of this language.
    pub fn is_stop(&self, term: &str) -> bool {
        self.stop_words.contains(term)
    }

    /// The words of `text`, numbered from position 0.
    pub fn analyze(&self, text: &str) -> Vec<Token> {
        let mut out = Vec::new();
        let mut position = 0;
        self.analyze_into(text, &mut position, &mut out);
        out
    }

    /// Appends the words of `text` to `out`, numbering them from
    /// `*position` and advancing it, so a unit made of several text nodes
    /// (perhaps in several languages) numbers its words in one sequence.
    /// Byte ranges are relative to `text`.
    pub fn analyze_into(&self, text: &str, position: &mut u32, out: &mut Vec<Token>) {
        self.words(
            text,
            position,
            &mut Scratch::default(),
            |term, start, end, p| {
                out.push(self.token(term, start, end, p));
            },
        );
    }

    /// Calls `f` with each word of `text`: its search form, its byte range
    /// in `text` and its position, numbering words from `*position` and
    /// advancing it. Unlike [`analyze_into`](Self::analyze_into) it makes
    /// no [`Token`]s, so an index build reading many words allocates
    /// nothing per word.
    pub(crate) fn words(
        &self,
        text: &str,
        position: &mut u32,
        scratch: &mut Scratch,
        mut f: impl FnMut(&str, usize, usize, u32),
    ) {
        let Scratch {
            term,
            spare,
            classes,
        } = scratch;
        words::each_word(text, classes, |start, word| {
            self.normalize_into(word, term, spare);
            if !term.is_empty() {
                f(term, start, start + word.len(), *position);
                *position = position.saturating_add(1);
            }
        });
    }

    /// Whether it has a lemmatizer.
    pub fn has_lemmatizer(&self) -> bool {
        self.lemmatizer.is_some()
    }

    /// The base forms of the word whose search form is `term`, in search
    /// form, sorted, without `term` itself; none without a lemmatizer.
    pub fn lemmas(&self, term: &str) -> Vec<String> {
        let Some(l) = &self.lemmatizer else {
            return Vec::new();
        };
        let mut ls: Vec<String> = l
            .lemmas(self.language, term)
            .iter()
            .map(|w| self.normalize(w))
            .filter(|w| !w.is_empty() && w != term)
            .collect();
        ls.sort();
        ls.dedup();
        ls
    }

    /// The token of a word whose search form is `term`, with its byte
    /// range and position: whether it is a stop word, and its base forms.
    pub(crate) fn token(&self, term: &str, start: usize, end: usize, position: u32) -> Token {
        let lemmas = self.lemmas(term);
        Token {
            term: term.to_owned(),
            position,
            start,
            end,
            stop: self.is_stop(term),
            lemmas,
        }
    }
}

/// The analysis settings of a collection: the language for text without
/// `xml:lang`, and an analyzer per language with its spelling rules.
#[derive(Debug, Clone)]
pub struct AnalysisConfig {
    default_language: Language,
    analyzers: Vec<Analyzer>,
    /// The stop words of every language, in each one's search form.
    common: HashSet<String, foldhash::fast::RandomState>,
}

impl Default for AnalysisConfig {
    /// Text without `xml:lang` is [`Language::Other`]; Latin uses the
    /// medieval rules.
    fn default() -> Self {
        let analyzers: Vec<Analyzer> = Language::ALL.iter().map(|&l| Analyzer::new(l)).collect();
        AnalysisConfig {
            default_language: Language::Other,
            common: common_words(&analyzers),
            analyzers,
        }
    }
}

/// The stop words of every one of `analyzers`.
fn common_words(analyzers: &[Analyzer]) -> HashSet<String, foldhash::fast::RandomState> {
    analyzers
        .iter()
        .flat_map(|a| a.stop_words.iter().cloned())
        .collect()
}

impl AnalysisConfig {
    /// The default settings, with `language` for text without `xml:lang`.
    pub fn new(default_language: Language) -> AnalysisConfig {
        AnalysisConfig {
            default_language,
            ..Self::default()
        }
    }

    /// Replaces the spelling rules of `language`; an empty list turns them
    /// off (for example the medieval rules for a classical Latin
    /// collection).
    pub fn with_rules(mut self, language: Language, rules: Vec<Rule>) -> AnalysisConfig {
        let lemmatizer = self.analyzers[language.index()].lemmatizer.clone();
        let mut a = Analyzer::with_rules(language, rules);
        a.lemmatizer = lemmatizer;
        self.analyzers[language.index()] = a;
        self.common = common_words(&self.analyzers);
        self
    }

    /// Adds base forms from `lemmatizer` in every language.
    pub fn with_lemmatizer(mut self, lemmatizer: Arc<dyn Lemmatizer>) -> AnalysisConfig {
        for a in &mut self.analyzers {
            a.lemmatizer = Some(lemmatizer.clone());
        }
        self
    }

    /// Adds the built-in Czech and Latin lemmas
    /// ([`lemma::ListLemmatizer::built_in`]), in the search forms of these
    /// analyzers: set the spelling rules first (FT-07).
    pub fn with_lemmas(self) -> AnalysisConfig {
        let l = lemma::ListLemmatizer::built_in(
            self.analyzer(Language::Czech),
            self.analyzer(Language::Latin),
        );
        self.with_lemmatizer(Arc::new(l))
    }

    /// Whether its analyzers give lemmas.
    pub fn has_lemmas(&self) -> bool {
        self.analyzers.iter().any(Analyzer::has_lemmatizer)
    }

    /// The language for text without `xml:lang`.
    pub fn default_language(&self) -> Language {
        self.default_language
    }

    /// Whether `term` (in search form) is a stop word of any language.
    /// Unlike [`Analyzer::is_stop`], the answer does not depend on the
    /// language of the text, so an index can decide from the terms alone
    /// which pairs of words it keeps whole (decision
    /// `fulltext-common-pairs`).
    pub fn is_common(&self, term: &str) -> bool {
        self.common.contains(term)
    }

    /// The analyzer for `language`.
    pub fn analyzer(&self, language: Language) -> &Analyzer {
        &self.analyzers[language.index()]
    }

    /// The analyzer for text whose inherited `xml:lang` is `tag`: the
    /// default language when there is none or it is empty
    /// (`xml:lang=""` means "unknown").
    pub fn analyzer_for(&self, tag: Option<&str>) -> &Analyzer {
        let language = match tag {
            Some(t) if !t.trim().is_empty() => Language::from_tag(t),
            _ => self.default_language,
        };
        self.analyzer(language)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn terms(a: &Analyzer, text: &str) -> Vec<String> {
        a.analyze(text).into_iter().map(|t| t.term).collect()
    }

    #[test]
    fn words_are_cut_folded_and_numbered() {
        let a = Analyzer::new(Language::Czech);
        let t = a.analyze("Nebesa, a země — Rakousko-Uhersko 1850!");
        let got: Vec<_> = t
            .iter()
            .map(|t| (t.term.as_str(), t.position, t.stop))
            .collect();
        assert_eq!(
            got,
            [
                ("nebesa", 0, false),
                ("a", 1, true),
                ("zeme", 2, false),
                ("rakousko", 3, false),
                ("uhersko", 4, false),
                ("1850", 5, false),
            ]
        );
        let text = "Nebesa, a země";
        let z = &a.analyze(text)[2];
        assert_eq!(&text[z.start..z.end], "země");
    }

    #[test]
    fn languages_come_from_tags() {
        assert_eq!(Language::from_tag("cs-CZ"), Language::Czech);
        assert_eq!(Language::from_tag("CZE"), Language::Czech);
        assert_eq!(Language::from_tag("lat"), Language::Latin);
        assert_eq!(Language::from_tag("en_GB"), Language::English);
        assert_eq!(Language::from_tag("de"), Language::Other);
        assert_eq!(Language::from_tag(""), Language::Other);
        let c = AnalysisConfig::new(Language::Czech);
        assert_eq!(c.analyzer_for(None).language(), Language::Czech);
        assert_eq!(c.analyzer_for(Some("")).language(), Language::Czech);
        assert_eq!(c.analyzer_for(Some("la")).language(), Language::Latin);
    }

    #[test]
    fn medieval_latin_spellings_meet() {
        let a = Analyzer::new(Language::Latin);
        for (x, y) in [
            ("caelum", "celum"),
            ("Coelum", "celum"),
            ("ratio", "racio"),
            ("invidia", "inuidia"),
            ("Iesus", "Jesus"),
            ("hymnus", "himnus"),
        ] {
            assert_eq!(a.normalize(x), a.normalize(y), "{x} {y}");
        }
        // `ti` stays before a consonant: `tibi` is not `cibi`.
        assert_ne!(a.normalize("tibi"), a.normalize("cibi"));
        // Turned off, spellings stay apart.
        let plain = AnalysisConfig::default().with_rules(Language::Latin, Vec::new());
        let p = plain.analyzer(Language::Latin);
        assert_ne!(p.normalize("caelum"), p.normalize("celum"));
        // Search forms do not change when normalized again.
        for w in ["caelum", "tiy", "tij", "ratiue", "aeoeyjv"] {
            let once = a.normalize(w);
            assert_eq!(a.normalize(&once), once, "{w}");
        }
    }

    #[test]
    fn rules_parse_and_reject_bad_ones() {
        let r = Rule::parse("ti>ci/_V").unwrap();
        assert_eq!(r, Rule::before_vowel("ti", "ci").unwrap());
        assert_eq!(r.to_string(), "ti>ci/_V");
        assert_eq!(Rule::parse("h>").unwrap().to_string(), "h>");
        assert!(Rule::parse(">x").is_err());
        assert!(Rule::parse("ae").is_err());
        assert!(Rule::parse("Ae>e").is_err());
        assert!(Rule::parse("é>e").is_err());
        assert!(Rule::parse("a e>e").is_err());
        // A rule that deletes a whole word drops the word but keeps
        // positions in sequence.
        let a = Analyzer::with_rules(Language::Other, vec![Rule::parse("x>").unwrap()]);
        let t = a.analyze("a x b");
        assert_eq!(
            t.iter()
                .map(|t| (t.term.as_str(), t.position))
                .collect::<Vec<_>>(),
            [("a", 0), ("b", 1)]
        );
    }

    #[test]
    fn stop_words_are_marked_and_kept() {
        let en = Analyzer::new(Language::English);
        let t = en.analyze("To be or not to be");
        assert_eq!(t.len(), 6);
        assert!(t.iter().filter(|t| t.term == "to").all(|t| t.stop));
        let la = Analyzer::new(Language::Latin);
        assert!(la.is_stop(&la.normalize("et")));
        assert!(la.is_stop(&la.normalize("vel")));
        assert!(!la.is_stop(&la.normalize("caelum")));
        let other = Analyzer::new(Language::Other);
        assert!(!other.is_stop("a"));
    }

    struct Fixed;
    impl Lemmatizer for Fixed {
        fn lemmas(&self, _: Language, term: &str) -> Vec<String> {
            match term {
                "nebesa" | "nebi" => vec!["nebe".into(), "Nebe".into()],
                _ => Vec::new(),
            }
        }
    }

    #[test]
    fn a_lemmatizer_adds_base_forms() {
        let c = AnalysisConfig::default().with_lemmatizer(Arc::new(Fixed));
        let t = c.analyzer(Language::Czech).analyze("Nebesa a nebe");
        assert_eq!(t[0].lemmas, ["nebe"]);
        assert!(t[2].lemmas.is_empty());
        assert_eq!(terms(c.analyzer(Language::Czech), "v nebi"), ["v", "nebi"]);
    }
}
