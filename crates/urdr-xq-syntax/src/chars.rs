//! XML character classes (XML 1.0 fifth edition), used for names and literals.

/// `NameStartChar` without `:`.
pub(crate) fn is_name_start(c: char) -> bool {
    matches!(c,
        'A'..='Z' | '_' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// `NameChar` without `:`.
pub(crate) fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || matches!(c,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// A character a character reference may denote: XML 1.0 `Char`, plus
/// the C0 controls other than NUL in XML 1.1.
pub(crate) fn is_referable_char(c: char, xml11: bool) -> bool {
    is_xml_char(c) || (xml11 && matches!(c, '\u{1}'..='\u{1F}'))
}

/// End-of-line handling (XQuery 3.1, section A.2.3): CR LF and a lone CR
/// become LF; with XML 1.1 rules also NEL, CR NEL and LINE SEPARATOR.
pub(crate) fn eol(s: &str, xml11: bool) -> std::borrow::Cow<'_, str> {
    let special = |c: char| c == '\r' || (xml11 && matches!(c, '\u{85}' | '\u{2028}'));
    if !s.contains(special) {
        return s.into();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                out.push('\n');
                chars.next_if(|n| *n == '\n' || (xml11 && *n == '\u{85}'));
            }
            '\u{85}' | '\u{2028}' if xml11 => out.push('\n'),
            c => out.push(c),
        }
    }
    out.into()
}

/// XML 1.0 `Char`.
pub(crate) fn is_xml_char(c: char) -> bool {
    matches!(c,
        '\u{9}' | '\u{A}' | '\u{D}' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}'
        | '\u{10000}'..='\u{10FFFF}')
}

/// XML whitespace (`S`).
pub(crate) fn is_xml_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}
