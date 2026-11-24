//! The search-box syntax of `ft:search`, `ft:snippet` and `ft:locate`
//! (FT-03, FT-04, decision `fulltext-functions`).
//!
//! A query is words, phrases and prefixes, joined by `AND`, `OR` and
//! `NOT`:
//!
//! - `nebe`: units with the word.
//! - `"v nebi"`: the words next to each other, in order.
//! - `neb*`: a word starting with `neb`.
//! - `nebe země` or `nebe AND země`: both; `nebe OR země`: either.
//! - `nebe NOT země`: the first without the second. `NOT` needs a part to
//!   subtract from, joined with `AND`.
//! - Parentheses group: `(nebe OR ráj) AND země`.
//!
//! - `n?bi`, `ne*e`: words fitting a wildcard pattern, `?` for one
//!   character and `*` for any number (FT-04).
//! - `vesmyr~`, `vesmyr~1`: words at most one or two edits away (one
//!   character added, removed or changed), by the word's length or as
//!   given (0 to 2).
//! - `"nebe země"~5`: the words in this order, at most 5 other words
//!   between one and the next.
//! - `nebe NEAR/5 země`: both within 5 words of each other, in either
//!   order; `NEAR` alone allows 10. A run of `NEAR` uses one distance.
//!
//! `NOT` binds tightest, then `NEAR`, then `AND`, then `OR`. The operators are
//! written in capitals; in lower case they are words. Text that holds no
//! letter or digit, such as `–`, is no word and is left out. Words are
//! compared in search form (accents and case folded), as the full-text
//! index files them.

use urdr_fulltext_core::FtQuery;

/// Reads a full-text query written in the search-box syntax.
///
/// # Errors
/// A message saying what is wrong: unbalanced quotes or parentheses, an
/// operator without an operand, a `*` that does not end a word, a `NOT`
/// with nothing to subtract from, or no word at all.
pub fn parse_query(text: &str) -> Result<FtQuery, String> {
    let tokens = tokenize(text)?;
    let mut p = Parser { tokens, at: 0 };
    let q = p.or()?;
    match p.tokens.get(p.at) {
        None => {}
        Some(Token::Close) => return Err("a ')' has no matching '('".into()),
        Some(t) => return Err(format!("unexpected {}", t.describe())),
    }
    let q = q.ok_or("the query has no words")?;
    check(&q, false)?;
    Ok(q)
}

/// The distance of `NEAR` without one.
pub const DEFAULT_NEAR: u32 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Prefix(String),
    Wildcard(String),
    Fuzzy(String, Option<u8>),
    /// A phrase, and the words allowed between its words after `~`.
    Phrase(String, Option<u32>),
    Near(u32),
    And,
    Or,
    Not,
    Open,
    Close,
}

impl Token {
    fn describe(&self) -> String {
        match self {
            Token::Word(w) | Token::Prefix(w) | Token::Wildcard(w) | Token::Fuzzy(w, _) => {
                format!("word '{w}'")
            }
            Token::Phrase(p, _) => format!("phrase \"{p}\""),
            Token::Near(_) => "NEAR".into(),
            Token::And => "AND".into(),
            Token::Or => "OR".into(),
            Token::Not => "NOT".into(),
            Token::Open => "'('".into(),
            Token::Close => "')'".into(),
        }
    }
}

