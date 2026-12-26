//! Character classes of XML 1.0 (fifth edition).

/// `Char` (production 2).
pub(crate) fn is_char(c: char) -> bool {
    matches!(u32::from(c), 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10_FFFF)
}

/// `RestrictedChar` of XML 1.1: allowed in a 1.1 document only as a
/// character reference.
pub(crate) fn is_restricted(c: char) -> bool {
    matches!(u32::from(c), 0x1..=0x8 | 0xB..=0xC | 0xE..=0x1F | 0x7F..=0x84 | 0x86..=0x9F)
}

/// A character a reference may produce: `Char`, which in XML 1.1 also
/// holds the C0 controls other than NUL.
pub(crate) fn is_referable(c: char, xml11: bool) -> bool {
    is_char(c) || (xml11 && matches!(u32::from(c), 0x1..=0x1F))
}

/// `S` (production 3).
pub(crate) fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// `NameStartChar` (production 4).
pub(crate) fn is_name_start(c: char) -> bool {
    matches!(c,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// `NameChar` (production 4a).
pub(crate) fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// May start a name ([`NAME_BYTE`]).
const START: u8 = 1;
/// May follow in a name ([`NAME_BYTE`]).
const FOLLOW: u8 = 2;

/// What each byte may be in a name, when it is an ASCII character:
/// [`START`], [`FOLLOW`], both or neither. Other bytes have neither: they
/// are parts of characters that are decoded to be tested.
const NAME_BYTE: [u8; 256] = {
    let mut table = [0; 256];
    let mut b = 0u8;
    while b < 0x80 {
        table[b as usize] = match b {
            b':' | b'A'..=b'Z' | b'_' | b'a'..=b'z' => START | FOLLOW,
            b'-' | b'.' | b'0'..=b'9' => FOLLOW,
            _ => 0,
        };
        b += 1;
    }
    table
};

/// `Name` (production 5).
pub(crate) fn is_name(s: &str) -> bool {
    // Most names are ASCII, which one pass over the bytes answers without
    // decoding and without a branch for each byte.
    if let [first, rest @ ..] = s.as_bytes() {
        let starts = NAME_BYTE[usize::from(*first)] & START != 0;
        if rest
            .iter()
            .fold(starts, |ok, &b| ok & (NAME_BYTE[usize::from(b)] != 0))
        {
            return true;
        }
        if s.is_ascii() {
            return false;
        }
    }
    let mut chars = s.chars();
    chars.next().is_some_and(is_name_start) && chars.all(is_name_char)
}

/// Whether `s` is a `Name` of ASCII characters without a colon, and so an
/// `NCName`: one pass over the bytes answers it for most names. `false`
/// says nothing.
pub(crate) fn is_ascii_ncname(s: &str) -> bool {
    let [first, rest @ ..] = s.as_bytes() else {
        return false;
    };
    let starts = (NAME_BYTE[usize::from(*first)] & START != 0) & (*first != b':');
    rest.iter().fold(starts, |ok, &b| {
        ok & (NAME_BYTE[usize::from(b)] != 0) & (b != b':')
    })
}

/// `NCName` from Namespaces in XML 1.0.
pub(crate) fn is_ncname(s: &str) -> bool {
    is_name(s) && !s.contains(':')
}

/// `PubidChar` (production 13).
pub(crate) fn is_pubid_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            ' ' | '\r'
                | '\n'
                | '-'
                | '\''
                | '('
                | ')'
                | '+'
                | ','
                | '.'
                | '/'
                | ':'
                | '='
                | '?'
                | ';'
                | '!'
                | '*'
                | '#'
                | '@'
                | '$'
                | '_'
                | '%'
        )
}

/// Line-end normalization for `version`: [`normalize_newlines`] for XML
/// 1.0; XML 1.1 also turns `\r\u{85}`, `\u{85}` and `\u{2028}` into `\n`
/// (XML 1.1, section 2.11).
pub(crate) fn normalize_line_ends(s: &str, xml11: bool) -> std::borrow::Cow<'_, str> {
    if !xml11 || !s.contains(['\u{85}', '\u{2028}']) {
        return normalize_newlines(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if matches!(chars.peek(), Some('\n' | '\u{85}')) {
                    chars.next();
                }
                out.push('\n');
            }
            '\u{85}' | '\u{2028}' => out.push('\n'),
            c => out.push(c),
        }
    }
    out.into()
}

/// Replaces `\r\n` and lone `\r` by `\n` (section 2.11).
pub(crate) fn normalize_newlines(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\r') {
        return s.into();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_names_answer_as_the_character_classes_do() {
        let by_class = |s: &str| {
            let mut chars = s.chars();
            chars.next().is_some_and(is_name_start) && chars.all(is_name_char)
        };
        let ascii: Vec<char> = (0u8..0x80).map(char::from).collect();
        assert!(!is_name(""));
        for &a in &ascii {
            for &b in &ascii {
                for s in [a.to_string(), format!("{a}{b}"), format!("x{a}{b}")] {
                    assert_eq!(is_name(&s), by_class(&s), "{s:?}");
                }
            }
        }
        for s in ["é", "aé", "a\u{B7}", "\u{300}a", "a\u{203F}b", "\u{2070}"] {
            assert_eq!(is_name(s), by_class(s), "{s:?}");
        }
    }
}
