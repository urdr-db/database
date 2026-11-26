//! The `validate` expression (XQuery 3.1, section 3.21; SA-06): a copy
//! of a document or element node, validated against the in-scope schema
//! definitions, whose nodes carry the types validation gives them. A node
//! whose name no in-scope schema declares is looked up in the schemas the
//! host supplies for validation as well
//! ([`crate::DynamicContext::validation_schemas`]). IDREFs must name an
//! ID only when the node validated is a document (decision
//! `validate-idrefs`).

use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKind};
use urdr_xml_validate::xsd::{self, ValidationErrorKind, ValidationMode};
use urdr_xq_plan::{CopyNamespaces, Op, Schemas, Span, ValidateMode};
use urdr_xq_update::{Revalidation, UpdateError};

use crate::DynamicError;
use crate::construct::untyped_copy;
use crate::eval::{Cx, R, eval};

/// The XML Schema instance namespace, of `xsi:type`.
const XSI_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema-instance";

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
    let host = &cx.q.ctx.validation_schemas;
    let declaring = candidates(schemas, host).find(|s| s.element(ns, local).is_some());
    let (schema, mode) = match mode {
        ValidateMode::Type(t) => (Arc::clone(&t.schema), ValidationMode::Type(t.ty)),
        ValidateMode::Lax => (
            declaring
                .or_else(|| candidates(schemas, host).next())
                .cloned()
                .unwrap_or_else(xsd::builtin_schema),
            ValidationMode::Lax,
        ),
        ValidateMode::Strict => match declaring {
            Some(s) => (Arc::clone(s), ValidationMode::Strict),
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
    let copy = untyped_copy(
        node,
        CopyNamespaces {
            preserve: true,
            inherit: true,
        },
        cx,
        span,
    )?;
    validated(&copy, mode, span, |n, m| {
        xsd::validate_constructed(&schema, n, m)
    })
}

/// How the trees an update changes are revalidated under `declare
/// revalidation strict` or `lax` (`upd:revalidate`, XQuery Update 3.0):
/// each new version is validated as `validate strict` or `validate lax`
/// would validate it, against the in-scope schema definitions and the
/// host's schemas, and keeps the types validation gives it. A tree that
/// is not valid raises `XQDY0027`; under `strict`, one whose element no
/// schema declares raises `XQDY0084`.
pub(crate) fn revalidation(mode: &ValidateMode, cx: &Cx<'_>) -> Revalidation {
    let strict = !matches!(mode, ValidateMode::Lax);
    let schemas = cx.scope().schemas.clone();
    let host = cx.q.ctx.validation_schemas.clone();
    let validate = move |node: &NodeHandle| -> Result<NodeHandle, UpdateError> {
        let element = match node.kind() {
            NodeKind::Document => node.children().find(|c| c.kind() == NodeKind::Element),
            NodeKind::Element => Some(node.clone()),
            _ => None,
        };
        // A tree with no element has nothing to revalidate.
        let Some(element) = element else {
            return Ok(node.clone());
        };
        let name = element.name();
        let (ns, local) = name
            .as_ref()
            .map(|n| (n.namespace().unwrap_or(""), n.local_name()))
            .unwrap_or_default();
        let declaring = candidates(&schemas, &host).find(|s| s.element(ns, local).is_some());
        let (schema, mode) = if strict {
            match declaring {
                Some(s) => (Arc::clone(s), ValidationMode::Strict),
                None => {
                    return Err(UpdateError {
                        code: "XQDY0084",
                        message: format!(
                            "strict revalidation needs a declaration of {}, and there is none",
                            name.map_or_else(String::new, |n| n.to_string())
                        ),
                    });
                }
            }
        } else {
            (
                declaring
                    .or_else(|| candidates(&schemas, &host).next())
                    .cloned()
                    .unwrap_or_else(xsd::builtin_schema),
                ValidationMode::Lax,
            )
        };
        xsd::validate_constructed(&schema, node, mode).map_err(|errors| UpdateError {
            code: "XQDY0027",
            message: errors.first().map_or_else(
                || "the updated tree is not valid".to_owned(),
                ToString::to_string,
            ),
        })
    };
    Revalidation {
        strict,
        validate: Arc::new(validate),
    }
}

/// The schemas `validate` looks in for a declaration of the node it
/// validates: the in-scope schema definitions first, then those the host
/// supplies for validation ([`crate::DynamicContext::validation_schemas`]).
fn candidates<'s>(
    schemas: &'s Schemas,
    host: &'s [Arc<xsd::Schema>],
) -> impl Iterator<Item = &'s Arc<xsd::Schema>> {
    schemas.0.iter().chain(host)
}