fn has_word(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some(&(i, c)) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '(' {
            chars.next();
            out.push(Token::Open);
        } else if c == ')' {
            chars.next();
            out.push(Token::Close);
        } else if c == '"' {
            chars.next();
            let start = i + 1;
            let end = loop {
                match chars.next() {
                    Some((j, '"')) => break j,
                    Some(_) => {}
                    None => return Err("a '\"' has no closing '\"'".into()),
                }
            };
            let phrase = &text[start..end];
            // `"…"~5`: words allowed between the phrase's words.
            let mut slop = None;
            if chars.peek().is_some_and(|&(_, c)| c == '~') {
                chars.next();
                let mut digits = String::new();
                while let Some(&(_, c)) = chars.peek() {
                    if !c.is_ascii_digit() {
                        break;
                    }
                    digits.push(c);
                    chars.next();
                }
                slop = Some(distance(&digits).map_err(|_| {
                    format!("'~' after a phrase needs a number of words, as in \"{phrase}\"~5")
                })?);
            }
            if has_word(phrase) {
                out.push(Token::Phrase(phrase.to_owned(), slop));
            }
        } else {
            let start = i;
            let mut end = text.len();
            while let Some(&(j, c)) = chars.peek() {
                if c.is_whitespace() || matches!(c, '(' | ')' | '"') {
                    end = j;
                    break;
                }
                chars.next();
            }
            let word = &text[start..end];
            match word {
                "AND" => out.push(Token::And),
                "OR" => out.push(Token::Or),
                "NOT" => out.push(Token::Not),
                "NEAR" => out.push(Token::Near(DEFAULT_NEAR)),
                _ => match word.strip_prefix("NEAR/") {
                    Some(n) => out.push(Token::Near(distance(n).map_err(|_| {
                        format!("NEAR/ needs a number of words, as in 'NEAR/5', not '{word}'")
                    })?)),
                    None => out.extend(word_token(word)?),
                },
            }
        }
    }
    Ok(out)
}

/// A number of words: digits, at most a million.
fn distance(digits: &str) -> Result<u32, ()> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    digits
        .parse::<u32>()
        .ok()
        .filter(|&n| n <= 1_000_000)
        .ok_or(())
}

