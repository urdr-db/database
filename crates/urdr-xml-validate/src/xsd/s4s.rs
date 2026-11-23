//! Checking schema documents against the schema for schema documents
//! (XSD 1.1 Structures, appendix A), for the elements the reader reads.
//!
//! A schema document must itself be valid against the schema for schema
//! documents: only the attributes it allows, with values of their types,
//! and children in the order it gives. Errors are reported as the
//! `s4s-*` constraints of the specification's tests. Elements the reader
//! does not read yet are not looked into here; the reader reports them
//! unsupported.

use std::collections::HashSet;

use urdr_xdm::{NodeHandle, NodeKind, XML_NAMESPACE, XS_NAMESPACE};
use urdr_xsd_types::facets::{is_language, is_ncname};

use super::error::{SchemaError, SchemaErrorKind};
use super::read::{VC_NAMESPACE, included};

type R<T> = Result<T, SchemaError>;

fn invalid(constraint: &'static str, message: impl Into<String>) -> SchemaError {
    SchemaError::new(SchemaErrorKind::Invalid(constraint), message)
}

/// Where an element declaration or complex type sits, which decides the
/// attributes it may have.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Global,
    Local,
}

/// Checks a schema document's `xs:schema` element and what it contains.
pub(super) fn check(schema: &NodeHandle) -> R<()> {
    element(schema, Scope::Global, &mut HashSet::new())
}

fn local(node: &NodeHandle) -> String {
    node.name()
        .map(|n| n.local_name().to_owned())
        .unwrap_or_default()
}

fn in_xs(node: &NodeHandle) -> bool {
    node.name()
        .is_some_and(|n| n.namespace() == Some(XS_NAMESPACE))
}

fn has(node: &NodeHandle, name: &str) -> bool {
    node.attributes().any(|a| {
        a.name()
            .is_some_and(|n| n.namespace().is_none() && n.local_name() == name)
    })
}

/// A run of children: the names it accepts, at least `min` and at most
/// `max` of them (`None`: unbounded).
struct Slot(&'static [&'static str], u32, Option<u32>);

const ANNOTATION: Slot = Slot(&["annotation"], 0, Some(1));

/// What may follow the base of a simple type's restriction: the facets,
/// and elements in other namespaces (implementation-defined facets).
const FACETS: &[&str] = &[
    "minExclusive",
    "minInclusive",
    "maxExclusive",
    "maxInclusive",
    "totalDigits",
    "fractionDigits",
    "length",
    "minLength",
    "maxLength",
    "enumeration",
    "whiteSpace",
    "pattern",
    "assertion",
    "explicitTimezone",
    OTHER,
];

/// In a slot: any element outside the XSD namespace.
const OTHER: &str = "##other";

