//! The search-box syntax of `ft:search` and `ft:snippet` (FT-03,
//! decision `fulltext-functions`).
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
//! `NOT` binds tightest, then `AND`, then `OR`. The operators are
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Prefix(String),
    Phrase(String),
    And,
    Or,
    Not,
    Open,
    Close,
}

impl Token {
    fn describe(&self) -> String {
        match self {
            Token::Word(w) | Token::Prefix(w) => format!("word '{w}'"),
            Token::Phrase(p) => format!("phrase \"{p}\""),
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
            if has_word(phrase) {
                out.push(Token::Phrase(phrase.to_owned()));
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
                _ => out.extend(word_token(word)?),
            }
        }
    }
    Ok(out)
}

/// A bare word, or a prefix if it ends with `*`; `None` if it holds no
/// letter or digit.
fn word_token(word: &str) -> Result<Option<Token>, String> {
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
            Some(Token::Word(_) | Token::Prefix(_) | Token::Phrase(_) | Token::Not | Token::Open)
        )
    }

    /// `unary (AND? unary)*`.
    fn and(&mut self) -> Result<Option<FtQuery>, String> {
        if self.peek() == Some(&Token::And) {
            return Err("AND needs a part before it".into());
        }
        if self.peek() == Some(&Token::Or) {
            return Err("OR needs a part before it".into());
        }
        let mut parts = Vec::new();
        parts.extend(self.unary()?);
        loop {
            if self.peek() == Some(&Token::And) {
                self.at += 1;
                if !self.starts_operand() {
                    return Err("AND needs a part after it".into());
                }
            } else if !self.starts_operand() {
                break;
            }
            parts.extend(self.unary()?);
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
            Token::Word(w) | Token::Phrase(w) => Ok(Some(FtQuery::Words(w))),
            Token::Prefix(p) => Ok(Some(FtQuery::Prefix(p))),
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

/// Checks that every `NOT` is a part of an `AND` with a part to subtract
/// from; `in_and` says whether `q` is such a part.
fn check(q: &FtQuery, in_and: bool) -> Result<(), String> {
    const NOT_ALONE: &str =
        "NOT needs a part to subtract from, joined with AND, as in 'nebe NOT země'";
    match q {
        FtQuery::Words(_) | FtQuery::Prefix(_) => Ok(()),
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
            "ne*b",
            "**",
            "a-b*",
        ] {
            assert!(parse_query(bad).is_err(), "{bad:?} should be refused");
        }
    }
}
