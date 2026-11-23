//! Checking a string against a simple type (XSD 1.1 Part 2, section 4.1.4,
//! String Valid), shared by the validator and by the reader, which checks
//! facet values such as enumerations against the base type.

use std::sync::Arc;

use urdr_xdm::{AtomicType, AtomicValue, Item, NodeHandle, Payload, QName, Sequence};
use urdr_xsd_types::PrefixResolver;
use urdr_xsd_types::restriction::WhiteSpace;

use super::components::{Assertion, Schema, TypeKind, TypeRef, Variety};

/// Resolves prefixes in QName values with an element's in-scope namespaces.
pub(super) struct Scope(pub(super) Vec<(Arc<str>, Arc<str>)>);

impl Scope {
    pub(super) fn of(element: &NodeHandle) -> Self {
        Self(element.tree().in_scope_namespaces(element.key()))
    }
}

impl PrefixResolver for Scope {
    fn resolve(&self, prefix: &str) -> Option<String> {
        match self.0.iter().find(|(p, _)| &**p == prefix) {
            Some((_, uri)) => Some(uri.to_string()),
            None if prefix.is_empty() => Some(String::new()),
            None => None,
        }
    }
}

/// Why a string is not a valid value: the rule broken and a message.
pub(super) type Invalid = (&'static str, String);

/// The typed value of `text` as a value of `t`, or why it is not one.
/// Values carry the nearest built-in type of the type that accepted them.
pub(super) fn value(
    schema: &Schema,
    t: TypeRef,
    text: &str,
    prefixes: &dyn PrefixResolver,
) -> Result<Vec<AtomicValue>, Invalid> {
    normalized_value(schema, t, text, prefixes).map(|(_, v)| v)
}

/// [`value`], with `text` after the whitespace facet of the type that
/// accepted it (for a union, of the member type).
pub(super) fn normalized_value(
    schema: &Schema,
    t: TypeRef,
    text: &str,
    prefixes: &dyn PrefixResolver,
) -> Result<(String, Vec<AtomicValue>), Invalid> {
    match t {
        TypeRef::AnySimpleType | TypeRef::AnyType => {
            Ok((text.to_owned(), vec![AtomicValue::untyped(text)]))
        }
        // Any string is in the lexical space of xs:anyAtomicType, the union
        // of the primitive types' lexical spaces.
        TypeRef::Builtin(AtomicType::AnyAtomicType) => {
            Ok((text.to_owned(), vec![AtomicValue::untyped(text)]))
        }
        TypeRef::Builtin(a) => {
            let lexical = WhiteSpace::of(a).apply(text).into_owned();
            let v = atomic(a, &lexical, prefixes)?;
            if a == AtomicType::Notation {
                declared_notation(schema, &v)?;
            }
            Ok((lexical, vec![v]))
        }
        TypeRef::Defined(id) => {
            let TypeKind::Simple(st) = &schema.type_def(id).kind else {
                return Ok((text.to_owned(), Vec::new()));
            };
            let (lexical, values) = match &st.variety {
                Variety::Atomic(a) => {
                    let ws = st.facets.white_space.unwrap_or_else(|| WhiteSpace::of(*a));
                    let lexical = ws.apply(text).into_owned();
                    let mut v = atomic(*a, &lexical, prefixes)?;
                    if *a == AtomicType::Notation {
                        declared_notation(schema, &v)?;
                    }
                    if let Some(t) = st.value_type {
                        v = v.with_schema_type(t);
                    }
                    (lexical, vec![v])
                }
                Variety::List(item) => {
                    let lexical = urdr_xsd_types::collapse(text).into_owned();
                    let mut values = Vec::new();
                    for part in lexical.split(' ').filter(|p| !p.is_empty()) {
                        values.extend(value(schema, *item, part, prefixes)?);
                    }
                    (lexical, values)
                }
                Variety::Union(members) => members
                    .iter()
                    .find_map(|m| normalized_value(schema, *m, text, prefixes).ok())
                    .ok_or_else(|| {
                        (
                            "cvc-datatype-valid.1.2.3",
                            format!("'{text}' is not a value of any member of the union"),
                        )
                    })?,
            };
            let list = matches!(st.variety, Variety::List(_));
            st.facets
                .check(&lexical, &values, list)
                .map_err(|rule| (rule, format!("'{lexical}' breaks a facet ({rule})")))?;
            for a in &st.assertions {
                if !assertion_holds(a, None, values_sequence(&values)) {
                    return Err((
                        "cvc-assertions-valid",
                        format!("'{lexical}' fails the assertion {}", a.test),
                    ));
                }
            }
            Ok((lexical, values))
        }
    }
}

/// `values` as a sequence of atomic items.
pub(super) fn values_sequence(values: &[AtomicValue]) -> Sequence {
    values.iter().cloned().map(Item::Atomic).collect()
}

/// Whether an assertion holds with `context` as its context item and
/// `value` bound to `$value` (§3.13.4.1): a dynamic error counts as false.
pub(super) fn assertion_holds(a: &Assertion, context: Option<&Item>, value: Sequence) -> bool {
    a.compiled
        .evaluate_boolean(context, &[(QName::local("value"), value)])
        .unwrap_or(false)
}

/// A value of `xs:NOTATION` must name a notation the schema declares
/// (Part 2, §3.3.19).
fn declared_notation(schema: &Schema, v: &AtomicValue) -> Result<(), Invalid> {
    let declared = match v.payload() {
        Payload::QName(q) => schema.notations.contains_key(&(
            Arc::from(q.namespace().unwrap_or("")),
            Arc::from(q.local_name()),
        )),
        _ => false,
    };
    if declared {
        Ok(())
    } else {
        Err((
            "cvc-datatype-valid.1",
            "the value does not name a declared notation".to_owned(),
        ))
    }
}

fn atomic(
    a: AtomicType,
    text: &str,
    prefixes: &dyn PrefixResolver,
) -> Result<AtomicValue, Invalid> {
    urdr_xsd_types::parse(a, text, prefixes).map_err(|e| ("cvc-datatype-valid.1", e.to_string()))
}

/// The nearest built-in atomic type of an atomic type, `None` for list and
/// union types.
pub(super) fn builtin(schema: &Schema, t: TypeRef) -> Option<AtomicType> {
    match t {
        TypeRef::Builtin(a) => Some(a),
        TypeRef::Defined(id) => match &schema.type_def(id).kind {
            TypeKind::Simple(st) => match st.variety {
                Variety::Atomic(a) => Some(a),
                _ => None,
            },
            TypeKind::Complex(_) => None,
        },
        TypeRef::AnyType | TypeRef::AnySimpleType => None,
    }
}

impl Schema {
    /// The typed value of `text` as a value of the simple type `t`: one
    /// value for an atomic type or a union, one per item for a list. A
    /// query's `cast as` and constructor functions use it for
    /// schema-defined types. `prefixes` resolves prefixes in `xs:QName`
    /// and `xs:NOTATION` values.
    ///
    /// # Errors
    /// Why `text` is not a value of `t`.
    pub fn simple_value(
        &self,
        t: TypeRef,
        text: &str,
        prefixes: &dyn PrefixResolver,
    ) -> Result<Vec<AtomicValue>, String> {
        value(self, t, text, prefixes).map_err(|(rule, message)| format!("{message} ({rule})"))
    }

    /// The atomic types a value of the simple type `t` can have: `t`
    /// itself for an atomic type, the members of a union (and of unions
    /// among them), and nothing for a list or complex type.
    pub fn atomic_members(&self, t: TypeRef) -> Vec<TypeRef> {
        let mut out = Vec::new();
        self.collect_members(t, &mut out);
        out
    }

    fn collect_members(&self, t: TypeRef, out: &mut Vec<TypeRef>) {
        match t {
            TypeRef::Builtin(_) => out.push(t),
            TypeRef::Defined(id) => match &self.type_def(id).kind {
                TypeKind::Simple(st) => match &st.variety {
                    Variety::Atomic(_) => out.push(t),
                    Variety::Union(members) => {
                        for m in members {
                            self.collect_members(*m, out);
                        }
                    }
                    Variety::List(_) => {}
                },
                TypeKind::Complex(_) => {}
            },
            TypeRef::AnyType | TypeRef::AnySimpleType => {}
        }
    }
}
