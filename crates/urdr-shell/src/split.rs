//! Where one statement ends.
//!
//! A backslash command is one line. A query runs once a line ends with `;`
//! outside brackets, strings and comments, unless that `;` ends a prolog
//! declaration (`declare ...;`, `import ...;`, `xquery version ...;`,
//! `module ...;`), which XQuery itself ends with `;`.

/// Prolog statements that XQuery ends with `;`.
const PROLOG: [&str; 4] = ["declare", "import", "xquery", "module"];

/// Scans `text` and returns the byte offsets of every `;` at the top level
/// (outside brackets, string literals and comments).
fn top_level_semicolons(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut comment = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        if comment > 0 {
            if b == b':' && next == Some(b')') {
                comment -= 1;
                i += 1;
            } else if b == b'(' && next == Some(b':') {
                comment += 1;
                i += 1;
            }
        } else if let Some(q) = quote {
            if b == q {
                // A doubled quote is an escaped quote.
                if next == Some(q) {
                    i += 1;
                } else {
                    quote = None;
                }
            }
        } else {
            match b {
                b'(' if next == Some(b':') => {
                    comment = 1;
                    i += 1;
                }
                b'"' | b'\'' => quote = Some(b),
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                b';' if depth == 0 => out.push(i),
                _ => {}
            }
        }
        i += 1;
    }
    out
}

/// If `buffer` holds a whole query (it ends with a top-level `;` that is
/// not the end of a prolog declaration), the query without that `;`.
pub(crate) fn complete_query(buffer: &str) -> Option<&str> {
    let trimmed = buffer.trim_end();
    if !trimmed.ends_with(';') {
        return None;
    }
    let semis = top_level_semicolons(trimmed);
    let last = *semis.last()?;
    if last != trimmed.len() - 1 {
        return None;
    }
    let previous = semis.len().checked_sub(2).map_or(0, |i| semis[i] + 1);
    let statement = trimmed[previous..last].trim_start();
    let first_word = statement
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("");
    if PROLOG.contains(&first_word) {
        return None;
    }
    let query = trimmed[..last].trim();
    (!query.is_empty()).then_some(query)
}

/// Splits a script into statements: backslash command lines, and queries
/// ended as in the shell. A last query without `;` at the end of the
/// script counts too.
pub(crate) fn split_script(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buffer = String::new();
    for line in text.lines() {
        if buffer.trim().is_empty() && line.trim_start().starts_with('\\') {
            out.push(line.trim().to_owned());
            buffer.clear();
            continue;
        }
        buffer.push_str(line);
        buffer.push('\n');
        if let Some(query) = complete_query(&buffer) {
            out.push(query.to_owned());
            buffer.clear();
        }
    }
    if !buffer.trim().is_empty() {
        out.push(buffer.trim().to_owned());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_end_with_a_top_level_semicolon() {
        assert_eq!(complete_query("//entry;"), Some("//entry"));
        assert_eq!(complete_query("//entry"), None);
        assert_eq!(complete_query("//entry[\n"), None);
        assert_eq!(
            complete_query("for $e in //e\nreturn $e;\n"),
            Some("for $e in //e\nreturn $e")
        );
        assert_eq!(complete_query("\"a;\""), None);
        assert_eq!(complete_query("'it''s;'"), None);
        assert_eq!(complete_query("1 (: done; :)"), None);
        assert_eq!(complete_query("1 (: (: ; :) :);"), Some("1 (: (: ; :) :)"));
        assert_eq!(complete_query("{ 1;"), None);
        assert_eq!(complete_query(";"), None);
    }

    #[test]
    fn prolog_semicolons_do_not_end_a_query() {
        assert_eq!(complete_query("declare variable $x external;"), None);
        assert_eq!(complete_query("xquery version \"3.1\";\n"), None);
        assert_eq!(
            complete_query("declare variable $x external;\n$x;"),
            Some("declare variable $x external;\n$x")
        );
        assert_eq!(
            complete_query("declare function local:f() { 1 };\nlocal:f();"),
            Some("declare function local:f() { 1 };\nlocal:f()")
        );
    }

    #[test]
    fn scripts_split_into_statements() {
        let script =
            "\\context dict a.xml\n//e;\ndeclare variable $x external;\n$x;\n\\quit\ncount(//e)\n";
        assert_eq!(
            split_script(script),
            [
                "\\context dict a.xml",
                "//e",
                "declare variable $x external;\n$x",
                "\\quit",
                "count(//e)"
            ]
        );
    }
}
