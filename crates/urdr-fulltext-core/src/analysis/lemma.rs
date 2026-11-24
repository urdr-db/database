//! The lemmatizer of full-text search (FT-07, decisions 21 and
//! `lemma-lists`).
//!
//! A *lemma* is a word's dictionary form: `nebe` for `nebi` and `nebesa`.
//! The lemmatizer looks a word up in a list of forms with their lemmas,
//! built from open treebanks (`data/lemma/README.md`). A word the list
//! does not have gets the lemmas that words with the same ending have: if
//! the list turns `-ích` into `-e` most often, `nebesích` is guessed the
//! same way. A guess gives the two most common endings and the word
//! itself, since an unknown word is often a name already in base form.
//!
//! Lists are pluggable: [`ListLemmatizer::from_lists`] takes any list in
//! the same format, `lemma<TAB>form form …` per line. Czech and Latin are
//! built in ([`ListLemmatizer::built_in`]).
//!
//! Forms and lemmas are compared in search form, so each language's list
//! is folded and put through the spelling rules of the analyzer it serves
//! (the medieval Latin rules turn `caelum` and its forms into `celum`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use super::{Analyzer, Language, Lemmatizer};

/// The built-in Czech list.
const CZECH: &str = include_str!("../../data/lemma/cs.tsv");
/// Czech forms the treebanks give lemmas of their own: `nebesa` of `nebe`.
const CZECH_EXTRA: &str = include_str!("../../data/lemma/cs-extra.tsv");
/// The built-in Latin list.
const LATIN: &str = include_str!("../../data/lemma/la.tsv");

/// Longest ending looked at when guessing.
const MAX_ENDING: usize = 6;
/// How many of the most common ways an ending changes a guess gives.
const GUESSES: usize = 2;

/// How a form becomes its lemma: so many characters cut from its end,
/// then this text added.
type Change = (u8, Box<str>);

/// One language's list, in search form.
#[derive(Debug, Default)]
struct Table {
    /// Lemmas of each form.
    forms: HashMap<Box<str>, Vec<Box<str>>>,
    /// For each ending, the most common changes of forms with it.
    endings: HashMap<Box<str>, Vec<Change>>,
}

impl Table {
    fn new(lists: &[&str], analyzer: &Analyzer) -> Table {
        let mut forms: HashMap<Box<str>, Vec<Box<str>>> = HashMap::new();
        for list in lists {
            for line in list.lines() {
                let Some((lemma, words)) = line.split_once('\t') else {
                    continue;
                };
                let lemma: Box<str> = analyzer.normalize(lemma).into();
                if lemma.is_empty() {
                    continue;
                }
                for form in words.split(' ') {
                    let form = analyzer.normalize(form);
                    if form.is_empty() {
                        continue;
                    }
                    let lemmas = forms.entry(form.into()).or_default();
                    if !lemmas.contains(&lemma) {
                        lemmas.push(lemma.clone());
                    }
                }
            }
        }
        // Count the changes per ending over distinct form and lemma pairs.
        let mut counts: HashMap<Box<str>, HashMap<Change, u32>> = HashMap::new();
        for (form, lemmas) in &forms {
            let chars: Vec<char> = form.chars().collect();
            for lemma in lemmas {
                let change = change(form, lemma);
                for k in 1..=MAX_ENDING.min(chars.len().saturating_sub(1)) {
                    let ending: String = chars[chars.len() - k..].iter().collect();
                    *counts
                        .entry(ending.into())
                        .or_default()
                        .entry(change.clone())
                        .or_default() += 1;
                }
            }
        }
        let endings = counts
            .into_iter()
            .map(|(ending, changes)| {
                let mut changes: Vec<(Change, u32)> = changes.into_iter().collect();
                // Most common first; ties by the change, so the table is
                // the same on every run.
                changes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                changes.truncate(GUESSES);
                (ending, changes.into_iter().map(|(c, _)| c).collect())
            })
            .collect();
        for lemmas in forms.values_mut() {
            lemmas.sort();
        }
        Table { forms, endings }
    }