/// A bare word, a prefix if it ends with `*`, a wildcard pattern if it has
/// `?` or another `*`, or a fuzzy word if it ends with `~` and maybe a
/// number of edits; `None` if it holds no letter or digit.
fn word_token(word: &str) -> Result<Option<Token>, String> {
    if let Some((stem, edits)) = word.rsplit_once('~') {
        let edits = match edits {
            "" => None,
            "0" | "1" | "2" => edits.parse().ok(),
            _ => {
                return Err(format!(
                    "'~' takes 0, 1 or 2 edits, as in 'vesmyr~1', not '{word}'"
                ));
            }
        };
        if stem.is_empty() || !stem.chars().all(char::is_alphanumeric) {
            return Err(format!(
                "a fuzzy word must be one word of letters or digits before '~', not '{word}'"
            ));
        }
        return Ok(Some(Token::Fuzzy(stem.to_owned(), edits)));
    }
    let wild = |c: char| c == '?' || c == '*';
    let only_prefix = word.ends_with('*') && !word[..word.len() - 1].contains(wild);
    if word.contains(wild) && !only_prefix {
        if !word.chars().all(|c| c.is_alphanumeric() || wild(c)) {
            return Err(format!(
                "a wildcard pattern must be letters or digits with '?' and '*', not '{word}'"
            ));
        }
        if !has_word(word) {
            return Err(format!(
                "a wildcard pattern needs a letter or digit, not '{word}'"
            ));
        }
        return Ok(Some(Token::Wildcard(word.to_owned())));
    }
    let (stem, prefix) = match word.strip_suffix('*') {
        Some(stem) => (stem, true),
        None => (word, false),
    };
    if stem.contains('*') {
        return Err(format!(
            "'*' may only end a word, as in 'neb*', not '{word}'"
        ));
    }
    if !prefix {
        return Ok(has_word(word).then(|| Token::Word(word.to_owned())));
    }
    if stem.is_empty() || !stem.chars().all(char::is_alphanumeric) {
        return Err(format!(
            "a prefix must be one word of letters or digits before '*', not '{word}'"
        ));
    }
    Ok(Some(Token::Prefix(stem.to_owned())))
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    /// `and (OR and)*`; `None` when the parts hold no word.
    fn or(&mut self) -> Result<Option<FtQuery>, String> {
        let mut parts = Vec::new();
        parts.extend(self.and()?);
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            if !self.starts_operand() {
                return Err("OR needs a part after it".into());
            }
            parts.extend(self.and()?);
        }
        Ok(join(parts, FtQuery::Or))
    }

    fn starts_operand(&self) -> bool {
        matches!(
            self.peek(),
            Some(
                Token::Word(_)
                    | Token::Prefix(_)
                    | Token::Wildcard(_)
                    | Token::Fuzzy(..)
                    | Token::Phrase(..)
                    | Token::Not
                    | Token::Open
            )
        )
    }

    /// `unary (NEAR unary)*`, one distance throughout.
    fn near(&mut self) -> Result<Option<FtQuery>, String> {
        if matches!(self.peek(), Some(Token::Near(_))) {
            return Err("NEAR needs a part before it".into());
        }
        let first = self.unary()?;
        let mut parts: Vec<FtQuery> = first.into_iter().collect();
        let mut distance = None;
        while let Some(&Token::Near(d)) = self.peek() {
            self.at += 1;
            if distance.is_some_and(|x| x != d) {
                return Err(
                    "a run of NEAR must use one distance, as in 'a NEAR/5 b NEAR/5 c'".into(),
                );
            }
            distance = Some(d);
            if !self.starts_operand() || self.peek() == Some(&Token::Not) {
                return Err("NEAR needs a part after it".into());
            }
            parts.extend(self.unary()?);
        }
        match distance {
            Some(distance) if parts.len() >= 2 => Ok(Some(FtQuery::Near {
                parts,
                distance,
                ordered: false,
            })),
            _ => Ok(parts.pop()),
        }
    }

    /// `near (AND? near)*`.
    fn and(&mut self) -> Result<Option<FtQuery>, String> {
        if self.peek() == Some(&Token::And) {
            return Err("AND needs a part before it".into());
        }
        if self.peek() == Some(&Token::Or) {
            return Err("OR needs a part before it".into());
        }
        let mut parts = Vec::new();
        parts.extend(self.near()?);
        loop {
            if self.peek() == Some(&Token::And) {
                self.at += 1;
                if !self.starts_operand() {
                    return Err("AND needs a part after it".into());
                }
            } else if !self.starts_operand() {
                break;
            }
            parts.extend(self.near()?);
        }
        Ok(join(parts, FtQuery::And))
    }

    /// `NOT unary | primary`.
    fn unary(&mut self) -> Result<Option<FtQuery>, String> {
        if self.peek() == Some(&Token::Not) {
            self.at += 1;
            if !self.starts_operand() {
                return Err("NOT needs a part after it".into());
            }
            return Ok(self.unary()?.map(|q| FtQuery::Not(Box::new(q))));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Option<FtQuery>, String> {
        let Some(t) = self.tokens.get(self.at).cloned() else {
            return Err("the query ends where a word was expected".into());
        };
        self.at += 1;
        match t {
            Token::Word(w) | Token::Phrase(w, None) => Ok(Some(FtQuery::Words(w))),
            Token::Phrase(p, Some(distance)) => {
                let mut parts: Vec<FtQuery> = p
                    .split_whitespace()
                    .filter(|w| has_word(w))
                    .map(|w| FtQuery::Words(w.to_owned()))
                    .collect();
                if parts.len() < 2 {
                    return Ok(parts.pop());
                }
                if distance == 0 {
                    return Ok(Some(FtQuery::Words(p)));
                }
                parts.shrink_to_fit();
                Ok(Some(FtQuery::Near {
                    parts,
                    distance,
                    ordered: true,
                }))
            }
            Token::Prefix(p) => Ok(Some(FtQuery::Prefix(p))),
            Token::Wildcard(p) => Ok(Some(FtQuery::Wildcard(p))),
            Token::Fuzzy(w, e) => Ok(Some(FtQuery::Fuzzy(w, e))),
            Token::Open => {
                let inner = self.or()?;
                if self.peek() != Some(&Token::Close) {
                    return Err("a '(' has no matching ')'".into());
                }
                self.at += 1;
                Ok(inner)
            }
            t => Err(format!("unexpected {}", t.describe())),
        }
    }
}

/// One part as itself, several joined by `make` with nested parts of the
/// same kind flattened, none as `None`.
fn join(parts: Vec<FtQuery>, make: fn(Vec<FtQuery>) -> FtQuery) -> Option<FtQuery> {
    if parts.len() <= 1 {
        return parts.into_iter().next();
    }
    let kind = std::mem::discriminant(&make(Vec::new()));
    let mut flat = Vec::with_capacity(parts.len());
    for p in parts {
        if std::mem::discriminant(&p) == kind {
            match p {
                FtQuery::And(inner) | FtQuery::Or(inner) => flat.extend(inner),
                other => flat.push(other),
            }
        } else {
            flat.push(p);
        }
    }
    Some(make(flat))
}

/// `query` searching words and phrases by their lemmas (option `lemma`,
/// FT-07): each [`FtQuery::Words`] becomes [`FtQuery::Lemma`]; prefixes,
/// patterns and fuzzy words stay as they are.
#[must_use]
pub fn by_lemma(query: FtQuery) -> FtQuery {
    match query {
        FtQuery::Words(w) => FtQuery::Lemma(w),
        FtQuery::And(parts) => FtQuery::And(parts.into_iter().map(by_lemma).collect()),
        FtQuery::Or(parts) => FtQuery::Or(parts.into_iter().map(by_lemma).collect()),
        FtQuery::Not(inner) => FtQuery::Not(Box::new(by_lemma(*inner))),
        FtQuery::Near {
            parts,
            distance,
            ordered,
        } => FtQuery::Near {
            parts: parts.into_iter().map(by_lemma).collect(),
            distance,
            ordered,
        },
        other => other,
    }
}

/// Checks that every `NOT` is a part of an `AND` with a part to subtract
/// from; `in_and` says whether `q` is such a part.
fn check(q: &FtQuery, in_and: bool) -> Result<(), String> {
    const NOT_ALONE: &str =
        "NOT needs a part to subtract from, joined with AND, as in 'nebe NOT země'";
    match q {
        FtQuery::Words(_)
        | FtQuery::Lemma(_)
        | FtQuery::Prefix(_)
        | FtQuery::Wildcard(_)
        | FtQuery::Fuzzy(..) => Ok(()),
        FtQuery::Near { parts, .. } => parts.iter().try_for_each(near_part),
        FtQuery::Not(inner) => {
            if !in_and {
                return Err(NOT_ALONE.into());
            }
            if matches!(**inner, FtQuery::Not(_)) {
                return Err("NOT NOT is not allowed: leave both out".into());
            }
            check(inner, false)
        }
        FtQuery::And(parts) => {
            if parts.iter().all(|p| matches!(p, FtQuery::Not(_))) {
                return Err(NOT_ALONE.into());
            }
            parts.iter().try_for_each(|p| check(p, true))
        }
        FtQuery::Or(parts) => parts.iter().try_for_each(|p| check(p, false)),
    }
}

/// Checks that `q` may be a part of `NEAR`: a word, phrase, prefix,
/// wildcard or fuzzy word, or `OR` of them.
fn near_part(q: &FtQuery) -> Result<(), String> {
    match q {
        FtQuery::Words(_)
        | FtQuery::Lemma(_)
        | FtQuery::Prefix(_)
        | FtQuery::Wildcard(_)
        | FtQuery::Fuzzy(..) => Ok(()),
        FtQuery::Or(parts) => parts.iter().try_for_each(near_part),
        _ => Err(
            "NEAR joins words, phrases, prefixes, wildcards and fuzzy words, or OR of them in parentheses"
                .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn w(s: &str) -> FtQuery {
        FtQuery::Words(s.into())
    }

    fn not(q: FtQuery) -> FtQuery {
        FtQuery::Not(Box::new(q))
    }

    #[test]
    fn words_phrases_and_prefixes() {
        assert_eq!(parse_query("nebe").unwrap(), w("nebe"));
        assert_eq!(parse_query("  \"v nebi\" ").unwrap(), w("v nebi"));
        assert_eq!(parse_query("neb*").unwrap(), FtQuery::Prefix("neb".into()));
        assert_eq!(
            parse_query("nebe země").unwrap(),
            FtQuery::And(vec![w("nebe"), w("země")])
        );
        // A word with punctuation inside stays one part, a phrase of its
        // words.
        assert_eq!(
            parse_query("Rakousko-Uhersko").unwrap(),
            w("Rakousko-Uhersko")
        );
        // Lower-case operators are words.
        assert_eq!(
            parse_query("and or not").unwrap(),
            FtQuery::And(vec![w("and"), w("or"), w("not")])
        );
        // Text without letters or digits is left out.
        assert_eq!(parse_query("nebe – \"…\"").unwrap(), w("nebe"));
    }

    #[test]
    fn operators_and_precedence() {
        assert_eq!(
            parse_query("a b OR c AND d").unwrap(),
            FtQuery::Or(vec![
                FtQuery::And(vec![w("a"), w("b")]),
                FtQuery::And(vec![w("c"), w("d")]),
            ])
        );
        assert_eq!(
            parse_query("a NOT b").unwrap(),
            FtQuery::And(vec![w("a"), not(w("b"))])
        );
        assert_eq!(
            parse_query("(a OR b) AND NOT (c d)").unwrap(),
            FtQuery::And(vec![
                FtQuery::Or(vec![w("a"), w("b")]),
                not(FtQuery::And(vec![w("c"), w("d")])),
            ])
        );
        assert_eq!(
            parse_query("a AND (b AND c)").unwrap(),
            FtQuery::And(vec![w("a"), w("b"), w("c")])
        );
        assert_eq!(parse_query("((a))").unwrap(), w("a"));
    }

    #[test]
    fn errors() {
        for bad in [
            "",
            "   ",
            "–",
            "\"v nebi",
            "(a",
            "a)",
            "()",
            "AND a",
            "a AND",
            "a OR",
            "OR a",
            "a OR OR b",
            "NOT a",
            "a OR NOT b",
            "NOT a NOT b",
            "a NOT NOT b",
            "a NOT",
            "*",
            "**",
            "?*",
            "a~3",
            "a-b~",
            "~",
            "\"a b\"~",
            "\"a b\"~x",
            "a NEAR/x b",
            "a NEAR",
            "NEAR a",
            "a NEAR NOT b",
            "a NEAR/2 b NEAR/3 c",
            "a NEAR (b c)",
            "a-b?",
            "a-b*",
        ] {
            assert!(parse_query(bad).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn wildcards_fuzzy_words_and_proximity() {
        let wild = |p: &str| FtQuery::Wildcard(p.into());
        assert_eq!(parse_query("n?bi").unwrap(), wild("n?bi"));
        assert_eq!(parse_query("ne*e").unwrap(), wild("ne*e"));
        assert_eq!(parse_query("*be").unwrap(), wild("*be"));
        assert_eq!(
            parse_query("vesmyr~").unwrap(),
            FtQuery::Fuzzy("vesmyr".into(), None)
        );
        assert_eq!(
            parse_query("vesmyr~1").unwrap(),
            FtQuery::Fuzzy("vesmyr".into(), Some(1))
        );
        assert_eq!(
            parse_query("\"nebe země\"~5").unwrap(),
            FtQuery::Near {
                parts: vec![w("nebe"), w("země")],
                distance: 5,
                ordered: true
            }
        );
        assert_eq!(parse_query("\"nebe země\"~0").unwrap(), w("nebe země"));
        assert_eq!(parse_query("\"nebe\"~3").unwrap(), w("nebe"));
        assert_eq!(
            parse_query("a NEAR/3 \"b c\" NEAR/3 (d OR e*) f").unwrap(),
            FtQuery::And(vec![
                FtQuery::Near {
                    parts: vec![
                        w("a"),
                        w("b c"),
                        FtQuery::Or(vec![w("d"), FtQuery::Prefix("e".into())]),
                    ],
                    distance: 3,
                    ordered: false,
                },
                w("f"),
            ])
        );
        assert_eq!(
            parse_query("a NEAR b OR c").unwrap(),
            FtQuery::Or(vec![
                FtQuery::Near {
                    parts: vec![w("a"), w("b")],
                    distance: DEFAULT_NEAR,
                    ordered: false
                },
                w("c"),
            ])
        );
        // In lower case, near is a word.
        assert_eq!(
            parse_query("a near b").unwrap(),
            FtQuery::And(vec![w("a"), w("near"), w("b")])
        );
    }
}
