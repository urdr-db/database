//! Datatype libraries: the built-in one (`string` and `token`) and the
//! XML Schema datatypes (`http://www.w3.org/2001/XMLSchema-datatypes`),
//! as the RELAX NG specification and its "Guidelines for using W3C XML
//! Schema Datatypes with RELAX NG" describe them.

use std::sync::Arc;

use urdr_xdm::{AtomicType, AtomicValue};
use urdr_xsd_regex::Regex;
use urdr_xsd_types::PrefixResolver;
use urdr_xsd_types::restriction::{Facets, Patterns, WhiteSpace, equal};

/// The namespace URI of the XML Schema datatype library.
pub const XSD_DATATYPES: &str = "http://www.w3.org/2001/XMLSchema-datatypes";

/// Prefixes for QName values: in-scope namespaces of an element, and the
/// namespace unprefixed names take.
#[derive(Debug, Clone, Default)]
pub(super) struct Context {
    pub(super) bindings: Vec<(Arc<str>, Arc<str>)>,
    /// The namespace of unprefixed names: in a schema, the `ns` attribute
    /// in scope; in a document, the default namespace.
    pub(super) default: String,
}

impl PrefixResolver for Context {
    fn resolve(&self, prefix: &str) -> Option<String> {
        if prefix.is_empty() {
            return Some(self.default.clone());
        }
        if prefix == "xml" {
            return Some(urdr_xdm::XML_NAMESPACE.to_owned());
        }
        self.bindings
            .iter()
            .rev()
            .find(|(p, _)| &**p == prefix)
            .map(|(_, u)| u.to_string())
    }
}

/// What kind of value an XML Schema datatype holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Atomic(AtomicType),
    /// `NMTOKENS`, `IDREFS` and `ENTITIES`: lists of the item type.
    List(AtomicType),
}

/// A datatype with its parameters.
#[derive(Debug, Clone)]
pub(super) enum Datatype {
    /// Built-in `string`: any string, compared as is.
    String,
    /// Built-in `token`: any string, compared after collapsing whitespace.
    Token,
    /// An XML Schema datatype restricted by facets.
    Xsd { kind: Kind, facets: Box<Facets> },
}

impl Datatype {
    /// The datatype `name` of `library`, with `params` (name and value)
    /// as facets.
    ///
    /// # Errors
    /// A message when the library, the type or a parameter is unknown or
    /// a parameter's value is not usable.
    pub(super) fn new(
        library: &str,
        name: &str,
        params: &[(String, String)],
    ) -> Result<Datatype, String> {
        match library {
            "" => {
                if let Some((p, _)) = params.first() {
                    return Err(format!(
                        "the built-in datatype '{name}' takes no parameters (found '{p}')"
                    ));
                }
                match name {
                    "string" => Ok(Datatype::String),
                    "token" => Ok(Datatype::Token),
                    _ => Err(format!(
                        "the built-in datatype library has no type '{name}'"
                    )),
                }
            }
            XSD_DATATYPES => {
                let kind =
                    xsd_kind(name).ok_or_else(|| format!("XML Schema has no datatype '{name}'"))?;
                let facets = facets(kind, name, params)?;
                Ok(Datatype::Xsd {
                    kind,
                    facets: Box::new(facets),
                })
            }
            _ => Err(format!("unknown datatype library '{library}'")),
        }
    }

    /// Whether `s` is a value of the datatype; `cx` resolves prefixes.
    ///
    /// # Errors
    /// Why it is not.
    pub(super) fn allows(&self, s: &str, cx: &dyn PrefixResolver) -> Result<(), String> {
        self.parse(s, cx).map(|_| ())
    }

