//! URI references (RFC 3986): resolving a relative reference against a
//! base URI, for `xml:base` and the XQuery URI functions.

/// The parts of a URI reference (RFC 3986, section 3).
struct Parts<'a> {
    scheme: Option<&'a str>,
    authority: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

fn split(uri: &str) -> Parts<'_> {
    let (rest, fragment) = match uri.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (uri, None),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((r, q)) => (r, Some(q)),
        None => (rest, None),
    };
    let scheme_end = rest.find(':').filter(|&i| {
        let s = &rest[..i];
        !s.is_empty()
            && s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && !rest[..i].contains('/')
    });
    let (scheme, rest) = match scheme_end {
        Some(i) => (Some(&rest[..i]), &rest[i + 1..]),
        None => (None, rest),
    };
    let (authority, path) = match rest.strip_prefix("//") {
        Some(r) => match r.find('/') {
            Some(i) => (Some(&r[..i]), &r[i..]),
            None => (Some(r), ""),
        },
        None => (None, rest),
    };
    Parts {
        scheme,
        authority,
        path,
        query,
        fragment,
    }
}

/// Removes `.` and `..` segments (RFC 3986, section 5.2.4).
fn remove_dot_segments(path: &str) -> String {
    let mut input = path;
    let mut out: Vec<&str> = Vec::new();
    let absolute = path.starts_with('/');
    let trailing = path.ends_with("/.")
        || path.ends_with("/..")
        || path == "."
        || path == ".."
        || path.ends_with('/');
    if absolute {
        input = &input[1..];
    }
    for segment in input.split('/') {
        match segment {
            "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    // A trailing empty segment from "a/" is kept by the split; dot
    // segments at the end leave a trailing slash.
    let mut s = out.join("/");
    if trailing && !s.ends_with('/') && !s.is_empty() {
        s.push('/');
    }
    if absolute {
        s.insert(0, '/');
    }
    s
}

fn merge(base: &Parts<'_>, relative: &str) -> String {
    if base.authority.is_some() && base.path.is_empty() {
        return format!("/{relative}");
    }
    match base.path.rfind('/') {
        Some(i) => format!("{}{relative}", &base.path[..=i]),
        None => relative.to_owned(),
    }
}

/// Resolves the URI reference `relative` against the absolute URI `base`
/// (RFC 3986, section 5.2), removing `.` and `..` segments. `None` if
/// `base` has no scheme or has a fragment.
#[must_use]
pub fn resolve_reference(relative: &str, base: &str) -> Option<String> {
    let r = split(relative);
    if r.scheme.is_some() {
        return Some(relative.to_owned());
    }
    let b = split(base);
    let scheme = b.scheme?;
    if b.fragment.is_some() {
        return None;
    }
    let (authority, path, query) = if r.authority.is_some() {
        (r.authority, remove_dot_segments(r.path), r.query)
    } else if r.path.is_empty() {
        (b.authority, b.path.to_owned(), r.query.or(b.query))
    } else if r.path.starts_with('/') {
        (b.authority, remove_dot_segments(r.path), r.query)
    } else {
        (
            b.authority,
            remove_dot_segments(&merge(&b, r.path)),
            r.query,
        )
    };
    let mut out = format!("{scheme}:");
    if let Some(a) = authority {
        out.push_str("//");
        out.push_str(a);
    }
    out.push_str(&path);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = r.fragment {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// Whether `uri` has a scheme, which makes it absolute.
#[must_use]
pub fn has_scheme(uri: &str) -> bool {
    split(uri).scheme.is_some()
}
