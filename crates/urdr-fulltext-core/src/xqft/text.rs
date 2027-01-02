//! The text searched and the words of a query, cut into tokens.
//!
//! How text is cut into tokens, sentences and paragraphs is left to each
//! implementation by the specification. Urdr cuts words at Unicode word
//! boundaries (UAX #29), as its analyzers do. A sentence ends at `.`, `!`
//! or `?` (and their full-width and other script forms), and at a
//! paragraph end. The host decides where paragraphs end and calls
//! [`TextBuilder::paragraph_break`]; text it pushes in pieces without a
//! break between them reads as one text, so a word can go on from one
//! piece to the next.

use unicode_segmentation::UnicodeSegmentation;

use super::meter::word_bytes;
use super::{Meter, R};

/// One word of the searched text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchToken {
    /// The word as written.
    pub text: String,
    /// Its position: the number of words before it.
    pub pos: i64,
    /// Its sentence, counted from 1.
    pub sent: i64,
    /// Its paragraph, counted from 1.
    pub para: i64,
}

/// The searched text of one item, cut into tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchText {
    /// The tokens, in order.
    pub tokens: Vec<SearchToken>,
}

impl SearchText {
    /// The tokens of `text`, as one paragraph.
    ///
    /// # Errors
    /// [`XqftError::Stopped`](super::XqftError::Stopped) if the host
    /// stops the evaluation.
    pub fn of_str(text: &str, meter: &Meter<'_>) -> R<SearchText> {
        let mut b = TextBuilder::new(meter);
        b.push_text(text)?;
        b.finish()
    }
}

/// Builds a [`SearchText`] from pieces of text and paragraph breaks.
#[derive(Debug)]
pub struct TextBuilder<'m> {
    meter: &'m Meter<'m>,
    tokens: Vec<SearchToken>,
    sent: i64,
    para: i64,
    /// A sentence or paragraph ended since the last token.
    new_sentence: bool,
    new_paragraph: bool,
    /// A word continues from the previous piece of text (no break
    /// between the pieces).
    carry: Option<String>,
}

/// Whether `c` ends a sentence.
fn ends_sentence(c: char) -> bool {
    matches!(
        c,
        '.' | '!'
            | '?'
            | '\u{0589}'
            | '\u{061F}'
            | '\u{06D4}'
            | '\u{0964}'
            | '\u{3002}'
            | '\u{FF01}'
            | '\u{FF0E}'
            | '\u{FF1F}'
    )
}