    /// The value `s` denotes, as atomic values (none for the built-in
    /// types), or why it is not a value of the datatype.
    fn parse(&self, s: &str, cx: &dyn PrefixResolver) -> Result<Vec<AtomicValue>, String> {
        match self {
            Datatype::String | Datatype::Token => Ok(Vec::new()),
            Datatype::Xsd { kind, facets } => {
                let (lexical, values) = match *kind {
                    Kind::Atomic(a) => {
                        let ws = facets.white_space.unwrap_or_else(|| WhiteSpace::of(a));
                        let lexical = ws.apply(s).into_owned();
                        let v =
                            urdr_xsd_types::parse(a, &lexical, cx).map_err(|e| e.to_string())?;
                        (lexical, vec![v])
                    }
                    Kind::List(item) => {
                        let lexical = urdr_xsd_types::collapse(s).into_owned();
                        let mut values = Vec::new();
                        for part in lexical.split(' ').filter(|p| !p.is_empty()) {
                            values.push(
                                urdr_xsd_types::parse(item, part, cx).map_err(|e| e.to_string())?,
                            );
                        }
                        if values.is_empty() {
                            return Err("an empty list".into());
                        }
                        (lexical, values)
                    }
                };
                facets
                    .check(&lexical, &values, matches!(kind, Kind::List(_)))
                    .map_err(|rule| format!("'{lexical}' breaks a facet ({rule})"))?;
                Ok(values)
            }
        }
    }
}

/// A `value` pattern: one value of a datatype.
#[derive(Debug, Clone)]
pub(super) struct Value {
    datatype: Datatype,
    /// The value as written, for the built-in types.
    text: String,
    /// The value it denotes, for XML Schema types.
    values: Vec<AtomicValue>,
}

impl Value {
    /// The value `text` of `datatype`, with prefixes resolved by `cx`.
    ///
    /// # Errors
    /// A message when `text` is not a value of the datatype.
    pub(super) fn new(datatype: Datatype, text: &str, cx: &Context) -> Result<Value, String> {
        let values = datatype
            .parse(text, cx)
            .map_err(|e| format!("'{text}' is not a value of its datatype: {e}"))?;
        Ok(Value {
            datatype,
            text: text.to_owned(),
            values,
        })
    }

    /// The value as the schema writes it.
    pub(super) fn text(&self) -> &str {
        &self.text
    }

    /// Whether `s` denotes this value.
    pub(super) fn matches(&self, s: &str, cx: &dyn PrefixResolver) -> bool {
        match &self.datatype {
            Datatype::String => s == self.text,
            Datatype::Token => collapse(s) == collapse(&self.text),
            Datatype::Xsd { .. } => self.datatype.parse(s, cx).is_ok_and(|v| {
                v.len() == self.values.len() && v.iter().zip(&self.values).all(|(a, b)| equal(a, b))
            }),
        }
    }
}

fn collapse(s: &str) -> String {
    s.split([' ', '\t', '\n', '\r'])
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn xsd_kind(name: &str) -> Option<Kind> {
    match name {
        "NMTOKENS" => Some(Kind::List(AtomicType::NmToken)),
        "IDREFS" => Some(Kind::List(AtomicType::IdRef)),
        "ENTITIES" => Some(Kind::List(AtomicType::Entity)),
        "anyAtomicType" | "untypedAtomic" | "anySimpleType" => None,
        _ => AtomicType::from_local_name(name).map(Kind::Atomic),
    }
}

/// Which facets a type allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// String-like and binary types, and lists: `length` and its kin.
    Length,
    /// Ordered types: the four bounds.
    Ordered,
    /// `xs:decimal` and its subtypes: bounds and digits.
    Decimal,
    /// `xs:boolean`: only `pattern`.
    PatternOnly,
}

fn family(kind: Kind) -> Family {
    let a = match kind {
        Kind::List(_) => return Family::Length,
        Kind::Atomic(a) => a,
    };
    match a.primitive() {
        AtomicType::String
        | AtomicType::AnyUri
        | AtomicType::QName
        | AtomicType::Notation
        | AtomicType::HexBinary
        | AtomicType::Base64Binary => Family::Length,
        AtomicType::Decimal => Family::Decimal,
        AtomicType::Boolean => Family::PatternOnly,
        _ => Family::Ordered,
    }
}

