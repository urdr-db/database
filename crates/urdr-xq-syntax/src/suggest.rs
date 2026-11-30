//! "Did you mean …?" for error messages: the known name closest to a
//! misspelt one.
//!
//! The measure is the edit distance: how many single-character changes
//! (insert, delete, replace, or swap two neighbours) turn one word into
//! the other. `retrun` is one swap from `return`, so it is suggested;
//! `count` is far from `concat`, so it is not. A suggestion is made only
//! when the distance is small for the word's length, so that a short
//! name is not "corrected" into an unrelated one.

/// The candidate closest to `word`, if one is close enough to be what
/// was meant: at most one change for words of up to four characters, two
/// up to eight, three beyond. Ties go to the first candidate. A
/// candidate equal to `word` is never returned.
#[must_use]
pub fn closest<'a, I>(word: &str, candidates: I) -> Option<&'a str>
where
    I: IntoIterator<Item = &'a str>,
{
    let len = word.chars().count();
    let limit = match len {
        0..=2 => return None,
        3..=4 => 1,
        5..=8 => 2,
        _ => 3,
    };
    let mut best: Option<(usize, &'a str)> = None;
    for c in candidates {
        if c == word {
            continue;
        }
        let d = distance(word, c);
        if d <= limit && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, c));
        }
    }
    best.map(|(_, c)| c)
}

/// The edit distance between `a` and `b`, counting an insertion, a
/// deletion, a replacement or a swap of two neighbouring characters as
/// one change each (optimal string alignment). Case differences count.
#[must_use]
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    // Three rows: two back, one back and the current one.
    let mut two_back = vec![0; b.len() + 1];
    let mut one_back: Vec<usize> = (0..=b.len()).collect();
    let mut row = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        row[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (one_back[j] + 1)
                .min(row[j - 1] + 1)
                .min(one_back[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(two_back[j - 2] + 1);
            }
            row[j] = d;
        }
        std::mem::swap(&mut two_back, &mut one_back);
        std::mem::swap(&mut one_back, &mut row);
    }
    one_back[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances() {
        assert_eq!(distance("retrun", "return"), 1);
        assert_eq!(distance("substring-befor", "substring-before"), 1);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("count", "concat"), 3);
    }

    #[test]
    fn suggestions() {
        let words = ["return", "order", "where"];
        assert_eq!(closest("retrun", words), Some("return"));
        assert_eq!(closest("return", words), None);
        assert_eq!(closest("xyz", words), None);
        assert_eq!(closest("count", ["concat", "contains"]), None);
        assert_eq!(closest("intger", ["integer", "int"]), Some("integer"));
    }
}
