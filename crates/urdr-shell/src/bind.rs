//! `\bind` and `\unbind`: values for a query's external variables.
//!
//! A query reads input from a variable it declares external, such as
//! `declare variable $word external;`, so the input never becomes query
//! text and cannot change what the query does. The shell keeps each bound
//! value and sends it with every query and `\explain` until `\unbind`.

use std::io::Write;

use urdr_client::{ClientError, Query, v1};

/// A bound variable: its name as written, and the value sent.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Binding {
    /// The name as the user wrote it, without `$`: `word` or `Q{uri}word`.
    name: String,
    namespace: String,
    local: String,
    /// The type it was bound as, for `\bind` to show: `xs:string`,
    /// another atomic type, `xml` or `json`.
    kind: String,
    /// The text given.
    text: String,
}

impl Binding {
    fn item(&self) -> v1::value_item::Kind {
        use v1::value_item::Kind;
        match self.kind.as_str() {
            "xs:string" => Kind::String(self.text.clone()),
            "xml" => Kind::Xml(self.text.clone()),
            "json" => Kind::Json(self.text.clone()),
            "xs:integer" => match self.text.trim().parse() {
                Ok(n) => Kind::Integer(n),
                Err(_) => self.atomic(),
            },
            _ => self.atomic(),
        }
    }

    fn atomic(&self) -> v1::value_item::Kind {
        v1::value_item::Kind::Atomic(v1::TypedAtomic {
            type_name: self.kind.clone(),
            lexical: self.text.clone(),
        })
    }

    fn variable(&self) -> v1::ExternalVariable {
        v1::ExternalVariable {
            namespace_uri: self.namespace.clone(),
            local_name: self.local.clone(),
            value: Some(v1::Value {
                items: vec![v1::ValueItem {
                    kind: Some(self.item()),
                }],
            }),
        }
    }
}

/// The bound variables, as values for a stylesheet's parameters.
pub(crate) fn parameters(bindings: &[Binding]) -> impl Iterator<Item = v1::ExternalVariable> + '_ {
    bindings.iter().map(Binding::variable)
}

/// Adds the bound variables to `query`.
pub(crate) fn apply(bindings: &[Binding], mut query: Query) -> Query {
    query
        .execute
        .variables
        .extend(bindings.iter().map(Binding::variable));
    query
}

fn usage() -> ClientError {
    ClientError::Config(
        "usage: \\bind NAME VALUE, or \\bind NAME as TYPE VALUE with TYPE an atomic type \
         such as xs:integer or xs:date, or xml or json"
            .into(),
    )
}

/// Splits a variable name into its namespace and local name: `word`,
/// `$word` or `Q{uri}word`.
fn parse_name(name: &str) -> Result<(String, String, String), ClientError> {
    let name = name.strip_prefix('$').unwrap_or(name);
    let (namespace, local) = match name.strip_prefix("Q{") {
        Some(rest) => rest
            .split_once('}')
            .ok_or_else(|| ClientError::Config(format!("{name}: a Q{{uri}} name needs a `}}`")))?,
        None => ("", name),
    };
    let good = !local.is_empty()
        && !local.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.')
        && local
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !good {
        return Err(ClientError::Config(format!(
            "{name} is not a variable name; write it as word or Q{{uri}}word, without a prefix"
        )));
    }
    Ok((name.into(), namespace.into(), local.into()))
}

/// Whether `word` names a type `\bind NAME as TYPE` accepts: `xml`,
/// `json`, a prefixed name such as `xs:date`, or `Q{uri}name`.
fn is_type(word: &str) -> bool {
    matches!(word, "xml" | "json")
        || word.starts_with("Q{")
        || word
            .split_once(':')
            .is_some_and(|(p, l)| !p.is_empty() && !l.is_empty())
}