/// The attributes an element allows (besides those in other namespaces)
/// and the children it allows, in order. `None` when the reader does not
/// read the element yet.
fn model(node: &NodeHandle, scope: Scope) -> Option<(Vec<&'static str>, Vec<Slot>)> {
    let attributes: Vec<&'static str>;
    let slots: Vec<Slot>;
    match local(node).as_str() {
        "schema" => {
            attributes = vec![
                "attributeFormDefault",
                "blockDefault",
                "defaultAttributes",
                "xpathDefaultNamespace",
                "elementFormDefault",
                "finalDefault",
                "id",
                "targetNamespace",
                "version",
            ];
            slots = vec![
                Slot(
                    &["include", "import", "redefine", "override", "annotation"],
                    0,
                    None,
                ),
                Slot(&["defaultOpenContent"], 0, Some(1)),
                Slot(
                    &[
                        "simpleType",
                        "complexType",
                        "group",
                        "attributeGroup",
                        "element",
                        "attribute",
                        "notation",
                        "annotation",
                    ],
                    0,
                    None,
                ),
            ];
        }
        "element" => {
            attributes = if has(node, "ref") && scope == Scope::Local {
                vec!["id", "ref", "minOccurs", "maxOccurs"]
            } else if scope == Scope::Global {
                vec![
                    "id",
                    "name",
                    "type",
                    "substitutionGroup",
                    "default",
                    "fixed",
                    "nillable",
                    "abstract",
                    "final",
                    "block",
                ]
            } else {
                vec![
                    "id",
                    "name",
                    "type",
                    "minOccurs",
                    "maxOccurs",
                    "default",
                    "fixed",
                    "nillable",
                    "block",
                    "form",
                    "targetNamespace",
                ]
            };
            slots = if has(node, "ref") {
                vec![ANNOTATION]
            } else {
                vec![
                    ANNOTATION,
                    Slot(&["simpleType", "complexType"], 0, Some(1)),
                    Slot(&["alternative"], 0, None),
                    Slot(&["unique", "key", "keyref"], 0, None),
                ]
            };
        }
        "attribute" => {
            attributes = if has(node, "ref") && scope == Scope::Local {
                vec!["id", "ref", "use", "default", "fixed", "inheritable"]
            } else if scope == Scope::Global {
                vec!["id", "name", "type", "default", "fixed", "inheritable"]
            } else {
                vec![
                    "id",
                    "name",
                    "type",
                    "use",
                    "default",
                    "fixed",
                    "form",
                    "targetNamespace",
                    "inheritable",
                ]
            };
            slots = if has(node, "ref") {
                vec![ANNOTATION]
            } else {
                vec![ANNOTATION, Slot(&["simpleType"], 0, Some(1))]
            };
        }
        "complexType" => {
            attributes = if scope == Scope::Global {
                vec![
                    "id",
                    "name",
                    "abstract",
                    "block",
                    "final",
                    "mixed",
                    "defaultAttributesApply",
                ]
            } else {
                vec!["id", "mixed", "defaultAttributesApply"]
            };
            let derived = node.children().any(|c| {
                in_xs(&c) && matches!(local(&c).as_str(), "simpleContent" | "complexContent")
            });
            slots = if derived {
                vec![
                    ANNOTATION,
                    Slot(&["simpleContent", "complexContent"], 1, Some(1)),
                ]
            } else {
                vec![
                    ANNOTATION,
                    Slot(&["openContent"], 0, Some(1)),
                    Slot(&["group", "all", "choice", "sequence"], 0, Some(1)),
                    Slot(&["attribute", "attributeGroup"], 0, None),
                    Slot(&["anyAttribute"], 0, Some(1)),
                    Slot(&["assert"], 0, None),
                ]
            };
        }
        "group" => {
            if scope == Scope::Global {
                attributes = vec!["id", "name"];
                slots = vec![ANNOTATION, Slot(&["all", "choice", "sequence"], 1, Some(1))];
            } else {
                attributes = vec!["id", "ref", "minOccurs", "maxOccurs"];
                slots = vec![ANNOTATION];
            }
        }
        "attributeGroup" => {
            if scope == Scope::Global {
                attributes = vec!["id", "name"];
                slots = vec![
                    ANNOTATION,
                    Slot(&["attribute", "attributeGroup"], 0, None),
                    Slot(&["anyAttribute"], 0, Some(1)),
                ];
            } else {
                attributes = vec!["id", "ref"];
                slots = vec![ANNOTATION];
            }
        }
        // The group of a named model group occurs once.
        "sequence" | "choice" | "all" if parent_is(node, "group") => {
            attributes = vec!["id"];
            slots = if local(node) == "all" {
                vec![ANNOTATION, Slot(&["element", "any", "group"], 0, None)]
            } else {
                vec![
                    ANNOTATION,
                    Slot(&["element", "group", "choice", "sequence", "any"], 0, None),
                ]
            };
        }
        "sequence" | "choice" => {
            attributes = vec!["id", "minOccurs", "maxOccurs"];
            slots = vec![
                ANNOTATION,
                Slot(&["element", "group", "choice", "sequence", "any"], 0, None),
            ];
        }
        "all" => {
            attributes = vec!["id", "minOccurs", "maxOccurs"];
            slots = vec![ANNOTATION, Slot(&["element", "any", "group"], 0, None)];
        }
        "simpleContent" => {
            attributes = vec!["id"];
            slots = vec![ANNOTATION, Slot(&["restriction", "extension"], 1, Some(1))];
        }
        "extension" if parent_is(node, "simpleContent") => {
            attributes = vec!["id", "base"];
            slots = vec![
                ANNOTATION,
                Slot(&["attribute", "attributeGroup"], 0, None),
                Slot(&["anyAttribute"], 0, Some(1)),
                Slot(&["assert"], 0, None),
            ];
        }
        "restriction" if parent_is(node, "simpleContent") => {
            attributes = vec!["id", "base"];
            slots = vec![
                ANNOTATION,
                Slot(&["simpleType"], 0, Some(1)),
                Slot(FACETS, 0, None),
                Slot(&["attribute", "attributeGroup"], 0, None),
                Slot(&["anyAttribute"], 0, Some(1)),
                Slot(&["assert"], 0, None),
            ];
        }
        "unique" | "key" | "keyref" => {
            attributes = if local(node) == "keyref" {
                vec!["id", "name", "ref", "refer"]
            } else {
                vec!["id", "name", "ref"]
            };
            slots = if has(node, "ref") {
                vec![ANNOTATION]
            } else {
                vec![
                    ANNOTATION,
                    Slot(&["selector"], 1, Some(1)),
                    Slot(&["field"], 1, None),
                ]
            };
        }
        "selector" | "field" => {
            attributes = vec!["id", "xpath", "xpathDefaultNamespace"];
            slots = vec![ANNOTATION];
        }
        "complexContent" => {
            attributes = vec!["id", "mixed"];
            slots = vec![ANNOTATION, Slot(&["restriction", "extension"], 1, Some(1))];
        }
        "restriction" | "extension" if parent_is(node, "complexContent") => {
            attributes = vec!["id", "base"];
            slots = vec![
                ANNOTATION,
                Slot(&["openContent"], 0, Some(1)),
                Slot(&["group", "all", "choice", "sequence"], 0, Some(1)),
                Slot(&["attribute", "attributeGroup"], 0, None),
                Slot(&["anyAttribute"], 0, Some(1)),
                Slot(&["assert"], 0, None),
            ];
        }
        "simpleType" => {
            attributes = if scope == Scope::Global {
                vec!["id", "name", "final"]
            } else {
                vec!["id"]
            };
            slots = vec![
                ANNOTATION,
                Slot(&["restriction", "list", "union"], 1, Some(1)),
            ];
        }
        "restriction" if parent_is(node, "simpleType") => {
            attributes = vec!["id", "base"];
            slots = vec![
                ANNOTATION,
                Slot(&["simpleType"], 0, Some(1)),
                Slot(FACETS, 0, None),
            ];
        }
        "list" => {
            attributes = vec!["id", "itemType"];
            slots = vec![ANNOTATION, Slot(&["simpleType"], 0, Some(1))];
        }
        "union" => {
            attributes = vec!["id", "memberTypes"];
            slots = vec![ANNOTATION, Slot(&["simpleType"], 0, None)];
        }
        "enumeration" | "pattern" => {
            attributes = vec!["id", "value"];
            slots = vec![ANNOTATION];
        }
        "length" | "minLength" | "maxLength" | "whiteSpace" | "maxInclusive" | "maxExclusive"
        | "minInclusive" | "minExclusive" | "totalDigits" | "fractionDigits"
        | "explicitTimezone" => {
            attributes = vec!["id", "value", "fixed"];
            slots = vec![ANNOTATION];
        }
        "any" if parent_is(node, "openContent") || parent_is(node, "defaultOpenContent") => {
            attributes = vec![
                "id",
                "namespace",
                "notNamespace",
                "notQName",
                "processContents",
            ];
            slots = vec![ANNOTATION];
        }
        "any" => {
            attributes = vec![
                "id",
                "minOccurs",
                "maxOccurs",
                "namespace",
                "notNamespace",
                "notQName",
                "processContents",
            ];
            slots = vec![ANNOTATION];
        }
        "openContent" => {
            attributes = vec!["id", "mode"];
            slots = vec![ANNOTATION, Slot(&["any"], 0, Some(1))];
        }
        "defaultOpenContent" => {
            attributes = vec!["id", "appliesToEmpty", "mode"];
            slots = vec![ANNOTATION, Slot(&["any"], 1, Some(1))];
        }
        "anyAttribute" => {
            attributes = vec![
                "id",
                "namespace",
                "notNamespace",
                "notQName",
                "processContents",
            ];
            slots = vec![ANNOTATION];
        }
        "include" => {
            attributes = vec!["id", "schemaLocation"];
            slots = vec![ANNOTATION];
        }
        "notation" => {
            attributes = vec!["id", "name", "public", "system"];
            slots = vec![ANNOTATION];
        }
        "import" => {
            attributes = vec!["id", "namespace", "schemaLocation"];
            slots = vec![ANNOTATION];
        }
        "redefine" => {
            attributes = vec!["id", "schemaLocation"];
            slots = vec![Slot(
                &[
                    "annotation",
                    "simpleType",
                    "complexType",
                    "group",
                    "attributeGroup",
                ],
                0,
                None,
            )];
        }
        "override" => {
            attributes = vec!["id", "schemaLocation"];
            slots = vec![
                ANNOTATION,
                Slot(
                    &[
                        "simpleType",
                        "complexType",
                        "group",
                        "attributeGroup",
                        "element",
                        "attribute",
                        "notation",
                        "annotation",
                    ],
                    0,
                    None,
                ),
            ];
        }
        "annotation" => {
            attributes = vec!["id"];
            slots = vec![Slot(&["appinfo", "documentation"], 0, None)];
        }
        _ => return None,
    }
    Some((attributes, slots))
}

