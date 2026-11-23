//! The `validate` expression (XQuery 3.1, section 3.21; SA-06): a copy
//! of a document or element node, validated against the in-scope schema
//! definitions, whose nodes carry the types validation gives them.

use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKind};
use urdr_xml_validate::xsd::{self, ValidationErrorKind, ValidationMode};
use urdr_xq_plan::{CopyNamespaces, Op, Schemas, Span, ValidateMode};

use crate::DynamicError;
use crate::construct::deep_copy;
use crate::eval::{Cx, R, eval};

/// `validate mode { input }`.
pub(crate) fn validate(
    input: &Op,
    mode: &ValidateMode,
    schemas: &Schemas,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    let items = eval(input, cx.clone()).collect::<R<Vec<Item>>>()?;
    let node = match items.as_slice() {
        [Item::Node(n)] if matches!(n.kind(), NodeKind::Document | NodeKind::Element) => n,
        _ => {
            return Err(DynamicError::w3c(
                "XQTY0030",
                "the operand of 'validate' is not a single document or element node",
                span,
            ));
        }
    };
    let element = match node.kind() {
        NodeKind::Document => document_element(node, span)?,
        _ => node.clone(),
    };
    let name = element.name();
    let (ns, local) = name
        .as_ref()
        .map(|n| (n.namespace().unwrap_or(""), n.local_name()))
        .unwrap_or_default();
    let declaring = schemas.0.iter().find(|s| s.element(ns, local).is_some());
    let (schema, mode) = match mode {
        ValidateMode::Type(t) => (Arc::clone(&t.schema), ValidationMode::Type(t.ty)),
        ValidateMode::Lax => (
            declaring
                .or(schemas.0.first())
                .cloned()
                .unwrap_or_else(xsd::builtin_schema),
            ValidationMode::Lax,
        ),
        ValidateMode::Strict => match declaring {
            Some(s) => (Arc::clone(s), ValidationMode::Strict),
            None if has_xsi_type(&element) && !schemas.0.is_empty() => {
                (Arc::clone(&schemas.0[0]), ValidationMode::Strict)
            }
            None => {
                return Err(DynamicError::w3c(
                    "XQDY0084",
                    format!(
                        "strict validation needs a declaration of {}, and there is none",
                        name.map_or_else(String::new, |n| n.to_string())
                    ),
                    span,
                ));
            }
        },
    };
    // The result is a new node, without the operand's parent.
    let copy = deep_copy(
        node,
        CopyNamespaces {
            preserve: true,
            inherit: true,
        },
        cx,
        span,
    )?;
    match xsd::validate_with(&schema, &copy, mode) {
        Ok(validated) => Ok(vec![Item::Node(validated)]),
        Err(errors) => {
            if let Some(e) = errors
                .iter()
                .find(|e| e.kind == ValidationErrorKind::Unsupported)
            {
                return Err(DynamicError {
                    namespace: crate::URDR_NAMESPACE,
                    code: "NIMP0001",
                    message: e.to_string(),
                    span,
                    raised: None,
                    global: false,
                });
            }
            let message = errors
                .first()
                .map_or_else(|| "the node is not valid".to_owned(), ToString::to_string);
            Err(DynamicError::w3c("XQDY0027", message, span))
        }
    }
}

/// The element child of a document node to validate: exactly one element
/// and no text (`XQDY0061`).
fn document_element(doc: &NodeHandle, span: Span) -> R<NodeHandle> {
    let mut element = None;
    for c in doc.children() {
        match c.kind() {
            NodeKind::Element if element.is_none() => element = Some(c),
            NodeKind::Comment | NodeKind::ProcessingInstruction => {}
            _ => {
                element = None;
                break;
            }
        }
    }
    element.ok_or_else(|| {
        DynamicError::w3c(
            "XQDY0061",
            "a document to validate needs exactly one element child and no text",
            span,
        )
    })
}

fn has_xsi_type(element: &NodeHandle) -> bool {
    element.attributes().any(|a| {
        a.name().is_some_and(|n| {
            n.local_name() == "type"
                && n.namespace() == Some("http://www.w3.org/2001/XMLSchema-instance")
        })
    })
}
