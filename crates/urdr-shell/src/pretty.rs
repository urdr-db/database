//! Indented output for people. Mixed content is never touched: an element
//! that holds text next to other nodes is printed exactly as it came, so
//! TEI and other prose keeps its spacing.

/// A piece of serialized markup.
#[derive(Debug)]
enum Token<'a> {
    /// `<a ...>`
    Start(&'a str),
    /// `</a>`
    End(&'a str),
    /// `<a/>`, a comment, a processing instruction or a CDATA section.
    Other(&'a str),
    /// Character data.
    Text(&'a str),
}

fn tokens(xml: &str) -> Option<Vec<Token<'_>>> {
    let mut out = Vec::new();
    let mut rest = xml;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('<') {
            let end = if after.starts_with("!--") {
                rest.find("-->")? + 3
            } else if after.starts_with("![CDATA[") {
                rest.find("]]>")? + 3
            } else if after.starts_with('?') {
                rest.find("?>")? + 2
            } else {
                tag_end(rest)? + 1
            };
            let tag = &rest[..end];
            out.push(if tag.starts_with("</") {
                Token::End(tag)
            } else if tag.starts_with("<!") || tag.starts_with("<?") || tag.ends_with("/>") {
                Token::Other(tag)
            } else {
                Token::Start(tag)
            });
            rest = &rest[end..];
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            out.push(Token::Text(&rest[..end]));
            rest = &rest[end..];
        }
    }
    Some(out)
}

/// The index of the `>` that closes the tag at the start of `s`, skipping
/// `>` inside quoted attribute values.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// `xml` with element-only content indented by two spaces per level. Text
/// that is not well-formed markup comes back unchanged.
pub(crate) fn xml(xml: &str) -> String {
    let Some(tokens) = tokens(xml) else {
        return xml.to_owned();
    };
    let mut out = String::new();
    let mut i = 0;
    let mut first = true;
    while i < tokens.len() {
        match write_node(&tokens, i, 0, &mut out, &mut first) {
            Some(next) => i = next,
            None => return xml.to_owned(),
        }
    }
    out
}

/// Index just past the end tag matching the start tag at `start`.
fn element_end(tokens: &[Token<'_>], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(start) {
        match t {
            Token::Start(_) => depth += 1,
            Token::End(_) => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn line(out: &mut String, first: &mut bool, level: usize, text: &str) {
    if !*first {
        out.push('\n');
    }
    *first = false;
    out.push_str(&"  ".repeat(level));
    out.push_str(text);
}

/// Writes the node at `i`; returns the index after it.
fn write_node(
    tokens: &[Token<'_>],
    i: usize,
    level: usize,
    out: &mut String,
    first: &mut bool,
) -> Option<usize> {
    match tokens[i] {
        Token::Text(t) => {
            if !t.trim().is_empty() {
                line(out, first, level, t);
            }
            Some(i + 1)
        }
        Token::Other(t) => {
            line(out, first, level, t);
            Some(i + 1)
        }
        Token::End(_) => None,
        Token::Start(tag) => {
            let end = element_end(tokens, i)?;
            let children = &tokens[i + 1..end - 1];
            let mixed = has_own_text(children);
            let has_elements = children.iter().any(|t| !matches!(t, Token::Text(_)));
            if mixed || !has_elements {
                // As it came: prose, or a leaf with only text.
                let raw: String = tokens[i..end].iter().map(token_text).collect();
                line(out, first, level, &raw);
            } else {
                line(out, first, level, tag);
                let mut k = i + 1;
                while k < end - 1 {
                    k = write_node(tokens, k, level + 1, out, first)?;
                }
                line(out, first, level, token_text(&tokens[end - 1]));
            }
            Some(end)
        }
    }
}

/// Whether `children`, an element's content, holds text other than white
/// space outside its child elements. One pass: counting the open elements
/// again before each text made a 170 KB dictionary file take 140 ms.
fn has_own_text(children: &[Token<'_>]) -> bool {
    let mut depth = 0usize;
    for t in children {
        match t {
            Token::Start(_) => depth += 1,
            Token::End(_) => depth = depth.saturating_sub(1),
            Token::Text(s) if depth == 0 && !s.trim().is_empty() => return true,
            _ => {}
        }
    }
    false
}

fn token_text<'a>(t: &Token<'a>) -> &'a str {
    match *t {
        Token::Start(s) | Token::End(s) | Token::Other(s) | Token::Text(s) => s,
    }
}

/// JSON re-indented, or unchanged if it does not parse.
pub(crate) fn json(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_only_content_is_indented() {
        assert_eq!(
            xml("<r><e n=\"a>b\"><f/></e><!-- c --><g>text</g></r>"),
            "<r>\n  <e n=\"a>b\">\n    <f/>\n  </e>\n  <!-- c -->\n  <g>text</g>\n</r>"
        );
    }

    #[test]
    fn mixed_content_is_left_alone() {
        let prose = "<p>The <hi rend=\"i\">Flora</hi> of <name>Haller</name>.</p>";
        assert_eq!(xml(prose), prose);
        assert_eq!(
            xml(&format!("<div>{prose}</div>")),
            format!("<div>\n  {prose}\n</div>")
        );
    }

    #[test]
    fn text_inside_children_is_not_their_parents() {
        assert_eq!(
            xml("<r><a>x</a> <b><c>y</c>z</b></r>"),
            "<r>\n  <a>x</a>\n  <b><c>y</c>z</b>\n</r>"
        );
        assert!(tokens("<a/>t").is_some_and(|t| has_own_text(&t)));
        assert!(tokens("<a>t</a> ").is_some_and(|t| !has_own_text(&t)));
    }

    #[test]
    fn other_text_is_unchanged() {
        assert_eq!(xml("42"), "42");
        assert_eq!(xml("<a><b></a>"), "<a><b></a>");
        assert_eq!(
            json("{\"a\":[1,2]}"),
            "{\n  \"a\": [\n    1,\n    2\n  ]\n}"
        );
        assert_eq!(json("not json"), "not json");
    }
}
