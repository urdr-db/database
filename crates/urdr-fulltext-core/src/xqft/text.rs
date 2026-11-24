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
    #[must_use]
    pub fn of_str(text: &str) -> SearchText {
        let mut b = TextBuilder::default();
        b.push_text(text);
        b.finish()
    }
}

/// Builds a [`SearchText`] from pieces of text and paragraph breaks.
#[derive(Debug, Clone, Default)]
pub struct TextBuilder {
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

impl TextBuilder {
    /// Adds text. Text pushed in two pieces without a paragraph break
    /// between them reads as one text: a word may continue across them.
    pub fn push_text(&mut self, text: &str) {
        let mut text = text.to_owned();
        if let Some(carry) = self.carry.take() {
            // The carried word was not added yet.
            text.insert_str(0, &carry);
        }
        let segments: Vec<&str> = text.split_word_bounds().collect();
        let last_word = segments
            .len()
            .checked_sub(1)
            .filter(|&i| is_word(segments[i]));
        for (i, seg) in segments.iter().enumerate() {
            if Some(i) == last_word {
                // The last word may go on in the next piece.
                self.carry = Some((*seg).to_owned());
                continue;
            }
            self.segment(seg);
        }
    }

    fn segment(&mut self, seg: &str) {
        if is_word(seg) {
            self.word(seg);
        } else if seg.chars().any(ends_sentence) {
            self.new_sentence = true;
        }
    }

    fn word(&mut self, w: &str) {
        if self.para == 0 || self.new_paragraph {
            self.para += 1;
            self.sent += 1;
        } else if self.sent == 0 || self.new_sentence {
            self.sent += 1;
        }
        self.new_paragraph = false;
        self.new_sentence = false;
        let pos = i64::try_from(self.tokens.len()).unwrap_or(i64::MAX);
        self.tokens.push(SearchToken {
            text: w.to_owned(),
            pos,
            sent: self.sent,
            para: self.para,
        });
    }

    fn flush(&mut self) {
        if let Some(carry) = self.carry.take() {
            self.word(&carry);
        }
    }

    /// Ends the current paragraph, and the word in it.
    pub fn paragraph_break(&mut self) {
        self.flush();
        self.new_paragraph = true;
    }

    /// The text built.
    #[must_use]
    pub fn finish(mut self) -> SearchText {
        self.flush();
        SearchText {
            tokens: self.tokens,
        }
    }
}

/// The words of a query string. With wildcards, the wildcard syntax
/// (`.`, `.?`, `.*`, `.+`, `.{n,m}` and `\` escapes) stays inside words.
#[must_use]
pub fn query_tokens(text: &str, wildcards: bool) -> Vec<String> {
    if !wildcards {
        return text
            .split_word_bounds()
            .filter(|s| is_word(s))
            .map(str::to_owned)
            .collect();
    }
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
    out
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
        let mut b = TextBuilder::default();
        b.push_text("One two. Three!");
        b.paragraph_break();
        b.push_text("Four");
        b.push_text("teen five");
        b.paragraph_break();
        b.push_text("six");
        let t = b.finish();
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