fn parent_is(node: &NodeHandle, name: &str) -> bool {
    node.parent()
        .is_some_and(|p| in_xs(&p) && local(&p) == name)
}

/// Checks an element of the schema document and, for those the reader
/// reads, its children.
fn element(node: &NodeHandle, scope: Scope, ids: &mut HashSet<String>) -> R<()> {
    if !in_xs(node) {
        // Implementation-defined facets: Urdr has none.
        return Ok(());
    }
    let name = local(node);
    if matches!(name.as_str(), "appinfo" | "documentation") {
        // Any content, any attributes in other namespaces; only `source`
        // (and `xml:lang`) in none.
        return attributes(node, &["source"], ids);
    }
    let Some((allowed, slots)) = model(node, scope) else {
        return Ok(());
    };
    attributes(node, &allowed, ids)?;
    if name == "all" {
        // An all group occurs at most once.
        let value = |a: &str| {
            node.attributes()
                .find(|n| {
                    n.name()
                        .is_some_and(|q| q.namespace().is_none() && q.local_name() == a)
                })
                .map(|n| n.string_value().trim().to_owned())
        };
        let min_ok = value("minOccurs").is_none_or(|v| matches!(v.as_str(), "0" | "1"));
        let max_ok = value("maxOccurs").is_none_or(|v| matches!(v.as_str(), "0" | "1"));
        if !min_ok || !max_ok {
            return Err(invalid(
                "s4s-att-invalid-value",
                "an xs:all group has minOccurs and maxOccurs 0 or 1",
            ));
        }
    }
    for c in node.children() {
        match c.kind() {
            NodeKind::Text
                if !c
                    .string_value()
                    .trim_matches([' ', '\t', '\n', '\r'])
                    .is_empty() =>
            {
                return Err(invalid(
                    "s4s-elt-character",
                    format!("xs:{name} may not contain text"),
                ));
            }
            _ => {}
        }
    }
    let children: Vec<NodeHandle> = node
        .children()
        .filter(|c| c.kind() == NodeKind::Element && included(c))
        .collect();
    let mut i = 0;
    for Slot(names, min, max) in &slots {
        let mut n = 0u32;
        while i < children.len()
            && if in_xs(&children[i]) {
                names.contains(&local(&children[i]).as_str())
            } else {
                names.contains(&OTHER)
            }
            && max.is_none_or(|m| n < m)
        {
            i += 1;
            n += 1;
        }
        if n < *min {
            return Err(invalid(
                "s4s-elt-must-match",
                format!("xs:{name} needs one of xs:{}", names.join(", xs:")),
            ));
        }
    }
    if let Some(c) = children.get(i) {
        let what = if in_xs(c) {
            format!("xs:{}", local(c))
        } else {
            c.name().map(|n| n.to_string()).unwrap_or_default()
        };
        return Err(invalid(
            "s4s-elt-invalid-content",
            format!("{what} is not allowed here in xs:{name}"),
        ));
    }
    let child_scope = if matches!(name.as_str(), "schema" | "redefine" | "override") {
        Scope::Global
    } else {
        Scope::Local
    };
    for c in &children {
        element(c, child_scope, ids)?;
    }
    Ok(())
}