/// `\bind`, with `rest` the line after the command name: lists the
/// bindings, or binds one.
pub(crate) fn bind(
    bindings: &mut Vec<Binding>,
    rest: &str,
    out: &mut dyn Write,
) -> Result<(), ClientError> {
    let rest = rest.trim();
    if rest.is_empty() {
        if bindings.is_empty() {
            writeln!(out, "no variables bound")?;
        }
        for b in bindings.iter() {
            writeln!(out, "${} as {} = {}", b.name, b.kind, b.text)?;
        }
        return Ok(());
    }
    let (name, value) = rest.split_once(char::is_whitespace).ok_or_else(usage)?;
    let (name, namespace, local) = parse_name(name)?;
    let value = value.trim_start();
    // `as TYPE VALUE`; anything else is a string.
    let (kind, text) = match value.split_once(char::is_whitespace) {
        Some(("as", typed)) => {
            let typed = typed.trim_start();
            let (kind, text) = typed
                .split_once(char::is_whitespace)
                .map_or((typed, ""), |(k, t)| (k, t.trim_start()));
            if !is_type(kind) {
                return Err(usage());
            }
            (kind, text)
        }
        _ => ("xs:string", value),
    };
    let binding = Binding {
        name,
        namespace,
        local,
        kind: kind.into(),
        text: text.into(),
    };
    match bindings
        .iter_mut()
        .find(|b| b.namespace == binding.namespace && b.local == binding.local)
    {
        Some(b) => *b = binding,
        None => bindings.push(binding),
    }
    Ok(())
}

/// `\unbind [NAME]`: forgets one binding, or all of them.
pub(crate) fn unbind(bindings: &mut Vec<Binding>, args: &[&str]) -> Result<(), ClientError> {
    match args {
        [] => bindings.clear(),
        [name] => {
            let (_, namespace, local) = parse_name(name)?;
            let before = bindings.len();
            bindings.retain(|b| !(b.namespace == namespace && b.local == local));
            if bindings.len() == before {
                return Err(ClientError::Config(format!("${name} is not bound")));
            }
        }
        _ => {
            return Err(ClientError::Config("usage: \\unbind [NAME]".into()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use v1::value_item::Kind;

    fn bound(lines: &[&str]) -> Vec<Binding> {
        let mut b = Vec::new();
        for line in lines {
            bind(&mut b, line, &mut Vec::new()).unwrap();
        }
        b
    }

    fn items(b: &[Binding]) -> Vec<(String, String, Kind)> {
        b.iter()
            .map(|b| {
                let v = b.variable();
                let kind = v.value.unwrap().items[0].kind.clone().unwrap();
                (v.namespace_uri, v.local_name, kind)
            })
            .collect()
    }

    #[test]
    fn strings_types_and_names() {
        let b = bound(&[
            "word  všemír and more ",
            "$n as xs:integer 42",
            "big as xs:integer 99999999999999999999",
            "Q{urn:x}d as xs:date 2026-11-23",
            "doc as xml <a>1</a>",
            "j as json {\"a\": [1, 2]}",
            "e as xs:string",
        ]);
        let atomic = |t: &str, l: &str| {
            Kind::Atomic(v1::TypedAtomic {
                type_name: t.into(),
                lexical: l.into(),
            })
        };
        assert_eq!(
            items(&b),
            [
                (
                    "".into(),
                    "word".into(),
                    Kind::String("všemír and more".into())
                ),
                ("".into(), "n".into(), Kind::Integer(42)),
                (
                    "".into(),
                    "big".into(),
                    atomic("xs:integer", "99999999999999999999")
                ),
                ("urn:x".into(), "d".into(), atomic("xs:date", "2026-11-23")),
                ("".into(), "doc".into(), Kind::Xml("<a>1</a>".into())),
                ("".into(), "j".into(), Kind::Json("{\"a\": [1, 2]}".into())),
                ("".into(), "e".into(), Kind::String(String::new())),
            ]
        );
    }

    #[test]
    fn binding_again_replaces_and_unbind_forgets() {
        let mut b = bound(&["w one", "$w two", "x 1"]);
        assert_eq!(b.len(), 2);
        assert_eq!(items(&b)[0].2, Kind::String("two".into()));
        let mut out = Vec::new();
        bind(&mut b, "", &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "$w as xs:string = two\n$x as xs:string = 1\n"
        );
        unbind(&mut b, &["$w"]).unwrap();
        assert_eq!(b.len(), 1);
        assert!(unbind(&mut b, &["w"]).is_err());
        unbind(&mut b, &[]).unwrap();
        assert!(b.is_empty());
    }

    #[test]
    fn mistakes() {
        let mut b = Vec::new();
        for bad in ["w", "1w x", "a:b x", "Q{urn:x x", "w as integer 5"] {
            assert!(bind(&mut b, bad, &mut Vec::new()).is_err(), "{bad}");
        }
        assert!(b.is_empty());
    }
}