/// `node` validated by `validate` as `mode` says: `XQDY0027` when it is
/// not valid.
fn validated(
    node: &NodeHandle,
    mode: ValidationMode,
    span: Span,
    validate: impl FnOnce(&NodeHandle, ValidationMode) -> Result<NodeHandle, Vec<xsd::ValidationError>>,
) -> R<Vec<Item>> {
    match validate(node, mode) {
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
                    module: None,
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

/// `urdr:validate($node, $mode)`: a copy of a document, element or
/// attribute node validated against the in-scope schema definitions as
/// XSLT validates the nodes its instructions construct (XSLT 3.0, section
/// 25.4): an element without checking its IDs and IDREFs against each
/// other, an attribute on its own. `$mode` is `strict` (the global
/// declaration of the node's name, `XQDY0084` for an element without
/// one), `lax` (its declaration if there is one) or a type as an EQName,
/// `Q{uri}local`, where `xs:untypedAtomic` stands for a node that is valid
/// as an `xs:string` and annotated `xs:untypedAtomic`. `XQDY0027` when the node is not valid, `XQDY0061` for a
/// document without exactly one element, `XPTY0004` for an argument that
/// is not one such node.
pub(crate) fn constructed(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let node = match args.first().map(Vec::as_slice) {
        Some([Item::Node(n)])
            if matches!(
                n.kind(),
                NodeKind::Document | NodeKind::Element | NodeKind::Attribute
            ) =>
        {
            n
        }
        _ => {
            return Err(DynamicError::w3c(
                "XPTY0004",
                "urdr:validate validates one document, element or attribute node",
                span,
            ));
        }
    };
    let mode = args
        .get(1)
        .and_then(|a| match a.as_slice() {
            [Item::Atomic(v)] => v.as_str().map(str::to_owned),
            _ => None,
        })
        .unwrap_or_default();
    let schemas = &cx.scope().schemas;
    let attribute = node.kind() == NodeKind::Attribute;
    let named = match node.kind() {
        NodeKind::Document => document_element(node, span)?,
        _ => node.clone(),
    };
    let name = named.name();
    let (ns, local) = name
        .as_ref()
        .map(|n| (n.namespace().unwrap_or(""), n.local_name()))
        .unwrap_or_default();
    let host = &cx.q.ctx.validation_schemas;
    let declaring = candidates(schemas, host).find(|s| {
        if attribute {
            s.attribute(ns, local).is_some()
        } else {
            s.element(ns, local).is_some()
        }
    });
    let any = || {
        declaring
            .or_else(|| candidates(schemas, host).next())
            .cloned()
            .unwrap_or_else(xsd::builtin_schema)
    };
    // An element with an `xsi:type` is validated strictly against that
    // type, declared or not.
    let typed = !attribute
        && named.attributes().any(|a| {
            a.name()
                .is_some_and(|n| n.namespace() == Some(XSI_NAMESPACE) && n.local_name() == "type")
        });
    let (schema, mode) = match mode.trim() {
        // The `xml:` attributes are declared in every schema.
        "strict" if attribute || (typed && declaring.is_none()) => (any(), ValidationMode::Strict),
        "strict" => match declaring {
            Some(s) => (Arc::clone(s), ValidationMode::Strict),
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
        "lax" => (any(), ValidationMode::Lax),
        // `xs:untypedAtomic` is a type of no schema. A node validated
        // against it is validated as an `xs:string` and annotated
        // `xs:untypedAtomic` (XSLT 3.0, section 25.4.2).
        "Q{http://www.w3.org/2001/XMLSchema}untypedAtomic" => (
            xsd::builtin_schema(),
            ValidationMode::Type(xsd::TypeRef::Builtin(urdr_xdm::AtomicType::UntypedAtomic)),
        ),
        eqname => {
            let found = eqname
                .strip_prefix("Q{")
                .and_then(|r| r.split_once('}'))
                .and_then(|(uri, local)| urdr_xq_plan::type_named(&schemas.0, uri, local));
            match found {
                Some(t) => (Arc::clone(&t.schema), ValidationMode::Type(t.ty)),
                None => {
                    return Err(DynamicError::w3c(
                        "XQST0104",
                        format!("{eqname} is not a type of the in-scope schema definitions"),
                        span,
                    ));
                }
            }
        }
    };
    // The result is a new node, without the operand's parent.
    let copy = untyped_copy(
        node,
        CopyNamespaces {
            preserve: true,
            inherit: true,
        },
        cx,
        span,
    )?;
    validated(&copy, mode, span, |n, m| {
        xsd::validate_constructed(&schema, n, m)
    })
}