/// Checks the attributes in no namespace: allowed, and with valid values.
fn attributes(node: &NodeHandle, allowed: &[&str], ids: &mut HashSet<String>) -> R<()> {
    let element = local(node);
    for a in node.attributes() {
        let Some(n) = a.name() else { continue };
        if n.namespace().is_some() {
            // Attributes in other namespaces are always allowed, but not
            // in the XSD namespace itself.
            if n.namespace() == Some(XML_NAMESPACE)
                && n.local_name() == "lang"
                && !is_language(a.string_value().trim())
            {
                return Err(invalid(
                    "s4s-att-invalid-value",
                    format!("'{}' is not a valid xml:lang", a.string_value()),
                ));
            }
            if n.namespace() == Some(VC_NAMESPACE)
                && !vc_value(node, n.local_name(), &a.string_value())
            {
                return Err(invalid(
                    "s4s-att-invalid-value",
                    format!(
                        "'{}' is not a valid vc:{}",
                        a.string_value(),
                        n.local_name()
                    ),
                ));
            }
            if n.namespace() == Some(XS_NAMESPACE) {
                return Err(invalid(
                    "s4s-att-not-allowed",
                    format!("xs:{} may not have {n}", element),
                ));
            }
            continue;
        }
        let name = n.local_name();
        if !allowed.contains(&name) {
            return Err(invalid(
                "s4s-att-not-allowed",
                format!("xs:{element} may not have @{name}"),
            ));
        }
        let value = a.string_value();
        let v = value.trim_matches([' ', '\t', '\n', '\r']);
        let ok = match name {
            "name" => is_ncname(v),
            "id" => is_ncname(v) && ids.insert(v.to_owned()),
            // A target namespace is never the empty string: no
            // attribute means no namespace.
            "targetNamespace" => element != "schema" || !value.is_empty(),
            "minOccurs" => is_unsigned(v),
            "maxOccurs" => v == "unbounded" || is_unsigned(v),
            "form" | "elementFormDefault" | "attributeFormDefault" => {
                matches!(v, "qualified" | "unqualified")
            }
            "use" => matches!(v, "optional" | "prohibited" | "required"),
            "processContents" => matches!(v, "strict" | "lax" | "skip"),
            "mode" if element == "openContent" => matches!(v, "none" | "interleave" | "suffix"),
            "mode" => matches!(v, "interleave" | "suffix"),
            "appliesToEmpty" => matches!(v, "true" | "false" | "1" | "0"),
            "abstract" | "nillable" | "mixed" | "inheritable" | "defaultAttributesApply" => {
                matches!(v, "true" | "false" | "1" | "0")
            }
            // On facets `fixed` is a boolean; on declarations a value.
            "fixed" if !matches!(element.as_str(), "element" | "attribute") => {
                matches!(v, "true" | "false" | "1" | "0")
            }
            "block" | "final" | "blockDefault" | "finalDefault" => {
                derivation_set(&element, name, v)
            }
            _ => true,
        };
        if !ok {
            return Err(invalid(
                "s4s-att-invalid-value",
                format!("'{v}' is not a valid @{name} on xs:{element}"),
            ));
        }
    }
    Ok(())
}