fn facets(kind: Kind, name: &str, params: &[(String, String)]) -> Result<Facets, String> {
    let mut f = Facets::default();
    let fam = family(kind);
    let mut seen: Vec<&str> = Vec::new();
    for (p, v) in params {
        if p != "pattern" {
            if seen.contains(&p.as_str()) {
                return Err(format!("the parameter '{p}' is given twice"));
            }
            seen.push(p);
        }
        let not_for = || format!("the parameter '{p}' does not apply to '{name}'");
        let count = |v: &str| -> Result<u64, String> {
            let t = v.trim();
            let t = t.strip_prefix('+').unwrap_or(t);
            t.parse::<u64>()
                .map_err(|_| format!("'{v}' is not a valid value for '{p}'"))
        };
        let bound = |v: &str| -> Result<AtomicValue, String> {
            let Kind::Atomic(a) = kind else {
                return Err(not_for());
            };
            if !matches!(fam, Family::Ordered | Family::Decimal) {
                return Err(not_for());
            }
            urdr_xsd_types::parse(a, &WhiteSpace::of(a).apply(v), &urdr_xsd_types::NoPrefixes)
                .map_err(|e| format!("'{v}' is not a valid value for '{p}': {e}"))
        };
        match p.as_str() {
            "length" | "minLength" | "maxLength" => {
                if fam != Family::Length {
                    return Err(not_for());
                }
                let n = Some(count(v)?);
                match p.as_str() {
                    "length" => f.length = n,
                    "minLength" => f.min_length = n,
                    _ => f.max_length = n,
                }
            }
            "pattern" => {
                let r = Regex::xsd(v).map_err(|e| format!("pattern '{v}': {e}"))?;
                f.patterns.push(Patterns {
                    sources: vec![v.clone()],
                    compiled: vec![r],
                });
            }
            "minInclusive" => f.min_inclusive = Some(bound(v)?),
            "minExclusive" => f.min_exclusive = Some(bound(v)?),
            "maxInclusive" => f.max_inclusive = Some(bound(v)?),
            "maxExclusive" => f.max_exclusive = Some(bound(v)?),
            "totalDigits" | "fractionDigits" => {
                if fam != Family::Decimal {
                    return Err(not_for());
                }
                let n = u32::try_from(count(v)?).map_err(|_| format!("'{v}' is too large"))?;
                if p == "totalDigits" {
                    if n == 0 {
                        return Err("totalDigits must be positive".into());
                    }
                    f.total_digits = Some(n);
                } else {
                    f.fraction_digits = Some(n);
                }
            }
            "enumeration" | "whiteSpace" => {
                return Err(format!(
                    "the parameter '{p}' is not allowed in RELAX NG (use value and choice)"
                ));
            }
            _ => return Err(format!("unknown parameter '{p}' for '{name}'")),
        }
    }
    if let (Some(lo), Some(hi)) = (f.min_length, f.max_length)
        && lo > hi
    {
        return Err("minLength is greater than maxLength".into());
    }
    Ok(f)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use super::*;

    fn cx() -> Context {
        Context::default()
    }

    #[test]
    fn builtin_types() {
        assert!(Datatype::new("", "string", &[]).is_ok());
        assert!(Datatype::new("", "integer", &[]).is_err());
        assert!(Datatype::new("", "token", &[("length".into(), "1".into())]).is_err());
        let v = Value::new(Datatype::Token, " a  b ", &cx()).unwrap();
        assert!(v.matches("a b", &cx()));
        let v = Value::new(Datatype::String, "a b", &cx()).unwrap();
        assert!(!v.matches(" a b", &cx()));
    }

    #[test]
    fn xsd_types_with_facets() {
        let int = Datatype::new(
            XSD_DATATYPES,
            "integer",
            &[("maxInclusive".into(), "10".into())],
        )
        .unwrap();
        assert!(int.allows(" 7 ", &cx()).is_ok());
        assert!(int.allows("11", &cx()).is_err());
        assert!(int.allows("x", &cx()).is_err());
        assert!(Datatype::new(XSD_DATATYPES, "integer", &[("length".into(), "1".into())]).is_err());
        assert!(
            Datatype::new(
                XSD_DATATYPES,
                "string",
                &[("whiteSpace".into(), "collapse".into())]
            )
            .is_err()
        );
        let toks =
            Datatype::new(XSD_DATATYPES, "NMTOKENS", &[("length".into(), "2".into())]).unwrap();
        assert!(toks.allows("a b", &cx()).is_ok());
        assert!(toks.allows("a", &cx()).is_err());
    }

    #[test]
    fn xsd_values_compare_in_the_value_space() {
        let d = Datatype::new(XSD_DATATYPES, "integer", &[]).unwrap();
        let v = Value::new(d, "010", &cx()).unwrap();
        assert!(v.matches("+10", &cx()));
        assert!(!v.matches("11", &cx()));
    }
}