    fn lemmas(&self, term: &str) -> Vec<String> {
        if let Some(lemmas) = self.forms.get(term) {
            return lemmas.iter().map(|l| l.to_string()).collect();
        }
        let chars: Vec<char> = term.chars().collect();
        for k in (1..=MAX_ENDING.min(chars.len().saturating_sub(1))).rev() {
            let ending: String = chars[chars.len() - k..].iter().collect();
            if let Some(changes) = self.endings.get(ending.as_str()) {
                let mut out = vec![term.to_owned()];
                for (cut, add) in changes {
                    let keep = chars.len().saturating_sub(usize::from(*cut));
                    let mut lemma: String = chars[..keep].iter().collect();
                    lemma.push_str(add);
                    if !lemma.is_empty() && !out.contains(&lemma) {
                        out.push(lemma);
                    }
                }
                return out;
            }
        }
        vec![term.to_owned()]
    }
}

/// How `form` becomes `lemma`: what to cut after their common start, and
/// what to add.
fn change(form: &str, lemma: &str) -> Change {
    let common = form
        .chars()
        .zip(lemma.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let cut = form.chars().count() - common;
    let add: String = lemma.chars().skip(common).collect();
    (u8::try_from(cut).unwrap_or(u8::MAX), add.into())
}

/// A lemmatizer from word lists, one per language.
#[derive(Debug, Default)]
pub struct ListLemmatizer {
    tables: HashMap<Language, Arc<Table>>,
}

impl ListLemmatizer {
    /// A lemmatizer from `lists` (each `lemma<TAB>form form …` per line)
    /// per language, put in the search form of the analyzer of that
    /// language in `analyzers`.
    pub fn from_lists<'a>(
        lists: impl IntoIterator<Item = (&'a Analyzer, Vec<&'a str>)>,
    ) -> ListLemmatizer {
        let tables = lists
            .into_iter()
            .map(|(a, l)| (a.language(), Arc::new(Table::new(&l, a))))
            .collect();
        ListLemmatizer { tables }
    }

    /// The built-in Czech and Latin lists, in the search forms of
    /// `czech` and `latin`. Tables are built once per spelling rules and
    /// shared.
    pub fn built_in(czech: &Analyzer, latin: &Analyzer) -> ListLemmatizer {
        type Key = (Language, Vec<super::Rule>);
        static CACHE: OnceLock<Mutex<HashMap<Key, Arc<Table>>>> = OnceLock::new();
        let cache = CACHE.get_or_init(Mutex::default);
        let mut tables = HashMap::new();
        for (a, lists) in [(czech, vec![CZECH, CZECH_EXTRA]), (latin, vec![LATIN])] {
            let key = (a.language(), a.rules().to_vec());
            let found = cache.lock().ok().and_then(|c| c.get(&key).cloned());
            let table = found.unwrap_or_else(|| {
                let t = Arc::new(Table::new(&lists, a));
                if let Ok(mut c) = cache.lock() {
                    c.insert(key, t.clone());
                }
                t
            });
            tables.insert(a.language(), table);
        }
        ListLemmatizer { tables }
    }

    /// The languages it has lists for.
    pub fn languages(&self) -> HashSet<Language> {
        self.tables.keys().copied().collect()
    }
}

impl Lemmatizer for ListLemmatizer {
    /// The lemmas of `term`: from the list, or guessed from its ending
    /// with the word itself among them; none in a language without a
    /// list.
    fn lemmas(&self, language: Language, term: &str) -> Vec<String> {
        match self.tables.get(&language) {
            Some(t) => t.lemmas(term),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_forms_and_guesses() {
        let cs = Analyzer::new(Language::Czech);
        let la = Analyzer::new(Language::Latin);
        let l = ListLemmatizer::built_in(&cs, &la);
        let lemmas = |lang, w: &str| l.lemmas(lang, w);
        assert!(lemmas(Language::Czech, "nebi").contains(&"nebe".to_owned()));
        assert!(lemmas(Language::Czech, "nebesa").contains(&"nebe".to_owned()));
        assert!(lemmas(Language::Czech, "zemi").contains(&"zeme".to_owned()));
        // Latin forms are in the medieval search form: `caeli` is `celi`.
        assert!(lemmas(Language::Latin, "celi").contains(&"celum".to_owned()));
        // A guess keeps the word itself.
        assert!(lemmas(Language::Czech, "xyzovou").contains(&"xyzovou".to_owned()));
        assert!(lemmas(Language::English, "skies").is_empty());
    }

    #[test]
    fn changes() {
        assert_eq!(change("nebi", "nebe"), (1, "e".into()));
        assert_eq!(change("lidi", "clovek"), (4, "clovek".into()));
        assert_eq!(change("nebe", "nebe"), (0, "".into()));
    }
}