/// Whether a word-boundary segment is a word.
fn is_word(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

impl<'m> TextBuilder<'m> {
    /// An empty text, its words counted in `meter`.
    #[must_use]
    pub fn new(meter: &'m Meter<'m>) -> Self {
        TextBuilder {
            meter,
            tokens: Vec::new(),
            sent: 0,
            para: 0,
            new_sentence: false,
            new_paragraph: false,
            carry: None,
        }
    }

    /// Adds text. Text pushed in two pieces without a paragraph break
    /// between them reads as one text: a word may continue across them.
    ///
    /// # Errors
    /// [`XqftError::Stopped`](super::XqftError::Stopped) if the host
    /// stops the evaluation.
    pub fn push_text(&mut self, text: &str) -> R<()> {
        // The carried word was not added yet.
        let carried = self.carry.take().map(|mut carry| {
            carry.push_str(text);
            carry
        });
        let text = carried.as_deref().unwrap_or(text);
        let mut segments = text.split_word_bounds().peekable();
        while let Some(seg) = segments.next() {
            self.meter.work(1 + seg.len() / 8)?;
            if segments.peek().is_none() && is_word(seg) {
                // The last word may go on in the next piece.
                self.carry = Some(seg.to_owned());
            } else {
                self.segment(seg)?;
            }
        }
        Ok(())
    }

    fn segment(&mut self, seg: &str) -> R<()> {
        if is_word(seg) {
            self.word(seg)?;
        } else if seg.chars().any(ends_sentence) {
            self.new_sentence = true;
        }
        Ok(())
    }

    fn word(&mut self, w: &str) -> R<()> {
        if self.para == 0 || self.new_paragraph {
            self.para += 1;
            self.sent += 1;
        } else if self.sent == 0 || self.new_sentence {
            self.sent += 1;
        }
        self.new_paragraph = false;
        self.new_sentence = false;
        let pos = i64::try_from(self.tokens.len()).unwrap_or(i64::MAX);
        self.meter
            .keep(size_of::<SearchToken>() - size_of::<String>() + word_bytes(w.len()))?;
        self.tokens.push(SearchToken {
            text: w.to_owned(),
            pos,
            sent: self.sent,
            para: self.para,
        });
        Ok(())
    }

    fn flush(&mut self) -> R<()> {
        match self.carry.take() {
            Some(carry) => self.word(&carry),
            None => Ok(()),
        }
    }

    /// Ends the current paragraph, and the word in it.
    ///
    /// # Errors
    /// [`XqftError::Stopped`](super::XqftError::Stopped) if the host
    /// stops the evaluation.
    pub fn paragraph_break(&mut self) -> R<()> {
        self.flush()?;
        self.new_paragraph = true;
        Ok(())
    }

    /// The text built.
    ///
    /// # Errors
    /// [`XqftError::Stopped`](super::XqftError::Stopped) if the host
    /// stops the evaluation.
    pub fn finish(mut self) -> R<SearchText> {
        self.flush()?;
        Ok(SearchText {
            tokens: self.tokens,
        })
    }
}

/// The words of a query string. With wildcards, the wildcard syntax
/// (`.`, `.?`, `.*`, `.+`, `.{n,m}` and `\` escapes) stays inside words.
///
/// # Errors
/// [`XqftError::Stopped`](super::XqftError::Stopped) if the host stops
/// the evaluation.
pub fn query_tokens(text: &str, wildcards: bool, meter: &Meter<'_>) -> R<Vec<String>> {
    if !wildcards {
        let mut out = Vec::new();
        for seg in text.split_word_bounds() {
            meter.work(1 + seg.len() / 8)?;
            if is_word(seg) {
                meter.grow(word_bytes(seg.len()))?;
                out.push(seg.to_owned());
            }
        }
        return Ok(out);
    }
    // The letters, and the words at their largest: one of each letter
    // that has a blank after it.
    meter.work(text.len())?;
    meter.grow(
        text.len()
            .saturating_mul(size_of::<char>() + word_bytes(1) / 2),
    )?;
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            let escaped = chars[i + 1];
            let inside = !cur.is_empty()
                && chars
                    .get(i + 2)
                    .is_some_and(|n| n.is_alphanumeric() || *n == '.' || *n == '\\');
            if escaped.is_alphanumeric() || inside {
                cur.push(c);
                cur.push(escaped);
            } else if !cur.is_empty() {
                // Escaped punctuation at the edge of a word is no part of
                // it, as the text's tokens leave it out (`specialist\.`).
                out.push(std::mem::take(&mut cur));
            }
            i += 2;
        } else if c == '.' {
            cur.push(c);
            i += 1;
            match chars.get(i) {
                Some(q @ ('?' | '*' | '+')) => {
                    cur.push(*q);
                    i += 1;
                }
                Some('{') => {
                    // `{n,m}` up to its closing brace.
                    while i < chars.len() {
                        cur.push(chars[i]);
                        i += 1;
                        if chars[i - 1] == '}' {
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else if c.is_alphanumeric() || is_joiner(c) {
            cur.push(c);
            i += 1;
        } else {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            i += 1;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    // A token of only an apostrophe or the like is no word.
    out.retain(|t| t.chars().any(|c| c.is_alphanumeric() || c == '.'));
    Ok(out)
}

/// Characters that join a word, as UAX #29 lets them (`don't`, `1.5`),
/// apart from `.`, which is a wildcard.
fn is_joiner(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '_' | '\u{00B7}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(t: &SearchText) -> Vec<(&str, i64, i64, i64)> {
        t.tokens
            .iter()
            .map(|t| (t.text.as_str(), t.pos, t.sent, t.para))
            .collect()
    }

    #[test]
    fn sentences_and_paragraphs() {
        let meter = Meter::unlimited();
        let mut b = TextBuilder::new(&meter);
        b.push_text("One two. Three!").expect("no limits");
        b.paragraph_break().expect("no limits");
        b.push_text("Four").expect("no limits");
        b.push_text("teen five").expect("no limits");
        b.paragraph_break().expect("no limits");
        b.push_text("six").expect("no limits");
        let t = b.finish().expect("no limits");
        assert_eq!(
            texts(&t),
            [
                ("One", 0, 1, 1),
                ("two", 1, 1, 1),
                ("Three", 2, 2, 1),
                ("Fourteen", 3, 3, 2),
                ("five", 4, 3, 2),
                ("six", 5, 4, 3)
            ]
        );
    }

    #[test]
    fn query_words() {
        let query_tokens = |t: &str, wildcards| {
            query_tokens(t, wildcards, &Meter::unlimited()).expect("no limits")
        };
        assert_eq!(
            query_tokens("web site, usability", false),
            ["web", "site", "usability"]
        );
        assert_eq!(
            query_tokens("improv.* .{2,3}ing x\\.y", true),
            ["improv.*", ".{2,3}ing", "x\\.y"]
        );
        assert_eq!(query_tokens("don't", true), ["don't"]);
        assert_eq!(
            query_tokens("specialist\\. nex.\\?", true),
            ["specialist", "nex."]
        );
    }
}
