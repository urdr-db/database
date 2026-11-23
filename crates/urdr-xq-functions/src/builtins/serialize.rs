//! `fn:serialize` (XPath and XQuery Functions 3.1, section 14.6.4), on the
//! serializer of `urdr-xml-serialize`.

use urdr_xdm::{AtomicType, AtomicValue, Item, Payload, Sequence, XdmResult};
use urdr_xml_serialize::{ElementName, Params, is_parameter_document, serialize};

use super::{atomize, string, type_error};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if local != "serialize" {
        return None;
    }
    Some(run(&args[0], args.get(1)))
}

fn run(input: &Sequence, options: Option<&Sequence>) -> XdmResult<Sequence> {
    // The function's defaults differ from the serializer's in one place:
    // no XML declaration.
    let mut params = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    match options.map(Sequence::as_slice) {
        None | Some([]) => {}
        Some([Item::Node(n)]) if is_parameter_document(n) => params.apply_document(n)?,
        Some([Item::Map(m)]) => apply_options(&mut params, m)?,
        Some(_) => {
            return Err(type_error(
                "the options of fn:serialize must be a map or an output:serialization-parameters element",
            ));
        }
    }
    Ok(string(serialize(input, &params)?))
}

/// Sets the serialization parameters an options map of `fn:serialize`
/// gives (section 14.6.4), such as `map { "indent": true() }`, over
/// `params`. Keys that are not strings are ignored, as are parameters the
/// map does not name.
///
/// # Errors
/// `XPTY0004` for a value of the wrong type, and the serializer's errors
/// (`SEPM0016`) for a value it does not accept.
pub fn apply_options(params: &mut Params, options: &urdr_xdm::XdmMap) -> XdmResult<()> {
    for (key, value) in options.iter() {
        if let Payload::String(name) = key.payload() {
            option(params, name, value)?;
        }
    }
    Ok(())
}

const BOOLEANS: &[&str] = &[
    "allow-duplicate-names",
    "byte-order-mark",
    "escape-uri-attributes",
    "include-content-type",
    "indent",
    "omit-xml-declaration",
    "standalone",
    "undeclare-prefixes",
];
const STRINGS: &[&str] = &[
    "doctype-public",
    "doctype-system",
    "encoding",
    "item-separator",
    "json-node-output-method",
    "media-type",
    "method",
    "normalization-form",
    "version",
];

fn wrong_type(name: &str, expected: &str) -> urdr_xdm::XdmError {
    type_error(format!(
        "the serialization option {name} must be {expected}"
    ))
}

/// Sets one entry of an options map; entries with other names are ignored.
fn option(params: &mut Params, name: &str, value: &Sequence) -> XdmResult<()> {
    let no_prefixes = |_: &str| None;
    let atoms = || atomize(value);
    let one = |expected: &str| -> XdmResult<Option<AtomicValue>> {
        let mut a = atoms()?;
        match a.len() {
            0 => Ok(None),
            1 => Ok(a.pop()),
            _ => Err(wrong_type(name, expected)),
        }
    };
    if BOOLEANS.contains(&name) {
        let Some(a) = one("one xs:boolean")? else {
            return Ok(());
        };
        let b = match a.payload() {
            Payload::Boolean(b) => *b,
            // Function conversion casts untyped values to the declared type.
            Payload::String(s) if a.type_annotation() == AtomicType::UntypedAtomic => {
                match s.trim() {
                    "true" | "1" => true,
                    "false" | "0" => false,
                    _ => {
                        return Err(urdr_xdm::XdmError::new(
                            "FORG0001",
                            format!("{s:?} is not an xs:boolean"),
                        ));
                    }
                }
            }
            _ => return Err(wrong_type(name, "an xs:boolean")),
        };
        return params.set(name, if b { "yes" } else { "no" }, &no_prefixes);
    }
    if STRINGS.contains(&name) {
        let Some(a) = one("one xs:string")? else {
            return Ok(());
        };
        let text = match a.payload() {
            Payload::String(s) if a.type_annotation() != AtomicType::AnyUri => s.to_string(),
            // method may also be a QName (an extension method).
            Payload::QName(q) if name.ends_with("method") => match q.namespace() {
                Some(ns) if !ns.is_empty() => format!("Q{{{ns}}}{}", q.local_name()),
                _ => q.local_name().to_owned(),
            },
            _ => return Err(wrong_type(name, "an xs:string")),
        };
        return params.set(name, &text, &no_prefixes);
    }
    match name {
        "html-version" => {
            let Some(a) = one("one xs:decimal")? else {
                return Ok(());
            };
            if !a.is_numeric() {
                return Err(wrong_type(name, "an xs:decimal"));
            }
            params.set(name, &urdr_xsd_types::to_string(&a), &no_prefixes)
        }
        "cdata-section-elements" | "suppress-indentation" => {
            let mut names = Vec::new();
            for a in atoms()? {
                let Payload::QName(q) = a.payload() else {
                    return Err(wrong_type(name, "a sequence of xs:QName"));
                };
                names.push(ElementName::new(
                    q.namespace().unwrap_or(""),
                    q.local_name(),
                ));
            }
            if name == "cdata-section-elements" {
                params.cdata_section_elements = names;
            } else {
                params.suppress_indentation = names;
            }
            Ok(())
        }
        "use-character-maps" => {
            let maps = match value.as_slice() {
                [] => return Ok(()),
                [Item::Map(m)] => m,
                _ => return Err(wrong_type(name, "a map of strings")),
            };
            params.character_maps.clear();
            for (key, mapped) in maps.iter() {
                let Payload::String(k) = key.payload() else {
                    return Err(wrong_type(name, "a map with xs:string keys"));
                };
                let mut chars = k.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else {
                    return Err(urdr_xdm::XdmError::new(
                        "SEPM0016",
                        format!("the character map key {k:?} is not one character"),
                    ));
                };
                let mapped = match mapped.as_slice() {
                    [Item::Atomic(a)] if matches!(a.payload(), Payload::String(_)) => {
                        urdr_xsd_types::to_string(a)
                    }
                    _ => return Err(wrong_type(name, "a map with xs:string values")),
                };
                params.character_maps.insert(c, mapped);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}