fn is_unsigned(v: &str) -> bool {
    let digits = v.strip_prefix('+').unwrap_or(v);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// `#all` or a list of the derivation methods the attribute names.
fn derivation_set(element: &str, attribute: &str, v: &str) -> bool {
    if v == "#all" {
        return true;
    }
    let allowed: &[&str] = match (element, attribute) {
        ("element", "block") | ("schema", "blockDefault") => {
            &["extension", "restriction", "substitution"]
        }
        ("schema", "finalDefault") | ("simpleType", "final") => {
            &["extension", "restriction", "list", "union"]
        }
        _ => &["extension", "restriction"],
    };
    v.split_ascii_whitespace().all(|t| allowed.contains(&t))
}

/// Whether a conditional inclusion attribute has a value of its type: a
/// decimal version, or a list of QNames whose prefixes are declared.
fn vc_value(node: &NodeHandle, name: &str, value: &str) -> bool {
    let v = value.trim_matches([' ', '\t', '\n', '\r']);
    match name {
        "minVersion" | "maxVersion" => {
            let unsigned = v.strip_prefix(['+', '-']).unwrap_or(v);
            let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
            !(whole.is_empty() && fraction.is_empty())
                && whole.bytes().all(|b| b.is_ascii_digit())
                && fraction.bytes().all(|b| b.is_ascii_digit())
        }
        "typeAvailable" | "typeUnavailable" | "facetAvailable" | "facetUnavailable" => {
            let namespaces = node.tree().in_scope_namespaces(node.key());
            v.split_ascii_whitespace().all(|q| match q.split_once(':') {
                Some((p, l)) => is_ncname(l) && namespaces.iter().any(|(np, _)| &**np == p),
                None => is_ncname(q),
            })
        }
        _ => true,
    }
}
