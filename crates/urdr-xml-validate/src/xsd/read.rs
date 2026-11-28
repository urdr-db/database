//! Reading schema documents into components (SA-01).
//!
//! It reads global and local element and attribute declarations, simple
//! types, complex types with sequence, choice and all groups, complex
//! types derived from other types by extension or restriction (simple or
//! complex content), named model and attribute groups, wildcards,
//! identity constraints, and the built-in types including the list
//! types (the full list is in `docs/xml/validation.md`). Every other
//! construct is reported as [`SchemaErrorKind::Unsupported`], never
//! silently ignored.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xdm::{
    AtomicType, AtomicValue, NodeHandle, NodeKey, NodeKind, Payload, QName, SchemaTypeId, TreeId,
    TypeAnnotation, XML_NAMESPACE, XS_NAMESPACE,
};

use super::components::{
    Assertion, AttributeDecl, AttributeId, AttributeUse, Category, ComplexType, ConstraintId,
    Content, Derivation, ElementDecl, ElementId, IdentityConstraint, Name, Namespaces, OpenContent,
    Particle, Process, Schema, SimpleType, Term, TypeAlternative, TypeId, TypeInfo, TypeKind,
    TypeRef, ValueConstraint, Variety, Wildcard, WildcardId, builtin,
};
use super::content::Restricts;
use super::error::{SchemaError, SchemaErrorKind};
use super::simple::Scope;
use urdr_xsd_types::restriction::{Facets, WhiteSpace};

use crate::xpath::{XPathCompiler, XPathLanguage, XPathStaticContext};

/// The namespace of `xsi:type`, `xsi:nil` and the location hints.
pub(crate) const XSI_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema-instance";

type R<T> = Result<T, SchemaError>;

/// The most schema documents one schema is read from.
pub const MAX_DOCUMENTS: usize = 1024;

/// The longest chain of includes and imports, each document naming the
/// next. They are followed recursively, so this keeps a long chain from
/// exhausting the stack, even a test thread's 2 MiB in a debug build.
pub const MAX_DEPTH: usize = 64;

fn invalid(constraint: &'static str, message: impl Into<String>) -> SchemaError {
    SchemaError::new(SchemaErrorKind::Invalid(constraint), message)
}

fn unsupported(what: impl Into<String>) -> SchemaError {
    SchemaError::new(SchemaErrorKind::Unsupported, what)
}

/// Builds one schema from schema documents (document nodes), read in order.
///
/// # Errors
/// [`SchemaErrorKind::Invalid`] when the documents do not make a valid
/// schema, naming the constraint broken; [`SchemaErrorKind::Unsupported`]
/// for constructs this version does not read yet.
pub fn load(documents: &[NodeHandle]) -> R<Schema> {
    load_with(documents, &NoDocuments)
}

/// Finds the schema documents that `xs:include` and `xs:import` name. The
/// crate opens no files and no URLs itself: the caller decides where
/// schemas may come from (decision `schema-sources`).
pub trait SchemaResolver {
    /// The schema document (a document node) at `location`, a URI
    /// reference written in the document whose base URI is `base`; for an
    /// `xs:import` without `schemaLocation`, `location` is `None` and the
    /// resolver may find a schema by `namespace`. `Ok(None)` when there is
    /// no such document or it may not be read, which is not an error by
    /// itself.
    ///
    /// # Errors
    /// A message when the location names a resource that is not a
    /// well-formed XML document; the schema is then invalid.
    fn resolve(
        &self,
        base: Option<&str>,
        location: Option<&str>,
        namespace: Option<&str>,
    ) -> Result<Option<NodeHandle>, String>;
}

/// A resolver that finds nothing: includes and imports add no documents.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDocuments;

impl SchemaResolver for NoDocuments {
    fn resolve(
        &self,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Option<NodeHandle>, String> {
        Ok(None)
    }
}

/// [`load`], with the documents that `xs:include` and `xs:import` name
/// found through `resolver`.
///
/// An include or import whose document the resolver does not find is not
/// an error by itself, as the specification allows; references to
/// components it would have declared are (`src-resolve`).
///
/// # Errors
/// As [`load`].
pub fn load_with(documents: &[NodeHandle], resolver: &dyn SchemaResolver) -> R<Schema> {
    read(documents, resolver, None)
}

/// [`load_with`], compiling the XPath of assertions (`xs:assert`,
/// `xs:assertion`) through `xpath`, usually the query engine's
/// implementation (SA-09). An XPath static error in the schema is a schema
/// error (`as-props-correct`).
///
/// # Errors
/// As [`load`].
pub fn load_with_xpath(
    documents: &[NodeHandle],
    resolver: &dyn SchemaResolver,
    xpath: Arc<dyn XPathCompiler>,
) -> R<Schema> {
    read(documents, resolver, Some(xpath))
}

/// The schema of no schema documents: only the components every schema
/// has, the built-in types and the four `xsi:` attributes (XSD 1.1
/// §3.2.7). It is what a document is validated against when no schema is
/// in scope, for example by `validate lax` or `validate type xs:ID`.
#[must_use]
pub fn builtin_schema() -> Arc<Schema> {
    static BUILTIN: std::sync::OnceLock<Arc<Schema>> = std::sync::OnceLock::new();
    Arc::clone(BUILTIN.get_or_init(|| {
        let mut reader = Reader::default();
        reader.declare_xsi_attributes();
        reader.declare_xml_attributes(false);
        Arc::new(reader.build().unwrap_or_default())
    }))
}

fn read(
    documents: &[NodeHandle],
    resolver: &dyn SchemaResolver,
    xpath: Option<Arc<dyn XPathCompiler>>,
) -> R<Schema> {
    let mut reader = Reader {
        xpath,
        ..Reader::default()
    };
    reader.declare_xsi_attributes();
    for doc in documents {
        reader.collect(doc, resolver, None)?;
    }
    reader.declare_xml_attributes(false);
    reader.build()
}

/// What the reader knows about each schema document, for resolving the
/// QNames it contains.
#[derive(Debug)]
struct DocInfo {
    /// The namespace its components go into.
    target: Arc<str>,
    /// Whether it was included without a target namespace of its own, so
    /// its unqualified references go to the including document's.
    chameleon: bool,
    /// The namespaces it imports.
    imports: HashSet<Arc<str>>,
}

/// What a schema document says about the names it declares.
#[derive(Debug, Clone)]
struct DocContext {
    target: Arc<str>,
    elements_qualified: bool,
    attributes_qualified: bool,
    /// `finalDefault`: the derivations simple types forbid unless they say
    /// otherwise.
    final_default: Vec<&'static str>,
    /// `blockDefault`: the substitutions element declarations block
    /// unless they say otherwise.
    block_default: Vec<&'static str>,
    /// `xpathDefaultNamespace` on `xs:schema`, as written.
    xpath_default: Option<String>,
    /// `defaultAttributes`: the attribute group complex types take unless
    /// they say otherwise, as written on the `xs:schema` element.
    default_attributes: Option<(NodeHandle, String)>,
    /// `xs:defaultOpenContent`: the open content complex types take
    /// unless they say otherwise.
    default_open_content: Option<NodeHandle>,
}

/// The attributes an attribute group or complex type allows: its
/// attribute uses and attribute wildcard.
#[derive(Debug, Clone, Default)]
struct AttributeSet {
    uses: Vec<AttributeUse>,
    wildcard: Option<Wildcard>,
}

/// An attribute use, or the name of an attribute a type's restriction
/// prohibits (`use="prohibited"`).
enum AttributeItem {
    Use(AttributeUse),
    Prohibited(Name),
}

impl AttributeSet {
    /// Adds another set's attributes; the wildcards intersect.
    fn add(&mut self, other: AttributeSet) {
        self.uses.extend(other.uses);
        self.wildcard = match (self.wildcard.take(), other.wildcard) {
            (Some(a), Some(b)) => Some(a.intersect(&b)),
            (a, b) => a.or(b),
        };
    }
}

#[derive(Default)]
struct Reader {
    /// How many documents deep the include or import being read is.
    depth: usize,
    schema: Schema,
    /// Compiles assertions (SA-09); without one,
    /// a schema that has them is not supported.
    xpath: Option<Arc<dyn XPathCompiler>>,
    /// Global components not built yet, by name.
    types: HashMap<Name, (NodeHandle, DocContext)>,
    elements: Vec<(NodeHandle, DocContext, ElementId)>,
    attributes: HashMap<Name, (NodeHandle, DocContext)>,
    /// Named simple types whose definition is being built, to catch
    /// circular derivations.
    building: HashSet<Name>,
    /// Built-in list types, made on first use.
    lists: HashMap<AtomicType, TypeId>,
    /// The schema documents read, by tree.
    docs: HashMap<TreeId, DocInfo>,
    /// The tree each schema document with a base URI was first read as.
    /// A resolver may parse a document again each time it is named, which
    /// gives a new tree; this keeps that from reading it twice, and keeps
    /// an import cycle (`a.xsd` imports `b.xsd`, which imports `a.xsd`)
    /// from being followed round and round.
    uris: HashMap<Arc<str>, TreeId>,
    /// Named model groups (`xs:group`) and attribute groups
    /// (`xs:attributeGroup`) not built yet, by name.
    groups: HashMap<Name, (NodeHandle, DocContext)>,
    attribute_groups: HashMap<Name, (NodeHandle, DocContext)>,
    /// Those built: a model group's particle (occurring once), an
    /// attribute group's attribute uses.
    built_groups: HashMap<Name, Particle>,
    built_attribute_groups: HashMap<Name, AttributeSet>,
    /// The attribute uses each attribute group declares itself.
    own_attribute_uses: HashMap<Name, AttributeSet>,
    /// Model groups being built, to catch circular references.
    building_groups: HashSet<Name>,
    /// Local element declarations in named model groups, whose type is
    /// built after the global components, so that a group may contain an
    /// element whose type refers to the group again.
    local_elements: Vec<(NodeHandle, DocContext, ElementId)>,
    /// The `defaultAttributes` of each schema document, which must name an
    /// attribute group.
    default_attributes: Vec<(NodeHandle, String)>,
    /// Namespaces imported from a location the resolver did not give.
    unread: HashSet<Arc<str>>,
    /// Complex types whose content is not built yet.
    incomplete: HashSet<TypeId>,
    /// Named complex types declared but not built yet, with their
    /// definitions.
    unbuilt: HashMap<TypeId, (NodeHandle, DocContext)>,
    /// Named complex types being declared, to catch circular derivations.
    declaring: HashSet<Name>,
    /// Complex types whose base had no content yet when they were read,
    /// built after the global components.
    deferred_types: Vec<(NodeHandle, DocContext, TypeId)>,
    /// Element declarations whose default or fixed value is checked once
    /// every type is complete.
    pending_values: Vec<(NodeHandle, ElementId)>,
    /// The wildcard of `xs:anyType`'s content, made when a type extends it.
    any_type_wildcard: Option<WildcardId>,
    /// Identity constraints by name.
    constraints: HashMap<Name, ConstraintId>,
    /// The constraint each `xs:keyref` refers to (`refer`), resolved once
    /// every constraint is read.
    refers: Vec<(NodeHandle, ConstraintId, Name)>,
    /// References to identity constraints (`ref`), with the element
    /// declaration that has them and the kind they must be.
    constraint_refs: Vec<(NodeHandle, ElementId, &'static str, Name)>,
    /// Schema documents read with replacements (`xs:redefine`,
    /// `xs:override`).
    replaced_docs: HashSet<TreeId>,
    /// The replacing components that replaced something.
    used_replacements: HashSet<(TreeId, NodeKey)>,
    /// Each component of an `xs:redefine`: its kind, its name and the
    /// name the original definition was moved to, which it refers to.
    redefined: HashMap<(TreeId, NodeKey), (&'static str, Name, Name)>,
    /// Those components, in the order they were read.
    redefining: Vec<NodeHandle>,
    /// Redefined groups and attribute groups that do not refer to their
    /// original, and so must restrict it: kind, name, original's name.
    redefined_restrictions: Vec<(&'static str, Name, Name)>,
}

/// What `xs:redefine` or `xs:override` puts in place of a component of
/// the document it names: the replacing definition and its document's
/// context.
#[derive(Clone)]
enum Replacement {
    /// A redefinition, which an enclosing `xs:redefine` may redefine in
    /// turn.
    Redefine(NodeHandle, DocContext, Option<Box<Replacement>>),
    Override(NodeHandle),
}

impl Replacement {
    fn node(&self) -> &NodeHandle {
        match self {
            Replacement::Redefine(n, _, _) | Replacement::Override(n) => n,
        }
    }
}

/// Replacements by component kind and name.
type Replacements = HashMap<(&'static str, Name), Replacement>;

/// The symbol space a global component's name is in.
fn component_kind(local: &str) -> &'static str {
    match local {
        "simpleType" | "complexType" => "type",
        "element" => "element",
        "attribute" => "attribute",
        "group" => "group",
        "attributeGroup" => "attributeGroup",
        "notation" => "notation",
        _ => "other",
    }
}

/// A node's identity across trees.
fn node_id(node: &NodeHandle) -> (TreeId, NodeKey) {
    (node.tree().tree_id(), node.key())
}

fn is_xs(node: &NodeHandle, local: &str) -> bool {
    node.name()
        .is_some_and(|n| n.namespace() == Some(XS_NAMESPACE) && n.local_name() == local)
}

/// Child elements that conditional inclusion keeps.
fn elements(node: &NodeHandle) -> impl Iterator<Item = NodeHandle> + '_ {
    node.children()
        .filter(|c| c.kind() == NodeKind::Element && included(c))
}

/// The namespace of the conditional inclusion attributes (XSD 1.1 §4.2.2).
pub(super) const VC_NAMESPACE: &str = "http://www.w3.org/2007/XMLSchema-versioning";

/// The XSD version this processor implements, for `vc:minVersion` and
/// `vc:maxVersion`.
const VERSION: f64 = 1.1;

/// The facets of XSD 1.1, for `vc:facetAvailable`. Urdr has no
/// implementation-defined facets.
const FACETS: &[&str] = &[
    "length",
    "minLength",
    "maxLength",
    "pattern",
    "enumeration",
    "whiteSpace",
    "maxInclusive",
    "maxExclusive",
    "minInclusive",
    "minExclusive",
    "totalDigits",
    "fractionDigits",
    "assertion",
    "explicitTimezone",
];

/// Whether conditional inclusion (XSD 1.1 §4.2.2) keeps an element of a
/// schema document: its `vc:` attributes must all hold. A version that is
/// not a decimal excludes nothing.
pub(super) fn included(node: &NodeHandle) -> bool {
    node.attributes().all(|a| {
        let Some(n) = a.name() else { return true };
        if n.namespace() != Some(VC_NAMESPACE) {
            return true;
        }
        let value = a.string_value();
        let version = || collapse(&value).parse::<f64>().ok();
        let names = || {
            value
                .split_ascii_whitespace()
                .map(|v| qname(node, v).ok())
                .collect::<Vec<_>>()
        };
        let known_type = |n: &Option<Name>| n.as_ref().is_some_and(type_known);
        let known_facet = |n: &Option<Name>| {
            n.as_ref()
                .is_some_and(|n| &*n.0 == XS_NAMESPACE && FACETS.contains(&&*n.1))
        };
        match n.local_name() {
            "minVersion" => version().is_none_or(|v| VERSION >= v),
            "maxVersion" => version().is_none_or(|v| VERSION < v),
            "typeAvailable" => names().iter().all(known_type),
            "typeUnavailable" => !names().iter().all(known_type),
            "facetAvailable" => names().iter().all(known_facet),
            "facetUnavailable" => !names().iter().all(known_facet),
            _ => true,
        }
    })
}

/// Whether a type is built in, for `vc:typeAvailable`.
fn type_known(name: &Name) -> bool {
    builtin(&name.0, &name.1).is_some()
        || (&*name.0 == XS_NAMESPACE
            && matches!(&*name.1, "NMTOKENS" | "IDREFS" | "ENTITIES" | "error"))
}

/// Child elements other than `xs:annotation`.
fn content(node: &NodeHandle) -> impl Iterator<Item = NodeHandle> + '_ {
    elements(node).filter(|c| !is_xs(c, "annotation"))
}

fn attr(node: &NodeHandle, local: &str) -> Option<String> {
    node.attributes()
        .find(|a| {
            a.name()
                .is_some_and(|n| n.namespace().is_none() && n.local_name() == local)
        })
        .map(|a| a.string_value())
}

fn local_name(node: &NodeHandle) -> String {
    node.name()
        .map(|n| n.local_name().to_owned())
        .unwrap_or_default()
}

fn collapse(s: &str) -> String {
    s.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

fn boolean(node: &NodeHandle, name: &str) -> R<bool> {
    match attr(node, name).map(|v| collapse(&v)).as_deref() {
        None | Some("false" | "0") => Ok(false),
        Some("true" | "1") => Ok(true),
        Some(v) => Err(invalid(
            "s4s-att-invalid",
            format!("'{v}' is not a boolean in @{name}"),
        )),
    }
}

/// Resolves a QName-valued attribute against the element's namespaces.
fn qname(node: &NodeHandle, value: &str) -> R<Name> {
    let value = collapse(value);
    let (prefix, local) = match value.split_once(':') {
        Some((p, l)) => (p, l),
        None => ("", value.as_str()),
    };
    if local.is_empty() || local.contains(':') || (value.contains(':') && prefix.is_empty()) {
        return Err(invalid(
            "s4s-att-invalid",
            format!("'{value}' is not a QName"),
        ));
    }
    let namespaces = node.tree().in_scope_namespaces(node.key());
    let uri = namespaces
        .iter()
        .find(|(p, _)| &**p == prefix)
        .map(|(_, u)| Arc::clone(u));
    let name: Name = match uri {
        Some(u) => (u, Arc::from(local)),
        None if prefix.is_empty() => (Arc::from(""), Arc::from(local)),
        None => {
            return Err(invalid(
                "src-resolve.4.1",
                format!("the prefix '{prefix}' in '{value}' is not declared"),
            ));
        }
    };
    Ok(name)
}

fn occurs(node: &NodeHandle) -> R<(u32, Option<u32>)> {
    let number = |name: &str, v: &str| {
        let digits = v.strip_prefix('+').unwrap_or(v);
        v.parse::<u32>().map_err(|_| {
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                unsupported(format!("@{name} {v} is larger than this version handles"))
            } else {
                invalid("s4s-att-invalid", format!("'{v}' is not a valid @{name}"))
            }
        })
    };
    let min = match attr(node, "minOccurs") {
        Some(v) => number("minOccurs", &collapse(&v))?,
        None => 1,
    };
    let max = match attr(node, "maxOccurs").map(|v| collapse(&v)) {
        Some(v) if v == "unbounded" => None,
        Some(v) => Some(number("maxOccurs", &v)?),
        None => Some(1),
    };
    if max.is_some_and(|m| m < min) {
        return Err(invalid(
            "p-props-correct.2.1",
            format!("minOccurs {min} is greater than maxOccurs"),
        ));
    }
    Ok((min, max))
}

/// The derivation methods a `final` or `finalDefault` value names.
fn derivations(value: Option<&str>) -> Vec<&'static str> {
    const ALL: [&str; 4] = ["restriction", "extension", "list", "union"];
    let Some(v) = value else {
        return Vec::new();
    };
    if v.trim() == "#all" {
        return ALL.to_vec();
    }
    ALL.into_iter()
        .filter(|d| v.split_ascii_whitespace().any(|t| t == *d))
        .collect()
}

/// The substitutions a `block` or `blockDefault` value names.
fn blocked(value: Option<&str>) -> Vec<&'static str> {
    const ALL: [&str; 3] = ["extension", "restriction", "substitution"];
    let Some(v) = value else {
        return Vec::new();
    };
    if v.trim() == "#all" {
        return ALL.to_vec();
    }
    ALL.into_iter()
        .filter(|d| v.split_ascii_whitespace().any(|t| t == *d))
        .collect()
}

/// An element declaration's disallowed substitutions: its `block`, else
/// its document's `blockDefault`.
fn block_set(node: &NodeHandle, ctx: &DocContext) -> Vec<&'static str> {
    match attr(node, "block") {
        Some(v) => blocked(Some(&v)),
        None => ctx.block_default.clone(),
    }
}

fn display(name: &Name) -> String {
    if name.0.is_empty() {
        name.1.to_string()
    } else {
        format!("Q{{{}}}{}", name.0, name.1)
    }
}

fn to_qname(name: &Name) -> QName {
    let ns = (!name.0.is_empty()).then_some(&*name.0);
    QName::new(ns, None, &name.1)
}

/// Attributes on schema elements whose meaning this version does not
/// apply yet; a schema using them is reported unsupported.
const UNSUPPORTED_ATTRIBUTES: &[&str] = &["targetNamespace"];

/// `@default` or `@fixed` (whether fixed, and the value); both together
/// break `constraint`.
fn value_attribute(node: &NodeHandle, constraint: &'static str) -> R<Option<(bool, String)>> {
    match (attr(node, "default"), attr(node, "fixed")) {
        (Some(_), Some(_)) => Err(invalid(
            constraint,
            "a declaration cannot have both @default and @fixed",
        )),
        (Some(d), None) => Ok(Some((false, d))),
        (None, Some(f)) => Ok(Some((true, f))),
        (None, None) => Ok(None),
    }
}

fn which(fixed: bool) -> &'static str {
    if fixed { "fixed" } else { "default" }
}

/// Whether two typed values are equal, item by item, as XSD compares
/// values.
pub(super) fn same_values(a: &[AtomicValue], b: &[AtomicValue]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| urdr_xsd_types::restriction::equal(x, y))
}

/// Whether a particle can match no children.
pub(super) fn emptiable(p: &Particle) -> bool {
    p.min == 0
        || match &p.term {
            Term::Sequence(ps) | Term::All(ps) => ps.iter().all(emptiable),
            Term::Choice(ps) => ps.iter().any(emptiable),
            Term::Element(_) | Term::Any(_) => false,
        }
}

fn content_kind(c: &Content) -> &'static str {
    match c {
        Content::Empty => "empty",
        Content::Simple(_) => "simple",
        Content::Elements { mixed: true, .. } => "mixed",
        Content::Elements { .. } => "element-only",
        Content::Any => "any",
    }
}

/// A complex type's `xs:simpleContent` or `xs:complexContent` and the
/// `xs:extension` or `xs:restriction` in it, if it has one.
fn derivation_of(node: &NodeHandle) -> R<Option<(NodeHandle, NodeHandle)>> {
    let Some(c) = content(node).find(|c| is_xs(c, "simpleContent") || is_xs(c, "complexContent"))
    else {
        return Ok(None);
    };
    let parts: Vec<NodeHandle> = content(&c).collect();
    match parts.as_slice() {
        [d] if is_xs(d, "extension") || is_xs(d, "restriction") => Ok(Some((c.clone(), d.clone()))),
        _ => Err(invalid(
            "s4s-elt-must-match",
            format!(
                "xs:{} needs one xs:extension or xs:restriction",
                local_name(&c)
            ),
        )),
    }
}

fn check_supported_attributes(node: &NodeHandle) -> R<()> {
    for name in UNSUPPORTED_ATTRIBUTES {
        if attr(node, name).is_some() {
            return Err(unsupported(format!(
                "@{name} on xs:{} is not supported yet",
                local_name(node)
            )));
        }
    }
    Ok(())
}

/// An element declaration's or complex type's `final`, else its
/// document's `finalDefault`, as far as it names `extension` and
/// `restriction`.
fn final_set(node: &NodeHandle, ctx: &DocContext) -> Vec<&'static str> {
    match attr(node, "final") {
        Some(v) => derivations(Some(&v)),
        None => ctx.final_default.clone(),
    }
    .into_iter()
    .filter(|d| matches!(*d, "extension" | "restriction"))
    .collect()
}

impl Reader {
    /// The four `xsi:` attributes every schema declares (XSD 1.1 §3.2.7).
    fn declare_xsi_attributes(&mut self) {
        let locations = self.schema.add_type(
            TypeInfo {
                name: None,
                base: TypeAnnotation::AnySimpleType,
                simple: true,
                content: std::sync::OnceLock::new(),
                registered: std::sync::OnceLock::new(),
                uses: std::sync::OnceLock::new(),
            },
            TypeKind::Simple(SimpleType {
                variety: Variety::List(TypeRef::Builtin(AtomicType::AnyUri)),
                facets: Box::new(Facets {
                    white_space: Some(WhiteSpace::Collapse),
                    ..Facets::default()
                }),
                fixed: vec!["whiteSpace"],
                final_derivations: Vec::new(),
                value_type: None,
                assertions: Vec::new(),
            }),
        );
        let attributes = [
            ("type", TypeRef::Builtin(AtomicType::QName)),
            ("nil", TypeRef::Builtin(AtomicType::Boolean)),
            ("schemaLocation", TypeRef::Defined(locations)),
            (
                "noNamespaceSchemaLocation",
                TypeRef::Builtin(AtomicType::AnyUri),
            ),
        ];
        for (local, type_def) in attributes {
            let name: Name = (Arc::from(XSI_NAMESPACE), Arc::from(local));
            let id = AttributeId(self.schema.attributes.len());
            self.schema.attributes.push(AttributeDecl {
                name: name.clone(),
                type_def,
                value: None,
                inheritable: false,
            });
            self.schema.global_attributes.insert(name, id);
        }
    }

    /// The attributes of the XML namespace, as the schema document the
    /// W3C publishes for it declares them: as global declarations for an
    /// import of that namespace whose document the resolver does not find
    /// (`global`), otherwise as the built-in ones lax assessment uses.
    fn declare_xml_attributes(&mut self, global: bool) {
        let lang: Name = (Arc::from(XML_NAMESPACE), Arc::from("lang"));
        if self.schema.global_attributes.contains_key(&lang) || self.attributes.contains_key(&lang)
        {
            return;
        }
        let enumeration = |values: &[&str], ty: AtomicType| SimpleType {
            variety: Variety::Atomic(ty),
            facets: Box::new(Facets {
                enumeration: Some(
                    values
                        .iter()
                        .map(|v| {
                            vec![
                                AtomicValue::new(ty, Payload::String(Arc::from(*v)))
                                    .unwrap_or_else(|_| AtomicValue::string(*v)),
                            ]
                        })
                        .collect(),
                ),
                ..Facets::default()
            }),
            fixed: Vec::new(),
            final_derivations: Vec::new(),
            value_type: None,
            assertions: Vec::new(),
        };
        let anonymous = |base: AtomicType| TypeInfo {
            name: None,
            base: TypeAnnotation::Atomic(base),
            simple: true,
            content: std::sync::OnceLock::new(),
            registered: std::sync::OnceLock::new(),
            uses: std::sync::OnceLock::new(),
        };
        let empty = self.schema.add_type(
            anonymous(AtomicType::String),
            TypeKind::Simple(enumeration(&[""], AtomicType::String)),
        );
        let lang_type = self.schema.add_type(
            TypeInfo {
                name: None,
                base: TypeAnnotation::AnySimpleType,
                simple: true,
                content: std::sync::OnceLock::new(),
                registered: std::sync::OnceLock::new(),
                uses: std::sync::OnceLock::new(),
            },
            TypeKind::Simple(SimpleType {
                variety: Variety::Union(vec![
                    TypeRef::Builtin(AtomicType::Language),
                    TypeRef::Defined(empty),
                ]),
                facets: Box::default(),
                fixed: Vec::new(),
                final_derivations: Vec::new(),
                value_type: None,
                assertions: Vec::new(),
            }),
        );
        let space_type = self.schema.add_type(
            anonymous(AtomicType::NcName),
            TypeKind::Simple(enumeration(&["default", "preserve"], AtomicType::NcName)),
        );
        let attributes = [
            ("lang", TypeRef::Defined(lang_type)),
            ("space", TypeRef::Defined(space_type)),
            ("base", TypeRef::Builtin(AtomicType::AnyUri)),
            ("id", TypeRef::Builtin(AtomicType::Id)),
        ];
        for (local, type_def) in attributes {
            let name: Name = (Arc::from(XML_NAMESPACE), Arc::from(local));
            let id = AttributeId(self.schema.attributes.len());
            self.schema.attributes.push(AttributeDecl {
                name: name.clone(),
                type_def,
                value: None,
                inheritable: false,
            });
            if global {
                self.schema.global_attributes.insert(name, id);
            } else {
                self.schema.builtin_xml_attributes.insert(name, id);
            }
        }
    }

    /// Registers a global component of a schema document by name, to be
    /// built in the second pass.
    fn register(&mut self, kind: &str, name: &Name, child: &NodeHandle, ctx: &DocContext) -> R<()> {
        let name = name.clone();
        let duplicate = match kind {
            "element" => {
                let id = ElementId(self.schema.elements.len());
                self.schema.elements.push(ElementDecl {
                    name: name.clone(),
                    type_def: TypeRef::AnyType,
                    nillable: false,
                    value: None,
                    block: Vec::new(),
                    identity_constraints: Vec::new(),
                    is_abstract: false,
                    final_derivations: Vec::new(),
                    heads: Vec::new(),
                    alternatives: Vec::new(),
                });
                self.elements.push((child.clone(), ctx.clone(), id));
                self.schema
                    .global_elements
                    .insert(name.clone(), id)
                    .is_some()
            }
            "attribute" if &*name.1 == "xmlns" => {
                return Err(invalid("no-xmlns", "an attribute cannot be named xmlns"));
            }
            "attribute" if &*name.0 == XSI_NAMESPACE => {
                return Err(invalid(
                    "no-xsi",
                    format!("{} cannot be declared", display(&name)),
                ));
            }
            "attribute" => self
                .attributes
                .insert(name.clone(), (child.clone(), ctx.clone()))
                .is_some(),
            "group" => self
                .groups
                .insert(name.clone(), (child.clone(), ctx.clone()))
                .is_some(),
            "attributeGroup" => self
                .attribute_groups
                .insert(name.clone(), (child.clone(), ctx.clone()))
                .is_some(),
            // A notation (§3.14): a name for a format, with a public or a
            // system identifier.
            "notation" => {
                let public = attr(child, "public");
                let system = attr(child, "system");
                if public.is_none() && system.is_none() {
                    return Err(invalid(
                        "src-notation",
                        format!("xs:notation {} needs @public or @system", display(&name)),
                    ));
                }
                self.schema
                    .notations
                    .insert(name.clone(), (public, system))
                    .is_some()
            }
            _ => {
                // The schema for schema documents describes the built-in
                // types as well as it can in XML (`xs:anyType`, and the
                // datatypes in XSD 1.0); the built-in components stand.
                builtin(&name.0, &name.1).is_none()
                    && self
                        .types
                        .insert(name.clone(), (child.clone(), ctx.clone()))
                        .is_some()
            }
        };
        if duplicate {
            return Err(invalid(
                "sch-props-correct.2",
                format!(
                    "two global xs:{kind} declarations are named {}",
                    display(&name)
                ),
            ));
        }
        Ok(())
    }

    /// Registers a global component, or what replaces it: an overriding
    /// definition, or a redefinition with the original under a name only
    /// the redefinition refers to.
    fn place(
        &mut self,
        kind: &'static str,
        name: &Name,
        child: &NodeHandle,
        ctx: &DocContext,
        replacement: Option<&Replacement>,
    ) -> R<()> {
        match replacement {
            None => self.register(&local_name(child), name, child, ctx),
            // The overriding definition is copied into the overridden
            // document (§4.2.5), so that document's defaults
            // (`defaultAttributes`, `blockDefault`, ...) apply to it.
            Some(Replacement::Override(node)) => {
                self.used_replacements.insert(node_id(node));
                self.register(&local_name(node), name, node, ctx)
            }
            Some(Replacement::Redefine(node, rctx, outer)) => {
                self.used_replacements.insert(node_id(node));
                let renamed: Name = (
                    Arc::clone(&name.0),
                    Arc::from(format!("{}\u{1}{}", name.1, self.redefined.len()).as_str()),
                );
                self.redefined
                    .insert(node_id(node), (kind, name.clone(), renamed.clone()));
                self.redefining.push(node.clone());
                self.register(&local_name(child), &renamed, child, ctx)?;
                self.place(kind, name, node, rctx, outer.as_deref())
            }
        }
    }

    /// First pass: registers a document's global components by name.
    fn collect(
        &mut self,
        doc: &NodeHandle,
        resolver: &dyn SchemaResolver,
        including: Option<Arc<str>>,
    ) -> R<()> {
        self.collect_as(doc, resolver, including, &Replacements::default())
    }

    /// [`Reader::collect`], with the components `replace` names replaced
    /// as `xs:redefine` or `xs:override` says.
    fn collect_as(
        &mut self,
        doc: &NodeHandle,
        resolver: &dyn SchemaResolver,
        including: Option<Arc<str>>,
        replace: &Replacements,
    ) -> R<()> {
        if self.depth >= MAX_DEPTH {
            return Err(unsupported(format!(
                "includes and imports nested more than {MAX_DEPTH} documents deep"
            )));
        }
        self.depth += 1;
        let read = self.collect_document(doc, resolver, including, replace);
        self.depth -= 1;
        read
    }

    /// [`Reader::collect_as`] for one document, at the current depth.
    fn collect_document(
        &mut self,
        doc: &NodeHandle,
        resolver: &dyn SchemaResolver,
        including: Option<Arc<str>>,
        replace: &Replacements,
    ) -> R<()> {
        let uri = doc.tree().base_uri(doc.key());
        // The same document again, if it was read before under its URI.
        let tree = uri
            .as_ref()
            .and_then(|u| self.uris.get(u).copied())
            .unwrap_or_else(|| doc.tree().tree_id());
        if !replace.is_empty() && !self.replaced_docs.insert(tree) {
            return Err(unsupported(
                "a schema document redefined or overridden twice is not supported yet",
            ));
        }
        if !replace.is_empty() && self.docs.contains_key(&tree) {
            return Err(unsupported(
                "a schema document both included and redefined or overridden is not supported yet",
            ));
        }
        if replace.is_empty() && self.replaced_docs.contains(&tree) {
            return Err(unsupported(
                "a schema document both included and redefined or overridden is not supported yet",
            ));
        }
        if let Some(seen) = self.docs.get(&tree) {
            // Read already: an include or import cycle, or a document
            // named twice. A document without a target namespace included
            // into two namespaces would need reading twice.
            if let Some(t) = &including
                && seen.chameleon
                && *seen.target != **t
            {
                return Err(unsupported(
                    "a schema document included into two namespaces is not supported yet",
                ));
            }
            return Ok(());
        }
        if self.docs.len() >= MAX_DOCUMENTS {
            return Err(unsupported(format!(
                "a schema of more than {MAX_DOCUMENTS} schema documents"
            )));
        }
        let root = doc
            .children()
            .find(|c| c.kind() == NodeKind::Element)
            .ok_or_else(|| invalid("schema_reference", "the document is empty"))?;
        if !included(&root) {
            return Ok(());
        }
        if !is_xs(&root, "schema") {
            return Err(invalid(
                "schema_reference",
                "the document element is not xs:schema",
            ));
        }
        super::s4s::check(&root)?;
        let form = |name: &str| match attr(&root, name).map(|v| collapse(&v)).as_deref() {
            None | Some("unqualified") => Ok(false),
            Some("qualified") => Ok(true),
            Some(v) => Err(invalid(
                "s4s-att-invalid",
                format!("'{v}' is not a valid @{name}"),
            )),
        };
        let own = attr(&root, "targetNamespace");
        let chameleon = own.is_none() && including.as_ref().is_some_and(|t| !t.is_empty());
        let target: Arc<str> = match (own, &including) {
            (Some(own), Some(t)) if *own != **t => {
                return Err(invalid(
                    "src-include.2.1",
                    format!("an included document has the target namespace '{own}', not '{t}'"),
                ));
            }
            (Some(own), _) => Arc::from(own.as_str()),
            (None, Some(t)) => Arc::clone(t),
            (None, None) => Arc::from(""),
        };
        if let Some(u) = uri {
            self.uris.insert(u, tree);
        }
        self.docs.insert(
            tree,
            DocInfo {
                target: Arc::clone(&target),
                chameleon,
                imports: HashSet::new(),
            },
        );
        let base = doc.tree().base_uri(root.key());
        let ctx = DocContext {
            target,
            elements_qualified: form("elementFormDefault")?,
            attributes_qualified: form("attributeFormDefault")?,
            final_default: derivations(attr(&root, "finalDefault").as_deref()),
            block_default: blocked(attr(&root, "blockDefault").as_deref()),
            xpath_default: attr(&root, "xpathDefaultNamespace"),
            default_attributes: attr(&root, "defaultAttributes").map(|v| (root.clone(), v)),
            default_open_content: content(&root).find(|c| is_xs(c, "defaultOpenContent")),
        };
        if let Some(d) = &ctx.default_attributes {
            self.default_attributes.push(d.clone());
        }
        for child in content(&root) {
            if child.name().and_then(|n| n.namespace().map(str::to_owned))
                != Some(XS_NAMESPACE.to_owned())
            {
                return Err(invalid(
                    "s4s-elt-invalid",
                    format!("{} is not allowed in xs:schema", local_name(&child)),
                ));
            }
            let kind = local_name(&child);
            match kind.as_str() {
                "element" | "complexType" | "simpleType" | "attribute" | "group"
                | "attributeGroup" | "notation" => {
                    let Some(n) = attr(&child, "name") else {
                        return Err(invalid(
                            "s4s-att-must-appear",
                            format!("a global xs:{kind} needs @name"),
                        ));
                    };
                    let name: Name = (Arc::clone(&ctx.target), Arc::from(collapse(&n).as_str()));
                    let key = (component_kind(&kind), name.clone());
                    // What xs:redefine or xs:override puts in its place.
                    self.place(key.0, &name, &child, &ctx, replace.get(&key))?;
                }
                "include" => {
                    let Some(location) = attr(&child, "schemaLocation") else {
                        return Err(invalid(
                            "s4s-att-must-appear",
                            "xs:include needs @schemaLocation",
                        ));
                    };
                    let location = collapse(&location);
                    let found = resolver
                        .resolve(base.as_deref(), Some(&location), Some(&ctx.target))
                        .map_err(|e| {
                            invalid(
                                "src-include.1",
                                format!("'{location}' is not a schema document: {e}"),
                            )
                        })?;
                    if let Some(d) = found {
                        self.collect_as(&d, resolver, Some(Arc::clone(&ctx.target)), replace)?;
                    }
                }
                "redefine" | "override" => {
                    let Some(location) = attr(&child, "schemaLocation") else {
                        return Err(invalid(
                            "s4s-att-must-appear",
                            format!("xs:{kind} needs @schemaLocation"),
                        ));
                    };
                    let location = collapse(&location);
                    let found = resolver
                        .resolve(base.as_deref(), Some(&location), Some(&ctx.target))
                        .map_err(|e| {
                            invalid(
                                if kind == "redefine" {
                                    "src-redefine.2"
                                } else {
                                    "src-override.2"
                                },
                                format!("'{location}' is not a schema document: {e}"),
                            )
                        })?;
                    let mut own = Replacements::default();
                    for c in content(&child).filter(|c| !is_xs(c, "annotation")) {
                        let Some(n) = attr(&c, "name") else {
                            return Err(invalid(
                                "s4s-att-must-appear",
                                format!("xs:{} in xs:{kind} needs @name", local_name(&c)),
                            ));
                        };
                        let name: Name =
                            (Arc::clone(&ctx.target), Arc::from(collapse(&n).as_str()));
                        let key = (component_kind(&local_name(&c)), name.clone());
                        // An enclosing xs:override replaces this one's
                        // components; an enclosing xs:redefine redefines
                        // them in turn (§4.2.4, §4.2.5).
                        let r = match replace.get(&key) {
                            Some(o @ Replacement::Override(..)) => o.clone(),
                            outer if kind == "redefine" => Replacement::Redefine(
                                c.clone(),
                                ctx.clone(),
                                outer.cloned().map(Box::new),
                            ),
                            Some(outer) => outer.clone(),
                            None => Replacement::Override(c.clone()),
                        };
                        if own.insert(key, r).is_some() {
                            return Err(invalid(
                                "sch-props-correct.2",
                                format!("xs:{kind} names {} twice", display(&name)),
                            ));
                        }
                    }
                    let Some(d) = found else {
                        if own.is_empty() {
                            continue;
                        }
                        return Err(unsupported(format!(
                            "xs:{kind} of a schema document the resolver does not give is not supported yet"
                        )));
                    };
                    // An enclosing replacement of what this one does not
                    // name applies to the document too.
                    let mut merged = own.clone();
                    for (k, v) in replace {
                        merged.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                    if merged.is_empty() {
                        self.collect(&d, resolver, Some(Arc::clone(&ctx.target)))?;
                    } else {
                        self.collect_as(&d, resolver, Some(Arc::clone(&ctx.target)), &merged)?;
                    }
                    for (key, r) in &own {
                        if kind == "redefine"
                            && !self.used_replacements.contains(&node_id(r.node()))
                        {
                            return Err(invalid(
                                "src-redefine.5",
                                format!(
                                    "xs:redefine names {}, which the redefined document does not define",
                                    display(&key.1)
                                ),
                            ));
                        }
                    }
                }
                "import" => {
                    let namespace = attr(&child, "namespace");
                    let ns: Arc<str> = Arc::from(namespace.as_deref().unwrap_or(""));
                    if ns == ctx.target {
                        return Err(invalid(
                            "src-import.1.1",
                            "a document cannot import its own target namespace",
                        ));
                    }
                    if namespace.is_some() && ns.is_empty() {
                        return Err(invalid(
                            "src-import.1.1",
                            "an imported namespace cannot be the empty string",
                        ));
                    }
                    if let Some(info) = self.docs.get_mut(&tree) {
                        info.imports.insert(Arc::clone(&ns));
                    }
                    let location = attr(&child, "schemaLocation").map(|l| collapse(&l));
                    let found = resolver
                        .resolve(base.as_deref(), location.as_deref(), namespace.as_deref())
                        .map_err(|e| {
                            invalid(
                                "src-import.2",
                                format!("the imported schema is not a schema document: {e}"),
                            )
                        })?;
                    if found.is_none() && *ns == *XML_NAMESPACE {
                        self.declare_xml_attributes(true);
                    } else if found.is_none() && location.is_some() {
                        self.unread.insert(Arc::clone(&ns));
                    }
                    if let Some(d) = found {
                        let imported = d
                            .children()
                            .find(|c| c.kind() == NodeKind::Element)
                            .map(|r| attr(&r, "targetNamespace").unwrap_or_default());
                        if imported.as_deref().is_some_and(|t| *t != *ns) {
                            return Err(invalid(
                                "src-import.3.1",
                                format!("the imported document's target namespace is not '{ns}'"),
                            ));
                        }
                        self.collect(&d, resolver, None)?;
                    }
                }
                "defaultOpenContent" => {}
                other => {
                    return Err(invalid(
                        "s4s-elt-invalid",
                        format!("xs:{other} is not allowed in xs:schema"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Second pass: builds every global component.
    fn build(mut self) -> R<Schema> {
        self.check_redefinitions()?;
        // The built-in list types, so that `xsi:type` can name them too.
        for (local, item) in [
            ("NMTOKENS", AtomicType::NmToken),
            ("IDREFS", AtomicType::IdRef),
            ("ENTITIES", AtomicType::Entity),
        ] {
            self.list_type(&(Arc::from(XS_NAMESPACE), Arc::from(local)), item);
        }
        // In document order, so that which error a schema with several
        // gets is always the same.
        let mut names: Vec<Name> = self.types.keys().cloned().collect();
        names.sort_by(|a, b| self.types[a].0.cmp(&self.types[b].0));
        for name in &names {
            if is_xs(&self.types[name].0, "complexType") {
                self.declare_complex(name)?;
            }
        }
        for name in names {
            self.named_type(&name)?;
        }
        let mut names: Vec<Name> = self.attributes.keys().cloned().collect();
        names.sort_by(|a, b| self.attributes[a].0.cmp(&self.attributes[b].0));
        for name in names {
            self.global_attribute(&name)?;
        }
        let mut names: Vec<Name> = self.attribute_groups.keys().cloned().collect();
        names.sort_by(|a, b| self.attribute_groups[a].0.cmp(&self.attribute_groups[b].0));
        for name in names {
            self.named_attribute_group(&name)?;
        }
        let mut names: Vec<Name> = self.groups.keys().cloned().collect();
        names.sort_by(|a, b| self.groups[a].0.cmp(&self.groups[b].0));
        for name in names {
            self.named_group(&name)?;
        }
        for (root, value) in std::mem::take(&mut self.default_attributes) {
            let name = self.qname(&root, &value)?;
            self.named_attribute_group(&name)?;
        }
        let elements = std::mem::take(&mut self.elements);
        // Elements without a type of their own take their first head's
        // type, once it is known.
        let mut untyped: Vec<(NodeHandle, ElementId)> = Vec::new();
        for (node, ctx, id) in elements {
            check_supported_attributes(&node)?;
            let mut heads = Vec::new();
            if let Some(v) = attr(&node, "substitutionGroup") {
                for q in v.split_ascii_whitespace() {
                    let name = self.qname(&node, q)?;
                    let head =
                        self.schema
                            .global_elements
                            .get(&name)
                            .copied()
                            .ok_or_else(|| {
                                self.missing(
                                    &name,
                                    format!("no element named {} is declared", display(&name)),
                                )
                            })?;
                    heads.push(head);
                }
            }
            let own_type = attr(&node, "type").is_some()
                || content(&node).any(|c| is_xs(&c, "complexType") || is_xs(&c, "simpleType"));
            let type_def = self.element_type(&node, &ctx)?;
            let alternatives = self.type_table(&node, &ctx)?;
            let decl = &mut self.schema.elements[id.0];
            decl.type_def = type_def;
            decl.alternatives = alternatives;
            decl.nillable = boolean(&node, "nillable")?;
            decl.block = block_set(&node, &ctx);
            decl.is_abstract = boolean(&node, "abstract")?;
            decl.final_derivations = final_set(&node, &ctx);
            decl.heads = heads;
            if !own_type && !decl.heads.is_empty() {
                untyped.push((node.clone(), id));
            }
            self.identity_constraints(&node, &ctx, id)?;
            if own_type || self.schema.elements[id.0].heads.is_empty() {
                self.element_value_when_complete(&node, id)?;
            }
        }
        self.head_types(untyped)?;
        // The types whose base was not complete, and the local elements of
        // named groups. Building either can add more of both.
        let mut next = 0;
        loop {
            if let Some(i) = self
                .deferred_types
                .iter()
                .position(|(_, _, id)| !self.base_incomplete(*id))
            {
                let (node, ctx, id) = self.deferred_types.remove(i);
                self.complex_body(&node, &ctx, id)?;
                continue;
            }
            if !self.deferred_types.is_empty() {
                return Err(unsupported(
                    "complex types whose bases depend on each other are not supported yet",
                ));
            }
            let Some((node, ctx, id)) = self.local_elements.get(next).cloned() else {
                break;
            };
            next += 1;
            let type_def = self.element_type(&node, &ctx)?;
            self.schema.elements[id.0].type_def = type_def;
            self.schema.elements[id.0].alternatives = self.type_table(&node, &ctx)?;
            self.element_value_when_complete(&node, id)?;
        }
        for (node, id) in std::mem::take(&mut self.pending_values) {
            let type_def = self.schema.elements[id.0].type_def;
            self.schema.elements[id.0].value = self.element_value(&node, type_def)?;
        }
        self.resolve_constraint_references()?;
        self.substitution_groups()?;
        self.check_type_tables()?;
        self.check_notation_types()?;
        self.check_redefined_restrictions()?;
        // The constraints on model groups hold for named groups too, even
        // those no type uses. The verdict depends only on the model's
        // tree, and large schemas repeat models (each type that refers to
        // a TEI group has a copy of it), so each distinct model is checked
        // once.
        let mut groups: Vec<&Name> = self.built_groups.keys().collect();
        groups.sort();
        let mut checked: HashSet<&Particle> = HashSet::new();
        for name in groups {
            let particle = &self.built_groups[name];
            if !checked.contains(particle) {
                super::content::check_model(&self.schema, particle)?;
                checked.insert(particle);
            }
        }
        for t in &self.schema.types {
            if let TypeKind::Complex(ComplexType {
                content: Content::Elements { particle, .. },
                ..
            }) = &t.kind
                && !checked.contains(particle)
            {
                super::content::check_model(&self.schema, particle)?;
                checked.insert(particle);
            }
        }
        for id in 0..self.schema.types.len() {
            self.check_restriction(TypeId(id))?;
        }
        self.schema.link_value_types();
        Ok(self.schema)
    }

    /// Gives each element declaration without a type of its own the type
    /// of its first head (§3.3.2.3), heads before members.
    fn head_types(&mut self, mut untyped: Vec<(NodeHandle, ElementId)>) -> R<()> {
        while !untyped.is_empty() {
            let waiting: HashSet<ElementId> = untyped.iter().map(|(_, id)| *id).collect();
            let before = untyped.len();
            let mut i = 0;
            while i < untyped.len() {
                let id = untyped[i].1;
                let head = self.schema.elements[id.0].heads[0];
                if waiting.contains(&head) && head != id {
                    i += 1;
                    continue;
                }
                let (node, id) = untyped.remove(i);
                if head == id {
                    return Err(invalid(
                        "e-props-correct.6",
                        format!(
                            "{} is in its own substitution group",
                            display(&self.schema.elements[id.0].name)
                        ),
                    ));
                }
                self.schema.elements[id.0].type_def = self.schema.elements[head.0].type_def;
                self.element_value_when_complete(&node, id)?;
            }
            if untyped.len() == before {
                return Err(invalid(
                    "e-props-correct.6",
                    "substitution groups form a circle",
                ));
            }
        }
        Ok(())
    }

    /// Checks the substitution groups (`e-props-correct.4`,
    /// `e-props-correct.6`) and works out, for each head and each abstract
    /// element, the declarations an element particle naming it matches.
    fn substitution_groups(&mut self) -> R<()> {
        let n = self.schema.elements.len();
        // Each declaration's heads, transitively; no declaration may reach
        // itself.
        let mut members: HashMap<ElementId, Vec<ElementId>> = HashMap::new();
        for e in 0..n {
            let e = ElementId(e);
            let decl = &self.schema.elements[e.0];
            for &h in &decl.heads {
                let head = &self.schema.elements[h.0];
                if !self.schema.derives(decl.type_def, head.type_def, true) {
                    return Err(invalid(
                        "e-props-correct.4",
                        format!(
                            "the type of {} is not derived from the type of its head {}",
                            display(&decl.name),
                            display(&head.name)
                        ),
                    ));
                }
                if !self.schema.derives_avoiding(
                    decl.type_def,
                    head.type_def,
                    &head.final_derivations,
                ) {
                    return Err(invalid(
                        "e-props-correct.4",
                        format!(
                            "{} cannot join the substitution group of {}: its @final forbids the derivation",
                            display(&decl.name),
                            display(&head.name)
                        ),
                    ));
                }
            }
            let mut seen: HashSet<ElementId> = HashSet::new();
            let mut stack: Vec<ElementId> = decl.heads.clone();
            while let Some(h) = stack.pop() {
                if h == e {
                    return Err(invalid(
                        "e-props-correct.6",
                        format!(
                            "{} is in its own substitution group",
                            display(&self.schema.elements[e.0].name)
                        ),
                    ));
                }
                if seen.insert(h) {
                    members.entry(h).or_default().push(e);
                    stack.extend(self.schema.elements[h.0].heads.iter().copied());
                }
            }
        }
        let mut groups: HashMap<ElementId, HashMap<Name, ElementId>> = HashMap::new();
        let mut substitutes: HashMap<ElementId, HashMap<Name, ElementId>> = HashMap::new();
        for e in 0..n {
            let h = ElementId(e);
            let head = &self.schema.elements[e];
            let group = members.get(&h);
            if group.is_none() && !head.is_abstract {
                continue;
            }
            let mut allowed: HashMap<Name, ElementId> = HashMap::new();
            // The group Element Declarations Consistent and Unique
            // Particle Attribution count: abstract members too (bug 4337).
            let mut counted: HashMap<Name, ElementId> = HashMap::new();
            counted.insert(head.name.clone(), h);
            if !head.is_abstract {
                allowed.insert(head.name.clone(), h);
            }
            if !head.block.contains(&"substitution") {
                let mut blocked: Vec<&'static str> = head.block.clone();
                if let TypeRef::Defined(t) = head.type_def
                    && let TypeKind::Complex(ct) = &self.schema.types[t.0].kind
                {
                    blocked.extend(ct.block.iter().copied());
                }
                for &m in group.into_iter().flatten() {
                    let decl = &self.schema.elements[m.0];
                    if !self
                        .schema
                        .derives_avoiding(decl.type_def, head.type_def, &blocked)
                    {
                        continue;
                    }
                    counted.insert(decl.name.clone(), m);
                    if !decl.is_abstract {
                        allowed.insert(decl.name.clone(), m);
                    }
                }
            }
            substitutes.insert(h, allowed);
            groups.insert(h, counted);
        }
        self.schema.substitutes = substitutes;
        self.schema.groups = groups;
        Ok(())
    }

    /// A redefined group without a reference to its original must
    /// restrict it (`src-redefine.6.2.2`), and so must an attribute group
    /// (`src-redefine.7.2.2`).
    fn check_redefined_restrictions(&mut self) -> R<()> {
        for (kind, name, original) in std::mem::take(&mut self.redefined_restrictions) {
            if kind == "group" {
                let new = self.named_group(&name)?;
                let old = self.named_group(&original)?;
                match super::content::restricts(&self.schema, &new, &old) {
                    Restricts::Yes => {}
                    Restricts::No(why) => {
                        return Err(invalid(
                            "src-redefine.6.2.2",
                            format!(
                                "the redefinition of {} does not restrict its original: {why}",
                                display(&name)
                            ),
                        ));
                    }
                    Restricts::Unchecked => {
                        return Err(unsupported(
                            "checking that a redefined group restricts its original is not supported for this model yet",
                        ));
                    }
                }
            } else {
                let new = self.named_attribute_group(&name)?;
                let old = self.named_attribute_group(&original)?;
                let fail = |why: String| {
                    Err(invalid(
                        "src-redefine.7.2.2",
                        format!(
                            "the redefinition of {} does not restrict its original: {why}",
                            display(&name)
                        ),
                    ))
                };
                for u in &new.uses {
                    let d = &self.schema.attributes[u.declaration.0];
                    let base = old
                        .uses
                        .iter()
                        .find(|b| self.schema.attributes[b.declaration.0].name == d.name);
                    match base {
                        Some(b) => {
                            let bd = &self.schema.attributes[b.declaration.0];
                            if b.required && !u.required {
                                return fail(format!("{} must stay required", display(&d.name)));
                            }
                            if let Some(bv) = b.value.as_ref().filter(|v| v.fixed)
                                && !u
                                    .value
                                    .as_ref()
                                    .is_some_and(|v| v.fixed && same_values(&v.values, &bv.values))
                            {
                                return fail(format!(
                                    "{} must keep its fixed value",
                                    display(&d.name)
                                ));
                            }
                            if !self.schema.derives(d.type_def, bd.type_def, false) {
                                return fail(format!(
                                    "the type of {} is not derived from its original type",
                                    display(&d.name)
                                ));
                            }
                        }
                        None if old
                            .wildcard
                            .as_ref()
                            .is_some_and(|w| self.schema.wildcard_allows(w, &d.name, false)) => {}
                        None => {
                            return fail(format!(
                                "the original has no attribute {}",
                                display(&d.name)
                            ));
                        }
                    }
                }
                for b in old.uses.iter().filter(|b| b.required) {
                    let bn = &self.schema.attributes[b.declaration.0].name;
                    if !new
                        .uses
                        .iter()
                        .any(|u| self.schema.attributes[u.declaration.0].name == *bn)
                    {
                        return fail(format!("the required attribute {} is missing", display(bn)));
                    }
                }
                match (&new.wildcard, &old.wildcard) {
                    (Some(_), None) => return fail("it adds an attribute wildcard".into()),
                    (Some(n), Some(o)) if !n.subset_of(o) => {
                        return fail("its attribute wildcard allows more".into());
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Resolves a QName in a schema document: against the element's
    /// namespaces, then into the including document's namespace for a
    /// chameleon include. A name in another namespace than the document's
    /// target needs an `xs:import` of it, except the XSD and XSI
    /// namespaces (`src-resolve.4.2`).
    fn qname(&self, node: &NodeHandle, value: &str) -> R<Name> {
        let mut name = qname(node, value)?;
        let Some(doc) = self.docs.get(&node.tree().tree_id()) else {
            return Ok(name);
        };
        if doc.chameleon && name.0.is_empty() {
            name.0 = Arc::clone(&doc.target);
        }
        if *name.0 != *doc.target
            && &*name.0 != XS_NAMESPACE
            && &*name.0 != XSI_NAMESPACE
            && !doc.imports.contains(&name.0)
        {
            return Err(invalid(
                "src-resolve.4.2",
                format!("'{value}' is in a namespace this document does not import"),
            ));
        }
        Ok(self.redefined_name(node, name))
    }

    /// Inside a component of `xs:redefine`, the reference to the component
    /// itself (a type's base, a group's or attribute group's reference to
    /// itself) means the original definition (§4.2.4).
    fn redefined_name(&self, node: &NodeHandle, name: Name) -> Name {
        if self.redefined.is_empty() {
            return name;
        }
        let mut cur = Some(node.clone());
        while let Some(x) = cur {
            if let Some((kind, original, renamed)) = self.redefined.get(&node_id(&x)) {
                let itself = node_id(&x) == node_id(node);
                let applies = match *kind {
                    "type" => is_xs(node, "restriction") || is_xs(node, "extension"),
                    "group" => !itself && is_xs(node, "group"),
                    "attributeGroup" => !itself && is_xs(node, "attributeGroup"),
                    _ => false,
                };
                if applies && name == *original {
                    return renamed.clone();
                }
                return name;
            }
            cur = x.parent();
        }
        name
    }

    /// The constraints on the components of `xs:redefine` (§4.2.4): a type
    /// is derived from its original, and a group or attribute group
    /// refers to its original at most once.
    fn check_redefinitions(&mut self) -> R<()> {
        let mut restrictions = Vec::new();
        for node in &self.redefining {
            let Some((kind, name, renamed)) = self.redefined.get(&node_id(node)) else {
                continue;
            };
            let mut self_refs = 0usize;
            let mut base_ok = false;
            let mut stack = vec![node.clone()];
            while let Some(n) = stack.pop() {
                let reference = match *kind {
                    "type" if is_xs(&n, "restriction") || is_xs(&n, "extension") => {
                        attr(&n, "base")
                    }
                    "group" if is_xs(&n, "group") && node_id(&n) != node_id(node) => {
                        attr(&n, "ref")
                    }
                    "attributeGroup"
                        if is_xs(&n, "attributeGroup") && node_id(&n) != node_id(node) =>
                    {
                        attr(&n, "ref")
                    }
                    _ => None,
                };
                if let Some(r) = reference
                    && self.qname(&n, &r).is_ok_and(|q| q == *renamed)
                {
                    self_refs += 1;
                    if *kind == "group" && occurs(&n)? != (1, Some(1)) {
                        return Err(invalid(
                            "src-redefine.6.1.2",
                            format!(
                                "the redefinition of {} refers to its original with occurrences other than 1",
                                display(name)
                            ),
                        ));
                    }
                    // A type's base must be the original itself, on the
                    // derivation directly in the type.
                    base_ok |= n
                        .parent()
                        .and_then(|p| p.parent())
                        .is_some_and(|g| node_id(&g) == node_id(node))
                        || n.parent().is_some_and(|p| node_id(&p) == node_id(node));
                }
                stack.extend(content(&n));
            }
            match *kind {
                "type" if !base_ok => {
                    return Err(invalid(
                        "src-redefine.5",
                        format!(
                            "the redefinition of {} must be derived from its original",
                            display(name)
                        ),
                    ));
                }
                "group" | "attributeGroup" if self_refs == 0 => {
                    restrictions.push((*kind, name.clone(), renamed.clone()));
                }
                "group" | "attributeGroup" if self_refs > 1 => {
                    return Err(invalid(
                        if *kind == "group" {
                            "src-redefine.6.1.1"
                        } else {
                            "src-redefine.7.1.1"
                        },
                        format!(
                            "the redefinition of {} refers to its original more than once",
                            display(name)
                        ),
                    ));
                }
                _ => {}
            }
        }
        self.redefined_restrictions = restrictions;
        Ok(())
    }

    /// A reference to a component that does not exist: `src-resolve`, or
    /// unsupported when its namespace was imported from a location the
    /// resolver did not give, since the document there might declare it.
    fn missing(&self, name: &Name, message: String) -> SchemaError {
        if self.unread.contains(&name.0) {
            unsupported(format!(
                "{message}: the schema document for '{}' could not be read",
                name.0
            ))
        } else {
            invalid("src-resolve", message)
        }
    }

    /// The type a type-valued attribute names.
    fn resolve_type(&mut self, node: &NodeHandle, value: &str) -> R<TypeRef> {
        let name = self.qname(node, value)?;
        if let Some(t) = self.schema.global_types.get(&name) {
            return Ok(*t);
        }
        if name.0.as_ref() == XS_NAMESPACE {
            let item = match name.1.as_ref() {
                "NMTOKENS" => Some(AtomicType::NmToken),
                "IDREFS" => Some(AtomicType::IdRef),
                "ENTITIES" => Some(AtomicType::Entity),
                _ => None,
            };
            if let Some(item) = item {
                return Ok(TypeRef::Defined(self.list_type(&name, item)));
            }
            if let Some(t) = builtin(&name.0, &name.1) {
                return Ok(t);
            }
            if &*name.1 == "error" {
                return Ok(TypeRef::Defined(self.error_type(&name)));
            }
        }
        if self.types.contains_key(&name) {
            return self.named_type(&name);
        }
        Err(self.missing(
            &name,
            format!("no type named {} is defined", display(&name)),
        ))
    }

    /// `xs:error` (§3.16.7.3): a union with no members, which no value
    /// and no element is valid against. Type alternatives use it to make
    /// an element invalid.
    fn error_type(&mut self, name: &Name) -> TypeId {
        let info = TypeInfo {
            name: Some(to_qname(name)),
            base: TypeAnnotation::AnySimpleType,
            simple: true,
            content: std::sync::OnceLock::new(),
            registered: std::sync::OnceLock::new(),
            uses: std::sync::OnceLock::new(),
        };
        let id = self.schema.add_type(
            info,
            TypeKind::Simple(SimpleType {
                variety: Variety::Union(Vec::new()),
                facets: Box::new(Facets::default()),
                fixed: Vec::new(),
                final_derivations: Vec::new(),
                value_type: None,
                assertions: Vec::new(),
            }),
        );
        self.schema
            .global_types
            .insert(name.clone(), TypeRef::Defined(id));
        id
    }

    fn list_type(&mut self, name: &Name, item: AtomicType) -> TypeId {
        if let Some(id) = self.lists.get(&item) {
            return *id;
        }
        let info = TypeInfo {
            name: Some(to_qname(name)),
            base: TypeAnnotation::AnySimpleType,
            simple: true,
            content: std::sync::OnceLock::new(),
            registered: std::sync::OnceLock::new(),
            uses: std::sync::OnceLock::new(),
        };
        let id = self.schema.add_type(
            info,
            TypeKind::Simple(SimpleType {
                variety: Variety::List(TypeRef::Builtin(item)),
                facets: Box::new(Facets {
                    min_length: Some(1),
                    white_space: Some(WhiteSpace::Collapse),
                    ..Facets::default()
                }),
                fixed: vec!["whiteSpace"],
                final_derivations: Vec::new(),
                value_type: None,
                assertions: Vec::new(),
            }),
        );
        self.lists.insert(item, id);
        self.schema
            .global_types
            .insert(name.clone(), TypeRef::Defined(id));
        id
    }

    fn named_type(&mut self, name: &Name) -> R<TypeRef> {
        if let Some(t) = self.schema.global_types.get(name).copied() {
            if let TypeRef::Defined(id) = t {
                self.ensure_built(id)?;
            }
            return Ok(t);
        }
        let (node, ctx) = self.types[name].clone();
        if is_xs(&node, "complexType") {
            let id = self.declare_complex(name)?;
            self.ensure_built(id)?;
            return Ok(TypeRef::Defined(id));
        }
        if !self.building.insert(name.clone()) {
            return Err(invalid(
                "st-props-correct.2",
                format!("{} is derived from itself", display(name)),
            ));
        }
        let t = self.simple_type(&node, &ctx, Some(name))?;
        self.building.remove(name);
        Ok(t)
    }

    /// The type of an element declaration: `@type`, an inline type, or
    /// `xs:anyType`.
    fn element_type(&mut self, node: &NodeHandle, ctx: &DocContext) -> R<TypeRef> {
        let inline: Vec<NodeHandle> = content(node)
            .filter(|c| is_xs(c, "complexType") || is_xs(c, "simpleType"))
            .collect();
        for c in content(node) {
            let k = local_name(&c);
            if !matches!(
                k.as_str(),
                "complexType" | "simpleType" | "unique" | "key" | "keyref" | "alternative"
            ) {
                return Err(unsupported(format!(
                    "xs:{k} in xs:element is not supported yet"
                )));
            }
        }
        match (attr(node, "type"), inline.as_slice()) {
            (Some(_), [_, ..]) => Err(invalid(
                "src-element.3",
                "an element declaration has both @type and an inline type",
            )),
            (Some(t), []) => self.resolve_type(node, &t),
            (None, [t]) if is_xs(t, "complexType") => self.complex_type(t, ctx),
            (None, [t]) => self.simple_type(t, ctx, None),
            (None, [_, _, ..]) => Err(invalid(
                "s4s-elt-invalid",
                "an element declaration has more than one inline type",
            )),
            (None, []) => Ok(TypeRef::AnyType),
        }
    }

    /// An anonymous complex type definition (`xs:complexType`).
    fn complex_type(&mut self, node: &NodeHandle, ctx: &DocContext) -> R<TypeRef> {
        let id = self.complex_head(node, ctx, None)?;
        self.finish_complex(node, ctx, id)?;
        Ok(TypeRef::Defined(id))
    }

    /// Declares a named complex type: its base type (declared first if it
    /// is a named complex type too) and an entry in the table, whose
    /// content [`Reader::ensure_built`] builds. Declaring every named
    /// complex type first lets any type's content refer to any other.
    fn declare_complex(&mut self, name: &Name) -> R<TypeId> {
        if let Some(TypeRef::Defined(id)) = self.schema.global_types.get(name) {
            return Ok(*id);
        }
        if !self.declaring.insert(name.clone()) {
            return Err(invalid(
                "ct-props-correct.3",
                format!("{} is derived from itself", display(name)),
            ));
        }
        let (node, ctx) = self.types[name].clone();
        if let Some((_, d)) = derivation_of(&node)?
            && let Some(b) = attr(&d, "base")
        {
            let base = self.qname(&d, &b)?;
            if self
                .types
                .get(&base)
                .is_some_and(|(n, _)| is_xs(n, "complexType"))
            {
                self.declare_complex(&base)?;
            }
        }
        let id = self.complex_head(&node, &ctx, Some(name))?;
        self.declaring.remove(name);
        self.unbuilt.insert(id, (node, ctx));
        Ok(id)
    }

    /// Builds the content of a declared named complex type, if not built
    /// yet.
    fn ensure_built(&mut self, id: TypeId) -> R<()> {
        if let Some((node, ctx)) = self.unbuilt.remove(&id) {
            self.finish_complex(&node, &ctx, id)?;
        }
        Ok(())
    }

    /// Builds a complex type's content once its base has one: now, or,
    /// when the base is still being built (a base that contains an element
    /// of this type), after the global components.
    fn finish_complex(&mut self, node: &NodeHandle, ctx: &DocContext, id: TypeId) -> R<()> {
        if let TypeKind::Complex(ComplexType {
            base: TypeRef::Defined(b),
            ..
        }) = self.schema.types[id.0].kind
        {
            self.ensure_built(b)?;
        }
        if self.base_incomplete(id) {
            self.deferred_types.push((node.clone(), ctx.clone(), id));
            Ok(())
        } else {
            self.complex_body(node, ctx, id)
        }
    }

    /// A complex type's base, derivation and `final`, as an entry in the
    /// table without content yet.
    fn complex_head(
        &mut self,
        node: &NodeHandle,
        ctx: &DocContext,
        name: Option<&Name>,
    ) -> R<TypeId> {
        let is_abstract = boolean(node, "abstract")?;
        let final_derivations = final_set(node, ctx);
        let block: Vec<&'static str> = block_set(node, ctx)
            .into_iter()
            .filter(|d| matches!(*d, "extension" | "restriction"))
            .collect();
        let (base, derivation) = match derivation_of(node)? {
            Some((_, d)) => {
                let Some(b) = attr(&d, "base") else {
                    return Err(invalid(
                        "s4s-att-must-appear",
                        format!("xs:{} needs @base", local_name(&d)),
                    ));
                };
                let method = if is_xs(&d, "extension") {
                    Derivation::Extension
                } else {
                    Derivation::Restriction
                };
                (self.resolve_type(&d, &b)?, method)
            }
            None => (TypeRef::AnyType, Derivation::Restriction),
        };
        let method = match derivation {
            Derivation::Extension => "extension",
            Derivation::Restriction => "restriction",
        };
        let forbidden = match base {
            TypeRef::Defined(id) => match &self.schema.types[id.0].kind {
                TypeKind::Simple(st) => st.final_derivations.contains(&method),
                TypeKind::Complex(ct) => ct.final_derivations.contains(&method),
            },
            _ => false,
        };
        if forbidden {
            return Err(invalid(
                match derivation {
                    Derivation::Extension => "cos-ct-extends.1.1",
                    Derivation::Restriction => "derivation-ok-restriction.1",
                },
                format!("the base type's @final forbids derivation by {method}"),
            ));
        }
        let info = TypeInfo {
            name: name.map(to_qname),
            base: self.schema.annotation(base),
            simple: false,
            content: std::sync::OnceLock::new(),
            registered: std::sync::OnceLock::new(),
            uses: std::sync::OnceLock::new(),
        };
        let id = self.schema.add_type(
            info,
            TypeKind::Complex(ComplexType {
                base,
                derivation,
                final_derivations,
                is_abstract,
                block,
                content: Content::Empty,
                attributes: Vec::new(),
                attribute_wildcard: None,
                open_content: None,
                assertions: Vec::new(),
            }),
        );
        if let Some(n) = name {
            self.schema
                .global_types
                .insert(n.clone(), TypeRef::Defined(id));
        }
        self.incomplete.insert(id);
        Ok(id)
    }

    /// Whether the base of the complex type `id` has no content yet.
    fn base_incomplete(&self, id: TypeId) -> bool {
        match &self.schema.types[id.0].kind {
            TypeKind::Complex(ComplexType {
                base: TypeRef::Defined(b),
                ..
            }) => self.incomplete.contains(b),
            _ => false,
        }
    }

    /// The content and attributes of the complex type `id`, from its
    /// definition `node` and its base type (§3.4.2).
    fn complex_body(&mut self, node: &NodeHandle, ctx: &DocContext, id: TypeId) -> R<()> {
        let TypeKind::Complex(ct) = &self.schema.types[id.0].kind else {
            return Ok(());
        };
        let (base, derivation) = (ct.base, ct.derivation);
        // The base's content and attributes; `None` for a simple base.
        let base_type: Option<(Content, Vec<AttributeUse>, Option<Wildcard>)> = match base {
            TypeRef::AnyType => Some((Content::Any, Vec::new(), None)),
            TypeRef::Defined(b) => match &self.schema.types[b.0].kind {
                TypeKind::Complex(b) => Some((
                    b.content.clone(),
                    b.attributes.clone(),
                    b.attribute_wildcard.clone(),
                )),
                TypeKind::Simple(_) => None,
            },
            _ => None,
        };
        let base_open = match base {
            TypeRef::Defined(b) => match &self.schema.types[b.0].kind {
                TypeKind::Complex(b) => b.open_content,
                TypeKind::Simple(_) => None,
            },
            _ => None,
        };
        let mut open_element: Option<NodeHandle> = None;
        let derived = derivation_of(node)?;
        let simple = derived
            .as_ref()
            .is_some_and(|(c, _)| is_xs(c, "simpleContent"));
        let body = derived.as_ref().map_or(node.clone(), |(_, d)| d.clone());
        let mixed = match &derived {
            Some((c, _)) if attr(c, "mixed").is_some() => boolean(c, "mixed")?,
            _ => boolean(node, "mixed")?,
        };
        if derived.is_some() && !simple && base_type.is_none() {
            return Err(invalid(
                "src-ct.1",
                "the base of xs:complexContent must be a complex type",
            ));
        }
        let mut particle: Option<(NodeHandle, Particle)> = None;
        let mut uses = Vec::new();
        let mut prohibited = Vec::new();
        let mut own_wildcard = None;
        let mut groups = AttributeSet::default();
        let mut inline_simple = None;
        let mut facets = Vec::new();
        let mut asserts = Vec::new();
        for c in content(&body) {
            let k = local_name(&c);
            let xs = is_xs(&c, &k);
            match k.as_str() {
                "sequence" | "choice" | "all" if xs && !simple && particle.is_none() => {
                    let p = self.group(&c, ctx)?;
                    particle = Some((c, p));
                }
                "group" if xs && !simple && particle.is_none() => {
                    let p = self.group_ref(&c)?;
                    particle = Some((c, p));
                }
                "attribute" if xs => match self.attribute_use(&c, ctx)? {
                    AttributeItem::Use(u) => uses.push(u),
                    AttributeItem::Prohibited(n) => prohibited.push(n),
                },
                "attributeGroup" if xs => groups.add(self.attribute_group_ref(&c)?),
                "anyAttribute" if xs => own_wildcard = Some(self.wildcard(&c, ctx, false)?),
                "openContent" if xs && !simple => open_element = Some(c),
                "assert" if xs => asserts.push(self.assertion(&c, ctx)?),
                "simpleType"
                    if xs
                        && simple
                        && derivation == Derivation::Restriction
                        && inline_simple.is_none()
                        && facets.is_empty() =>
                {
                    inline_simple = Some(c);
                }
                _ if simple && derivation == Derivation::Restriction && uses.is_empty() => {
                    facets.push(c);
                }
                _ => {
                    return Err(invalid(
                        "s4s-elt-invalid-content",
                        format!("xs:{k} is not allowed in xs:{}", local_name(&body)),
                    ));
                }
            }
        }
        let base_content = base_type.as_ref().map(|b| &b.0);
        let mut content_type = if simple {
            self.simple_content_type(base, derivation, base_content, inline_simple, &facets, ctx)?
        } else {
            self.complex_content_type(derivation, base_content, particle, mixed)?
        };
        // Open content (§3.4.2.3.3): the type's own, else its document's
        // default, merged with the base's for an extension.
        let own_open = match &open_element {
            Some(e) => self.open_content(e, ctx)?,
            None => match &ctx.default_open_content {
                Some(d)
                    if !simple
                        && (!matches!(content_type, Content::Empty)
                            || boolean(d, "appliesToEmpty")?) =>
                {
                    self.open_content(d, ctx)?
                }
                _ => None,
            },
        };
        let open_content = match (derivation, base_open, own_open) {
            (Derivation::Extension, Some(b), None) => Some(b),
            (Derivation::Extension, Some(b), Some(w)) => {
                if b.interleave && !w.interleave {
                    return Err(invalid(
                        "cos-ct-extends.1.4.3.2.2.3",
                        "an extension of a type with interleaved open content cannot make it a suffix",
                    ));
                }
                let union =
                    self.schema.wildcards[w.wildcard.0].union(&self.schema.wildcards[b.wildcard.0]);
                self.schema.wildcards.push(union);
                Some(OpenContent {
                    interleave: w.interleave,
                    wildcard: WildcardId(self.schema.wildcards.len() - 1),
                })
            }
            (_, _, w) => w,
        };
        if open_content.is_some() && matches!(content_type, Content::Empty) {
            content_type = Content::Elements {
                particle: Particle {
                    min: 1,
                    max: Some(1),
                    term: Term::Sequence(Vec::new()),
                },
                mixed,
            };
        }
        let applies = attr(node, "defaultAttributesApply").is_none()
            || boolean(node, "defaultAttributesApply")?;
        if applies && let Some((root, value)) = &ctx.default_attributes {
            let name = self.qname(root, value)?;
            groups.add(self.named_attribute_group(&name)?);
        }
        let mut set = AttributeSet {
            uses,
            wildcard: own_wildcard,
        };
        set.add(groups);
        let (uses, wildcard) = match (derivation, base_type) {
            // The base's attributes, then the type's own; the wildcards'
            // union (§3.4.2.5).
            (Derivation::Extension, Some((_, base_uses, base_wildcard))) => {
                let mut all = base_uses;
                all.extend(set.uses);
                let wildcard = match (set.wildcard, base_wildcard) {
                    (Some(w), Some(b)) => Some(w.union(&b)),
                    (w, b) => w.or(b),
                };
                (all, wildcard)
            }
            // The type's own attributes, and those of the base it neither
            // declares again nor prohibits.
            (Derivation::Restriction, Some((_, base_uses, _))) => {
                let mut all = set.uses;
                for u in base_uses {
                    let n = &self.schema.attributes[u.declaration.0].name;
                    let declared = all
                        .iter()
                        .any(|o| self.schema.attributes[o.declaration.0].name == *n);
                    if !declared && !prohibited.contains(n) {
                        all.push(u);
                    }
                }
                (all, set.wildcard)
            }
            (_, None) => (set.uses, set.wildcard),
        };
        let attributes = self.merge_uses(uses, "ct-props-correct.4")?;
        // The base's assertions, then the type's own (§3.4.2.3.3).
        if let TypeRef::Defined(b) = base
            && let TypeKind::Complex(b) = &self.schema.types[b.0].kind
        {
            let mut all = b.assertions.clone();
            all.append(&mut asserts);
            asserts = all;
        }
        // The data model's view of the content, for fn:deep-equal. Set
        // once: a type's content is final here.
        let _ = self.schema.types[id.0]
            .info
            .content
            .set(content_type.variety());
        if let TypeKind::Complex(ct) = &mut self.schema.types[id.0].kind {
            ct.assertions = asserts;
            ct.content = content_type;
            ct.attributes = attributes;
            ct.attribute_wildcard = wildcard;
            ct.open_content = open_content;
        }
        self.incomplete.remove(&id);
        Ok(())
    }

    /// The open content an `xs:openContent` or `xs:defaultOpenContent`
    /// gives: none for `mode="none"`.
    fn open_content(&mut self, node: &NodeHandle, ctx: &DocContext) -> R<Option<OpenContent>> {
        let interleave = match attr(node, "mode").map(|m| collapse(&m)).as_deref() {
            None | Some("interleave") => true,
            Some("suffix") => false,
            _ if content(node).any(|c| is_xs(&c, "any")) => {
                return Err(invalid(
                    "src-ct.6",
                    "open content with mode=\"none\" cannot have an xs:any",
                ));
            }
            _ => return Ok(None),
        };
        let Some(any) = content(node).find(|c| is_xs(c, "any")) else {
            return Err(invalid(
                "src-ct.6",
                "open content other than mode=\"none\" needs an xs:any",
            ));
        };
        let w = self.wildcard(&any, ctx, true)?;
        self.schema.wildcards.push(w);
        Ok(Some(OpenContent {
            interleave,
            wildcard: WildcardId(self.schema.wildcards.len() - 1),
        }))
    }

    /// The content type of a complex type with simple content
    /// (§3.4.2.2).
    fn simple_content_type(
        &mut self,
        base: TypeRef,
        derivation: Derivation,
        base_content: Option<&Content>,
        inline: Option<NodeHandle>,
        facets: &[NodeHandle],
        ctx: &DocContext,
    ) -> R<Content> {
        if derivation == Derivation::Extension {
            return match base_content {
                None => Ok(Content::Simple(base)),
                Some(Content::Simple(t)) => Ok(Content::Simple(*t)),
                Some(_) => Err(invalid(
                    "src-ct.2.1",
                    "xs:simpleContent can only extend a simple type or a type with simple content",
                )),
            };
        }
        let start = match (base_content, inline) {
            (Some(Content::Simple(t)), None) => *t,
            (Some(Content::Simple(t)), Some(n)) => {
                let s = self.simple_type(&n, ctx, None)?;
                if !self.schema.derives(s, *t, false) {
                    return Err(invalid(
                        "derivation-ok-restriction.5.2.1",
                        "the simple type of xs:simpleContent must be derived from the base's",
                    ));
                }
                s
            }
            (
                Some(Content::Elements {
                    particle,
                    mixed: true,
                }),
                Some(n),
            ) if emptiable(particle) => self.simple_type(&n, ctx, None)?,
            (Some(Content::Any), Some(n)) => self.simple_type(&n, ctx, None)?,
            (Some(Content::Elements { mixed: true, .. } | Content::Any), None) => {
                return Err(invalid(
                    "src-ct.2.2",
                    "restricting mixed content to simple content needs an inline xs:simpleType",
                ));
            }
            _ => {
                return Err(invalid(
                    "src-ct.2.1",
                    "xs:simpleContent can only restrict a type with simple content or mixed content that may be empty",
                ));
            }
        };
        // The content's simple type restricts `start` (§3.4.2.2), which no
        // user-defined type may do for these two.
        if matches!(
            start,
            TypeRef::AnySimpleType | TypeRef::Builtin(AtomicType::AnyAtomicType)
        ) {
            return Err(invalid(
                "st-props-correct.1",
                "simple content cannot restrict xs:anySimpleType or xs:anyAtomicType",
            ));
        }
        if facets.is_empty() {
            return Ok(Content::Simple(start));
        }
        let mut st = super::facets::restrict(&self.schema, start, facets, Vec::new())?;
        self.assertion_facets(&mut st, facets, ctx)?;
        let base = self.schema.annotation(start);
        Ok(Content::Simple(self.add_simple_type(None, base, st)?))
    }

    /// The content type of a complex type with complex content
    /// (§3.4.2.3).
    fn complex_content_type(
        &mut self,
        derivation: Derivation,
        base_content: Option<&Content>,
        particle: Option<(NodeHandle, Particle)>,
        mixed: bool,
    ) -> R<Content> {
        // No particle, an empty sequence or all group, an empty choice
        // that may occur zero times, or one that occurs zero times.
        let explicit_empty = match &particle {
            None => true,
            Some((n, p)) => {
                p.max == Some(0)
                    || (!is_xs(n, "group")
                        && match &p.term {
                            Term::Sequence(ps) | Term::All(ps) => ps.is_empty(),
                            Term::Choice(ps) => ps.is_empty() && p.min == 0,
                            _ => false,
                        })
            }
        };
        let effective = if explicit_empty {
            mixed.then(|| Particle {
                min: 1,
                max: Some(1),
                term: Term::Sequence(Vec::new()),
            })
        } else {
            particle.map(|(_, p)| p)
        };
        let explicit = match effective {
            None => Content::Empty,
            Some(particle) => Content::Elements { particle, mixed },
        };
        if derivation == Derivation::Restriction {
            return Ok(explicit);
        }
        let Some(base_content) = base_content else {
            return Ok(explicit);
        };
        let (base_particle, base_mixed) = match (base_content, &explicit) {
            (Content::Simple(_), _) => {
                return Err(invalid(
                    "cos-ct-extends.1.4",
                    "a type with simple content cannot be extended with xs:complexContent",
                ));
            }
            (b, Content::Empty) => return Ok(b.clone()),
            (Content::Empty, _) => return Ok(explicit),
            (Content::Any, _) => (self.any_type_particle(), true),
            (Content::Elements { particle, mixed }, _) => (particle.clone(), *mixed),
        };
        let Content::Elements { particle, mixed } = explicit else {
            return Ok(explicit);
        };
        if mixed != base_mixed {
            return Err(invalid(
                "cos-ct-extends.1.4.3.2.2.1",
                "a type and its extension must both have mixed content or both not",
            ));
        }
        let particle = match (base_particle.term, particle.term) {
            // An all group extended by an all group: one all group.
            (Term::All(mut bs), Term::All(ps)) => {
                if base_particle.min != particle.min {
                    return Err(invalid(
                        "cos-ct-extends.1.4.3",
                        "an all group extending an all group must have the same minOccurs",
                    ));
                }
                bs.extend(ps);
                Particle {
                    min: particle.min,
                    max: Some(1),
                    term: Term::All(bs),
                }
            }
            (Term::All(_), _) | (_, Term::All(_)) => {
                return Err(invalid(
                    "cos-all-limited.1.2",
                    "an all group can only be extended by an all group",
                ));
            }
            (bt, pt) => Particle {
                min: 1,
                max: Some(1),
                term: Term::Sequence(vec![
                    Particle {
                        term: bt,
                        ..base_particle
                    },
                    Particle {
                        term: pt,
                        ..particle
                    },
                ]),
            },
        };
        Ok(Content::Elements { particle, mixed })
    }

    /// The particle of `xs:anyType`'s content: any elements, validated
    /// laxly.
    fn any_type_particle(&mut self) -> Particle {
        let w = *self.any_type_wildcard.get_or_insert_with(|| {
            self.schema.wildcards.push(Wildcard {
                namespaces: Namespaces::Any,
                not_names: Vec::new(),
                not_defined: false,
                not_sibling: false,
                process: Process::Lax,
            });
            WildcardId(self.schema.wildcards.len() - 1)
        });
        Particle {
            min: 1,
            max: Some(1),
            term: Term::Sequence(vec![Particle {
                min: 0,
                max: None,
                term: Term::Any(w),
            }]),
        }
    }

    /// A simple type definition (`xs:simpleType`), named or anonymous.
    fn simple_type(
        &mut self,
        node: &NodeHandle,
        ctx: &DocContext,
        name: Option<&Name>,
    ) -> R<TypeRef> {
        let final_derivations = match attr(node, "final") {
            Some(v) => derivations(Some(&v)),
            None => ctx.final_default.clone(),
        };
        let Some(derivation) = content(node).next() else {
            return Err(invalid(
                "s4s-elt-must-match",
                "xs:simpleType needs xs:restriction, xs:list or xs:union",
            ));
        };
        let inline: Vec<NodeHandle> = content(&derivation)
            .filter(|c| is_xs(c, "simpleType"))
            .collect();
        let kind = local_name(&derivation);
        let (st, base) = match kind.as_str() {
            "restriction" => {
                let base = match (attr(&derivation, "base"), inline.as_slice()) {
                    (Some(b), []) => self.resolve_type(&derivation, &b)?,
                    (None, [t]) => self.simple_type(t, ctx, None)?,
                    _ => {
                        return Err(invalid(
                            "src-simple-type.2",
                            "xs:restriction needs either @base or an inline xs:simpleType",
                        ));
                    }
                };
                self.simple_base(base, "restriction")?;
                let facets: Vec<NodeHandle> = content(&derivation)
                    .filter(|c| !is_xs(c, "simpleType"))
                    .collect();
                let mut st =
                    super::facets::restrict(&self.schema, base, &facets, final_derivations)?;
                self.assertion_facets(&mut st, &facets, ctx)?;
                (st, self.schema.annotation(base))
            }
            "list" => {
                let item = match (attr(&derivation, "itemType"), inline.as_slice()) {
                    (Some(t), []) => self.resolve_type(&derivation, &t)?,
                    (None, [t]) => self.simple_type(t, ctx, None)?,
                    _ => {
                        return Err(invalid(
                            "src-simple-type.3",
                            "xs:list needs either @itemType or an inline xs:simpleType",
                        ));
                    }
                };
                self.simple_base(item, "list")?;
                if self.has_list(item) {
                    return Err(invalid(
                        "cos-st-restricts.2.1",
                        "the item type of a list must not be or contain a list type",
                    ));
                }
                let st = SimpleType {
                    variety: Variety::List(item),
                    facets: Box::new(Facets {
                        white_space: Some(WhiteSpace::Collapse),
                        ..Facets::default()
                    }),
                    fixed: vec!["whiteSpace"],
                    final_derivations,
                    value_type: None,
                    assertions: Vec::new(),
                };
                (st, TypeAnnotation::AnySimpleType)
            }
            "union" => {
                let mut members = Vec::new();
                if let Some(list) = attr(&derivation, "memberTypes") {
                    for m in list.split_ascii_whitespace() {
                        members.push(self.resolve_type(&derivation, m)?);
                    }
                }
                for t in &inline {
                    members.push(self.simple_type(t, ctx, None)?);
                }
                if members.is_empty() {
                    return Err(invalid(
                        "src-simple-type.4",
                        "xs:union needs @memberTypes or an inline xs:simpleType",
                    ));
                }
                for m in &members {
                    self.simple_base(*m, "union")?;
                }
                let st = SimpleType {
                    variety: Variety::Union(members),
                    facets: Box::default(),
                    fixed: Vec::new(),
                    final_derivations,
                    value_type: None,
                    assertions: Vec::new(),
                };
                (st, TypeAnnotation::AnySimpleType)
            }
            other => {
                return Err(invalid(
                    "s4s-elt-invalid-content",
                    format!("xs:{other} is not allowed in xs:simpleType"),
                ));
            }
        };
        self.add_simple_type(name, base, st)
    }

    /// Adds a simple type to the schema's table; an atomic one gets the
    /// number its values link to.
    fn add_simple_type(
        &mut self,
        name: Option<&Name>,
        base: TypeAnnotation,
        st: SimpleType,
    ) -> R<TypeRef> {
        let info = TypeInfo {
            name: name.map(to_qname),
            base,
            simple: true,
            content: std::sync::OnceLock::new(),
            registered: std::sync::OnceLock::new(),
            uses: std::sync::OnceLock::new(),
        };
        let id = self.schema.add_type(info, TypeKind::Simple(st));
        let def = &mut self.schema.types[id.0];
        if let (TypeKind::Simple(st), TypeAnnotation::Schema(t)) = (&mut def.kind, &def.annotation)
            && matches!(st.variety, Variety::Atomic(_))
        {
            // Listed while the type lives (security review finding L7).
            let registered = SchemaTypeId::register(t).map_err(|e| unsupported(e.to_string()))?;
            st.value_type = Some(registered.id());
            // New, so never set before.
            let _ = def.info.registered.set(registered);
        }
        if let Some(n) = name {
            self.schema
                .global_types
                .insert(n.clone(), TypeRef::Defined(id));
        }
        Ok(TypeRef::Defined(id))
    }

    /// Checks that `t` may be the base, item or member type of a
    /// user-defined simple type made by `derivation`.
    fn simple_base(&self, t: TypeRef, derivation: &'static str) -> R<()> {
        match t {
            TypeRef::AnyType => Err(invalid(
                "st-props-correct.1",
                "a simple type must be derived from a simple type",
            )),
            TypeRef::AnySimpleType | TypeRef::Builtin(AtomicType::AnyAtomicType) => Err(invalid(
                "st-props-correct.1",
                format!(
                    "a user-defined type cannot use {} in xs:{derivation}",
                    match t {
                        TypeRef::AnySimpleType => "xs:anySimpleType",
                        _ => "xs:anyAtomicType",
                    }
                ),
            )),
            TypeRef::Builtin(_) => Ok(()),
            TypeRef::Defined(id) => match &self.schema.types[id.0].kind {
                TypeKind::Complex(_) => Err(invalid(
                    "st-props-correct.1",
                    "a simple type must be derived from a simple type",
                )),
                TypeKind::Simple(st) if st.final_derivations.contains(&derivation) => Err(invalid(
                    "st-props-correct.3",
                    format!("the type's @final forbids derivation by {derivation}"),
                )),
                TypeKind::Simple(_) => Ok(()),
            },
        }
    }

    /// Whether `t` is a list type or a union with a list among its members.
    fn has_list(&self, t: TypeRef) -> bool {
        let TypeRef::Defined(id) = t else {
            return false;
        };
        match &self.schema.types[id.0].kind {
            TypeKind::Simple(st) => match &st.variety {
                Variety::List(_) => true,
                Variety::Union(members) => members.iter().any(|m| self.has_list(*m)),
                Variety::Atomic(_) => false,
            },
            TypeKind::Complex(_) => false,
        }
    }

    fn is_simple(&self, t: TypeRef) -> bool {
        match t {
            TypeRef::AnyType => false,
            TypeRef::AnySimpleType | TypeRef::Builtin(_) => true,
            TypeRef::Defined(id) => matches!(self.schema.types[id.0].kind, TypeKind::Simple(_)),
        }
    }

    /// A model group (`xs:sequence`, `xs:choice`, `xs:all`) as a particle.
    fn group(&mut self, node: &NodeHandle, ctx: &DocContext) -> R<Particle> {
        let (min, max) = occurs(node)?;
        let mut particles = Vec::new();
        for c in content(node) {
            let k = local_name(&c);
            let p = match k.as_str() {
                "element" => self.local_element(&c, ctx)?,
                "sequence" | "choice" if !is_xs(node, "all") => self.group(&c, ctx)?,
                "group" => {
                    let p = self.group_ref(&c)?;
                    match (&p.term, is_xs(node, "all")) {
                        // An all group in an all group adds its particles.
                        (Term::All(ps), true) if p.min == 1 && p.max == Some(1) => {
                            particles.extend(ps.iter().cloned());
                            continue;
                        }
                        (_, true) => {
                            return Err(invalid(
                                "cos-all-limited.2",
                                "a group in xs:all must be an all group occurring once",
                            ));
                        }
                        (Term::All(_), false) => {
                            return Err(invalid(
                                "cos-all-limited.1.2",
                                "an all group must be a whole content model",
                            ));
                        }
                        _ => p,
                    }
                }
                "any" => {
                    let (min, max) = occurs(&c)?;
                    let w = self.wildcard(&c, ctx, true)?;
                    self.schema.wildcards.push(w);
                    Particle {
                        min,
                        max,
                        term: Term::Any(WildcardId(self.schema.wildcards.len() - 1)),
                    }
                }
                _ => {
                    return Err(invalid(
                        "s4s-elt-invalid",
                        format!("xs:{k} is not allowed in xs:{}", local_name(node)),
                    ));
                }
            };
            // A particle that cannot occur is no particle at all
            // (§3.9.2).
            if p.max != Some(0) {
                particles.push(p);
            }
        }
        let term = match local_name(node).as_str() {
            "sequence" => Term::Sequence(particles),
            "choice" => Term::Choice(particles),
            _ => Term::All(particles),
        };
        Ok(Particle { min, max, term })
    }

    /// A reference to a named model group (`xs:group ref`), as a particle
    /// with the reference's occurrence range.
    fn group_ref(&mut self, node: &NodeHandle) -> R<Particle> {
        let (min, max) = occurs(node)?;
        let Some(r) = attr(node, "ref") else {
            return Err(invalid(
                "s4s-att-must-appear",
                "a local xs:group needs @ref",
            ));
        };
        let name = self.qname(node, &r)?;
        let group = self.named_group(&name)?;
        if matches!(group.term, Term::All(_)) && (min > 1 || max != Some(1)) {
            return Err(invalid(
                "cos-all-limited.1.2",
                "a reference to an all group must occur at most once",
            ));
        }
        Ok(Particle {
            min,
            max,
            term: group.term,
        })
    }

    /// A named model group, built once: its sequence, choice or all group.
    fn named_group(&mut self, name: &Name) -> R<Particle> {
        if let Some(p) = self.built_groups.get(name) {
            return Ok(p.clone());
        }
        let Some((node, ctx)) = self.groups.get(name).cloned() else {
            return Err(self.missing(
                name,
                format!("no model group named {} is defined", display(name)),
            ));
        };
        if !self.building_groups.insert(name.clone()) {
            return Err(invalid(
                "mg-props-correct.2",
                format!("the model group {} contains itself", display(name)),
            ));
        }
        let Some(compositor) = content(&node).next() else {
            return Err(invalid(
                "s4s-elt-must-match",
                "xs:group needs xs:sequence, xs:choice or xs:all",
            ));
        };
        let p = self.group(&compositor, &ctx)?;
        self.building_groups.remove(name);
        self.built_groups.insert(name.clone(), p.clone());
        Ok(p)
    }

    /// The attribute uses a reference to an attribute group
    /// (`xs:attributeGroup ref`) brings in.
    fn attribute_group_ref(&mut self, node: &NodeHandle) -> R<AttributeSet> {
        let Some(r) = attr(node, "ref") else {
            return Err(invalid(
                "s4s-att-must-appear",
                "a local xs:attributeGroup needs @ref",
            ));
        };
        let name = self.qname(node, &r)?;
        self.named_attribute_group(&name)
    }

    /// A named attribute group's attribute uses, built once: its own and
    /// those of the groups it refers to, at any depth. A group may refer to
    /// itself, directly or not; XSD 1.1 takes the union (§3.6.2.2).
    fn named_attribute_group(&mut self, name: &Name) -> R<AttributeSet> {
        if let Some(set) = self.built_attribute_groups.get(name) {
            return Ok(set.clone());
        }
        // The groups reachable from this one, in document order of
        // reference.
        let mut order: Vec<Name> = Vec::new();
        let mut stack = vec![name.clone()];
        while let Some(n) = stack.pop() {
            if order.contains(&n) {
                continue;
            }
            let Some((node, _)) = self.attribute_groups.get(&n).cloned() else {
                return Err(self.missing(
                    &n,
                    format!("no attribute group named {} is defined", display(&n)),
                ));
            };
            order.push(n);
            let mut refs = Vec::new();
            for c in content(&node).filter(|c| is_xs(c, "attributeGroup")) {
                let Some(r) = attr(&c, "ref") else {
                    return Err(invalid(
                        "s4s-att-must-appear",
                        "a local xs:attributeGroup needs @ref",
                    ));
                };
                refs.push(self.qname(&c, &r)?);
            }
            stack.extend(refs.into_iter().rev());
        }
        let mut set = AttributeSet::default();
        for n in &order {
            set.add(self.own_attribute_uses(n)?);
        }
        set.uses = self.merge_uses(set.uses, "ag-props-correct.2")?;
        self.built_attribute_groups
            .insert(name.clone(), set.clone());
        Ok(set)
    }

    /// The attribute uses an attribute group declares itself, built once.
    fn own_attribute_uses(&mut self, name: &Name) -> R<AttributeSet> {
        if let Some(set) = self.own_attribute_uses.get(name) {
            return Ok(set.clone());
        }
        let (node, ctx) = self.attribute_groups[name].clone();
        let mut set = AttributeSet::default();
        for c in content(&node) {
            let k = local_name(&c);
            match k.as_str() {
                "attribute" => {
                    // A prohibited use in an attribute group has no effect.
                    if let AttributeItem::Use(u) = self.attribute_use(&c, &ctx)? {
                        set.uses.push(u);
                    }
                }
                "attributeGroup" => {}
                "anyAttribute" => set.wildcard = Some(self.wildcard(&c, &ctx, false)?),
                _ => {
                    return Err(invalid(
                        "s4s-elt-invalid-content",
                        format!("xs:{k} is not allowed in xs:attributeGroup"),
                    ));
                }
            }
        }
        self.own_attribute_uses.insert(name.clone(), set.clone());
        Ok(set)
    }

    /// A wildcard (`xs:any` when `element`, else `xs:anyAttribute`).
    fn wildcard(&self, node: &NodeHandle, ctx: &DocContext, element: bool) -> R<Wildcard> {
        let what = if element { "xs:any" } else { "xs:anyAttribute" };
        let bad = |a: &str, v: &str| {
            invalid(
                "s4s-att-invalid-value",
                format!("'{v}' is not a valid @{a} on {what}"),
            )
        };
        let token = |t: &str| -> Arc<str> {
            match t {
                "##targetNamespace" => Arc::clone(&ctx.target),
                "##local" => Arc::from(""),
                other => Arc::from(other),
            }
        };
        let list = |a: &str, v: &str| -> R<Vec<Arc<str>>> {
            let mut out: Vec<Arc<str>> = Vec::new();
            for t in v.split_ascii_whitespace() {
                if matches!(t, "##any" | "##other")
                    || (t.starts_with("##") && token(t) == Arc::from(t))
                {
                    return Err(bad(a, v));
                }
                let n = token(t);
                if !out.contains(&n) {
                    out.push(n);
                }
            }
            Ok(out)
        };
        let namespaces = match (attr(node, "namespace"), attr(node, "notNamespace")) {
            (Some(_), Some(_)) => {
                return Err(invalid(
                    "src-wildcard.1",
                    format!("{what} has both @namespace and @notNamespace"),
                ));
            }
            (None, None) => Namespaces::Any,
            (Some(v), None) => match collapse(&v).as_str() {
                "##any" => Namespaces::Any,
                "##other" => {
                    let mut not = vec![Arc::from("")];
                    if !ctx.target.is_empty() {
                        not.push(Arc::clone(&ctx.target));
                    }
                    Namespaces::Not(not)
                }
                v => Namespaces::Only(list("namespace", v)?),
            },
            (None, Some(v)) => {
                let l = list("notNamespace", &v)?;
                if l.is_empty() {
                    return Err(bad("notNamespace", &v));
                }
                Namespaces::Not(l)
            }
        };
        let mut wildcard = Wildcard {
            namespaces,
            not_names: Vec::new(),
            not_defined: false,
            not_sibling: false,
            process: Process::Strict,
        };
        if let Some(v) = attr(node, "notQName") {
            for t in v.split_ascii_whitespace() {
                match t {
                    "##defined" => wildcard.not_defined = true,
                    "##definedSibling" if element => wildcard.not_sibling = true,
                    _ if t.starts_with("##") => return Err(bad("notQName", &v)),
                    _ => {
                        let mut n = qname(node, t)?;
                        if n.0.is_empty()
                            && self
                                .docs
                                .get(&node.tree().tree_id())
                                .is_some_and(|d| d.chameleon)
                        {
                            n.0 = Arc::clone(&ctx.target);
                        }
                        if !wildcard.namespaces.allows(&n.0) {
                            return Err(invalid(
                                "wc-props-correct.4",
                                format!(
                                    "'{t}' in @notQName is in a namespace {what} does not allow"
                                ),
                            ));
                        }
                        wildcard.not_names.push(n);
                    }
                }
            }
        }
        wildcard.process = match attr(node, "processContents")
            .map(|v| collapse(&v))
            .as_deref()
        {
            None | Some("strict") => Process::Strict,
            Some("lax") => Process::Lax,
            Some("skip") => Process::Skip,
            Some(v) => return Err(bad("processContents", v)),
        };
        Ok(wildcard)
    }

    /// The union of attribute uses: one use of a declaration that several
    /// groups bring in, required if any of them is; two declarations with
    /// one name break `constraint`.
    fn merge_uses(
        &self,
        uses: Vec<AttributeUse>,
        constraint: &'static str,
    ) -> R<Vec<AttributeUse>> {
        let mut merged: Vec<AttributeUse> = Vec::with_capacity(uses.len());
        for u in uses {
            if let Some(m) = merged.iter_mut().find(|m| m.declaration == u.declaration) {
                m.required |= u.required;
                continue;
            }
            let name = &self.schema.attributes[u.declaration.0].name;
            if merged
                .iter()
                .any(|m| self.schema.attributes[m.declaration.0].name == *name)
            {
                return Err(invalid(
                    constraint,
                    format!("two attributes named {} in one type", display(name)),
                ));
            }
            merged.push(u);
        }
        Ok(merged)
    }

    fn local_element(&mut self, node: &NodeHandle, ctx: &DocContext) -> R<Particle> {
        let (min, max) = occurs(node)?;
        if let Some(r) = attr(node, "ref") {
            if attr(node, "name").is_some() || attr(node, "type").is_some() {
                return Err(invalid(
                    "src-element.2.1",
                    "an element reference also has @name or @type",
                ));
            }
            let name = self.qname(node, &r)?;
            let id = self
                .schema
                .global_elements
                .get(&name)
                .copied()
                .ok_or_else(|| {
                    self.missing(
                        &name,
                        format!("no element named {} is declared", display(&name)),
                    )
                })?;
            return Ok(Particle {
                min,
                max,
                term: Term::Element(id),
            });
        }
        check_supported_attributes(node)?;
        let Some(local) = attr(node, "name") else {
            return Err(invalid(
                "src-element.2.1",
                "a local element needs @name or @ref",
            ));
        };
        let qualified = match attr(node, "form").map(|v| collapse(&v)).as_deref() {
            None => ctx.elements_qualified,
            Some("qualified") => true,
            Some("unqualified") => false,
            Some(v) => {
                return Err(invalid(
                    "s4s-att-invalid",
                    format!("'{v}' is not a valid @form"),
                ));
            }
        };
        let ns = if qualified {
            Arc::clone(&ctx.target)
        } else {
            Arc::from("")
        };
        let nillable = boolean(node, "nillable")?;
        let in_group = !self.building_groups.is_empty();
        let (type_def, alternatives) = if in_group {
            (TypeRef::AnyType, Vec::new())
        } else {
            (self.element_type(node, ctx)?, self.type_table(node, ctx)?)
        };
        let id = ElementId(self.schema.elements.len());
        self.schema.elements.push(ElementDecl {
            name: (ns, Arc::from(collapse(&local).as_str())),
            type_def,
            nillable,
            value: None,
            block: block_set(node, ctx),
            identity_constraints: Vec::new(),
            is_abstract: false,
            final_derivations: Vec::new(),
            heads: Vec::new(),
            alternatives,
        });
        self.identity_constraints(node, ctx, id)?;
        if in_group {
            self.local_elements.push((node.clone(), ctx.clone(), id));
        } else {
            self.element_value_when_complete(node, id)?;
        }
        Ok(Particle {
            min,
            max,
            term: Term::Element(id),
        })
    }

    fn global_attribute(&mut self, name: &Name) -> R<AttributeId> {
        if let Some(id) = self.schema.global_attributes.get(name) {
            return Ok(*id);
        }
        let (node, ctx) = self.attributes[name].clone();
        check_supported_attributes(&node)?;
        let type_def = self.attribute_type(&node, &ctx)?;
        let value = self.attribute_value(&node, type_def)?;
        let id = AttributeId(self.schema.attributes.len());
        self.schema.attributes.push(AttributeDecl {
            name: name.clone(),
            type_def,
            value,
            inheritable: boolean(&node, "inheritable")?,
        });
        self.schema.global_attributes.insert(name.clone(), id);
        Ok(id)
    }

    fn attribute_type(&mut self, node: &NodeHandle, ctx: &DocContext) -> R<TypeRef> {
        let inline: Vec<NodeHandle> = content(node).collect();
        let t = match (attr(node, "type"), inline.as_slice()) {
            (Some(_), [_, ..]) => {
                return Err(invalid(
                    "src-attribute.4",
                    "an attribute declaration has both @type and an inline type",
                ));
            }
            (Some(t), []) => self.resolve_type(node, &t)?,
            (None, [t]) if is_xs(t, "simpleType") => self.simple_type(t, ctx, None)?,
            (None, [t, ..]) => {
                return Err(invalid(
                    "s4s-elt-invalid-content",
                    format!("xs:{} is not allowed in xs:attribute", local_name(t)),
                ));
            }
            (None, []) => TypeRef::AnySimpleType,
        };
        if !self.is_simple(t) {
            return Err(invalid(
                "src-resolve",
                "an attribute's type must be a simple type",
            ));
        }
        Ok(t)
    }

    /// A local attribute declaration or reference, or the name of a
    /// prohibited one.
    fn attribute_use(&mut self, node: &NodeHandle, ctx: &DocContext) -> R<AttributeItem> {
        check_supported_attributes(node)?;
        // A default needs an optional attribute; a prohibited one can have
        // neither a default nor (in XSD 1.1) a fixed value.
        let use_ = attr(node, "use").map(|v| collapse(&v));
        match (use_.as_deref(), value_attribute(node, "src-attribute.1")?) {
            (Some("prohibited"), Some(_)) | (Some("required"), Some((false, _))) => {
                return Err(invalid(
                    "src-attribute.2",
                    "a default needs use=\"optional\", and a prohibited attribute takes no value",
                ));
            }
            _ => {}
        }
        let required = match use_.as_deref() {
            None | Some("optional") => false,
            Some("required") => true,
            Some("prohibited") => {
                return Ok(AttributeItem::Prohibited(self.attribute_name(node, ctx)?));
            }
            Some(v) => {
                return Err(invalid(
                    "s4s-att-invalid",
                    format!("'{v}' is not a valid @use"),
                ));
            }
        };
        let declaration = if let Some(r) = attr(node, "ref") {
            let name = self.qname(node, &r)?;
            if !self.attributes.contains_key(&name)
                && !self.schema.global_attributes.contains_key(&name)
            {
                return Err(self.missing(
                    &name,
                    format!("no attribute named {} is declared", display(&name)),
                ));
            }
            self.global_attribute(&name)?
        } else {
            let Some(local) = attr(node, "name") else {
                return Err(invalid(
                    "src-attribute.3.1",
                    "a local attribute needs @name or @ref",
                ));
            };
            let qualified = match attr(node, "form").map(|v| collapse(&v)).as_deref() {
                None => ctx.attributes_qualified,
                Some("qualified") => true,
                Some("unqualified") => false,
                Some(v) => {
                    return Err(invalid(
                        "s4s-att-invalid",
                        format!("'{v}' is not a valid @form"),
                    ));
                }
            };
            let ns = if qualified {
                Arc::clone(&ctx.target)
            } else {
                Arc::from("")
            };
            if collapse(&local) == "xmlns" {
                return Err(invalid("no-xmlns", "an attribute cannot be named xmlns"));
            }
            if &*ns == XSI_NAMESPACE {
                return Err(invalid(
                    "no-xsi",
                    "an attribute cannot be declared in the xsi namespace",
                ));
            }
            let type_def = self.attribute_type(node, ctx)?;
            self.schema.attributes.push(AttributeDecl {
                name: (ns, Arc::from(collapse(&local).as_str())),
                type_def,
                value: None,
                inheritable: false,
            });
            AttributeId(self.schema.attributes.len() - 1)
        };
        let decl = &self.schema.attributes[declaration.0];
        let own = self.attribute_value(node, decl.type_def)?;
        // A reference cannot change the declaration's fixed value.
        if let (Some(d), Some(u)) = (&decl.value, &own)
            && d.fixed
            && !(u.fixed && same_values(&d.values, &u.values))
        {
            return Err(invalid(
                "au-props-correct.2",
                "a reference to an attribute with a fixed value must keep that value",
            ));
        }
        let value = own.or_else(|| decl.value.clone());
        let inheritable = if attr(node, "inheritable").is_some() {
            boolean(node, "inheritable")?
        } else {
            decl.inheritable
        };
        Ok(AttributeItem::Use(AttributeUse {
            required,
            declaration,
            value,
            inheritable,
        }))
    }

    /// The name of a prohibited attribute use: the name it refers to or
    /// declares.
    fn attribute_name(&self, node: &NodeHandle, ctx: &DocContext) -> R<Name> {
        if let Some(r) = attr(node, "ref") {
            return self.qname(node, &r);
        }
        let Some(local) = attr(node, "name") else {
            return Err(invalid(
                "src-attribute.3.1",
                "a local attribute needs @name or @ref",
            ));
        };
        let qualified = match attr(node, "form").map(|v| collapse(&v)).as_deref() {
            None => ctx.attributes_qualified,
            Some(f) => f == "qualified",
        };
        let ns = if qualified {
            Arc::clone(&ctx.target)
        } else {
            Arc::from("")
        };
        Ok((ns, Arc::from(collapse(&local).as_str())))
    }

    /// Checks that a complex type derived by restriction allows only what
    /// its base allows (`derivation-ok-restriction`, §3.4.6.3). A
    /// restriction of `xs:anyType` always does.
    fn check_restriction(&self, id: TypeId) -> R<()> {
        let s = &self.schema;
        let TypeKind::Complex(r) = &s.types[id.0].kind else {
            return Ok(());
        };
        if r.derivation != Derivation::Restriction {
            return Ok(());
        }
        let TypeRef::Defined(b) = r.base else {
            return Ok(());
        };
        let TypeKind::Complex(b) = &s.types[b.0].kind else {
            return Ok(());
        };
        let name_of = |u: &AttributeUse| &s.attributes[u.declaration.0].name;
        for u in &r.attributes {
            let n = name_of(u);
            match b.attributes.iter().find(|bu| name_of(bu) == n) {
                Some(bu) => {
                    if bu.required && !u.required {
                        return Err(invalid(
                            "derivation-ok-restriction.2.1.1",
                            format!("{} is required in the base type", display(n)),
                        ));
                    }
                    let (rt, bt) = (
                        s.attributes[u.declaration.0].type_def,
                        s.attributes[bu.declaration.0].type_def,
                    );
                    if !s.derives(rt, bt, false) {
                        return Err(invalid(
                            "derivation-ok-restriction.2.1.2",
                            format!(
                                "the type of {} is not derived from its type in the base type",
                                display(n)
                            ),
                        ));
                    }
                    if bu.inheritable != u.inheritable {
                        return Err(invalid(
                            "derivation-ok-restriction.2.1.4",
                            format!(
                                "{} must be inheritable exactly when it is in the base type",
                                display(n)
                            ),
                        ));
                    }
                    if let Some(bv) = &bu.value
                        && bv.fixed
                        && !u
                            .value
                            .as_ref()
                            .is_some_and(|v| v.fixed && same_values(&v.values, &bv.values))
                    {
                        return Err(invalid(
                            "derivation-ok-restriction.2.1.3",
                            format!("{} must keep the base type's fixed value", display(n)),
                        ));
                    }
                }
                None => {
                    if !b
                        .attribute_wildcard
                        .as_ref()
                        .is_some_and(|w| s.wildcard_allows(w, n, false))
                    {
                        return Err(invalid(
                            "derivation-ok-restriction.2.2",
                            format!("the base type does not allow {}", display(n)),
                        ));
                    }
                }
            }
        }
        for bu in b.attributes.iter().filter(|u| u.required) {
            if !r
                .attributes
                .iter()
                .any(|u| u.required && name_of(u) == name_of(bu))
            {
                return Err(invalid(
                    "derivation-ok-restriction.3",
                    format!(
                        "{} is required in the base type, so it must be in the restriction",
                        display(name_of(bu))
                    ),
                ));
            }
        }
        if let Some(w) = &r.attribute_wildcard {
            let Some(bw) = &b.attribute_wildcard else {
                return Err(invalid(
                    "derivation-ok-restriction.4.1",
                    "the restriction has an attribute wildcard and its base type has none",
                ));
            };
            if !w.subset_of(bw) {
                return Err(invalid(
                    "derivation-ok-restriction.4.2",
                    "the attribute wildcard allows names the base type's does not",
                ));
            }
            if !w.as_strict_as(bw) {
                return Err(invalid(
                    "derivation-ok-restriction.4.3",
                    "the attribute wildcard's processContents is weaker than the base type's",
                ));
            }
        }
        // Open content is checked with the content models below: every
        // sequence of children the restriction allows, through its model
        // or its open content, the base must allow too (§3.4.6.4).
        let content = |m: &str| invalid("derivation-ok-restriction.5", m.to_owned());
        match (&r.content, &b.content) {
            (_, Content::Any) => Ok(()),
            (Content::Simple(rt), Content::Simple(bt)) => {
                if s.derives(*rt, *bt, false) {
                    Ok(())
                } else {
                    Err(invalid(
                        "derivation-ok-restriction.5.2.1",
                        "the simple content is not derived from the base type's",
                    ))
                }
            }
            (Content::Simple(_), Content::Elements { particle, mixed }) => {
                if *mixed && emptiable(particle) {
                    Ok(())
                } else {
                    Err(content(
                        "simple content can only restrict mixed content that may be empty",
                    ))
                }
            }
            (Content::Empty, Content::Empty) => Ok(()),
            (Content::Empty, Content::Elements { particle, .. }) => {
                if emptiable(particle) {
                    Ok(())
                } else {
                    Err(content(
                        "empty content cannot restrict content that may not be empty",
                    ))
                }
            }
            (
                Content::Elements {
                    particle: rp,
                    mixed: rm,
                },
                Content::Elements {
                    particle: bp,
                    mixed: bm,
                },
            ) => {
                if *rm && !*bm {
                    return Err(invalid(
                        "derivation-ok-restriction.5.4.1.2",
                        "mixed content cannot restrict element-only content",
                    ));
                }
                match super::content::restricts_open(s, rp, r.open_content, bp, b.open_content) {
                    Restricts::Yes => Ok(()),
                    Restricts::No(m) => Err(invalid("derivation-ok-restriction.5.4.2", m)),
                    Restricts::Unchecked => Err(unsupported(
                        "checking that this content model restricts its base type's is not supported yet",
                    )),
                }
            }
            (r, b) => Err(content(&format!(
                "{} content cannot restrict {} content",
                content_kind(r),
                content_kind(b)
            ))),
        }
    }

    /// The `@default` or `@fixed` of an attribute declaration or use,
    /// checked against its type (`a-props-correct.2`).
    fn attribute_value(&self, node: &NodeHandle, t: TypeRef) -> R<Option<ValueConstraint>> {
        let Some((fixed, text)) = value_attribute(node, "src-attribute.1")? else {
            return Ok(None);
        };
        let scope = Scope::of(node);
        match super::simple::normalized_value(&self.schema, t, &text, &scope) {
            Ok((lexical, values)) => Ok(Some(ValueConstraint {
                fixed,
                lexical,
                values,
            })),
            Err((_, m)) => Err(invalid(
                "a-props-correct.2",
                format!(
                    "the attribute's {} value '{text}' is not valid: {m}",
                    which(fixed)
                ),
            )),
        }
    }

    /// Reads the identity constraints of an element declaration.
    fn identity_constraints(
        &mut self,
        node: &NodeHandle,
        ctx: &DocContext,
        element: ElementId,
    ) -> R<()> {
        for c in content(node) {
            let category = local_name(&c);
            let category: &'static str = match category.as_str() {
                "unique" => "unique",
                "key" => "key",
                "keyref" => "keyref",
                _ => continue,
            };
            if let Some(r) = attr(&c, "ref") {
                if attr(&c, "name").is_some()
                    || attr(&c, "refer").is_some()
                    || content(&c).next().is_some()
                {
                    return Err(invalid(
                        "src-identity-constraint.1",
                        format!("a reference xs:{category} has neither @name nor content"),
                    ));
                }
                let name = self.qname(&c, &r)?;
                self.constraint_refs
                    .push((c.clone(), element, category, name));
                continue;
            }
            let Some(local) = attr(&c, "name") else {
                return Err(invalid(
                    "s4s-att-must-appear",
                    format!("xs:{category} needs @name or @ref"),
                ));
            };
            let name: Name = (
                Arc::clone(&ctx.target),
                Arc::from(collapse(&local).as_str()),
            );
            let parts: Vec<NodeHandle> = content(&c).collect();
            let Some((selector, fields)) = parts.split_first() else {
                return Err(invalid(
                    "s4s-elt-must-match",
                    format!("xs:{category} needs xs:selector and xs:field"),
                ));
            };
            if !is_xs(selector, "selector")
                || fields.is_empty()
                || !fields.iter().all(|f| is_xs(f, "field"))
            {
                return Err(invalid(
                    "s4s-elt-must-match",
                    format!("xs:{category} needs one xs:selector, then xs:field"),
                ));
            }
            let selector = self.xpath(selector, ctx, false)?;
            let mut paths = Vec::new();
            for f in fields {
                paths.push(self.xpath(f, ctx, true)?);
            }
            let id = ConstraintId(self.schema.identity_constraints.len());
            self.schema.identity_constraints.push(IdentityConstraint {
                name: name.clone(),
                category: match category {
                    "unique" => Category::Unique,
                    "key" => Category::Key,
                    _ => Category::KeyRef(id),
                },
                selector,
                fields: paths,
            });
            if self.constraints.insert(name.clone(), id).is_some() {
                return Err(invalid(
                    "sch-props-correct.2",
                    format!("two identity constraints are named {}", display(&name)),
                ));
            }
            if category == "keyref" {
                let Some(r) = attr(&c, "refer") else {
                    return Err(invalid("s4s-att-must-appear", "xs:keyref needs @refer"));
                };
                let refer = self.qname(&c, &r)?;
                self.refers.push((c.clone(), id, refer));
            }
            self.schema.elements[element.0]
                .identity_constraints
                .push(id);
        }
        Ok(())
    }

    /// The `@xpath` of an `xs:selector` or `xs:field`, in the subset of
    /// XPath identity constraints use.
    fn xpath(&self, node: &NodeHandle, ctx: &DocContext, field: bool) -> R<super::identity::Paths> {
        let (what, constraint) = if field {
            ("xs:field", "c-fields-xpaths")
        } else {
            ("xs:selector", "c-selector-xpath")
        };
        let Some(text) = attr(node, "xpath") else {
            return Err(invalid(
                "s4s-att-must-appear",
                format!("{what} needs @xpath"),
            ));
        };
        let namespaces = node.tree().in_scope_namespaces(node.key());
        let in_scope = |p: &str| {
            namespaces
                .iter()
                .find(|(q, _)| &**q == p)
                .map(|(_, u)| Arc::clone(u))
        };
        let default = match attr(node, "xpathDefaultNamespace")
            .or_else(|| ctx.xpath_default.clone())
            .map(|v| collapse(&v))
            .as_deref()
        {
            None | Some("##local") => Arc::from(""),
            Some("##targetNamespace") => Arc::clone(&ctx.target),
            Some("##defaultNamespace") => in_scope("").unwrap_or_else(|| Arc::from("")),
            Some(uri) => Arc::from(uri),
        };
        let resolve = |p: &str| {
            if p.is_empty() {
                Some(Arc::clone(&default))
            } else {
                in_scope(p)
            }
        };
        super::identity::parse(&text, field, &resolve).map_err(|m| {
            invalid(
                constraint,
                format!("'{}' is not a valid {what} expression: {m}", text.trim()),
            )
        })
    }

    /// An element declaration's type table (§3.12.2): its
    /// `xs:alternative` children, each with a test (all but a last
    /// default) and a type, by `@type` or inline.
    fn type_table(&mut self, node: &NodeHandle, ctx: &DocContext) -> R<Vec<TypeAlternative>> {
        let alternatives: Vec<NodeHandle> =
            content(node).filter(|c| is_xs(c, "alternative")).collect();
        let mut table = Vec::new();
        for (i, a) in alternatives.iter().enumerate() {
            let inline: Vec<NodeHandle> = content(a)
                .filter(|c| is_xs(c, "complexType") || is_xs(c, "simpleType"))
                .collect();
            let type_def = match (attr(a, "type"), inline.as_slice()) {
                (Some(t), []) => self.resolve_type(a, &t)?,
                (None, [t]) if is_xs(t, "complexType") => self.complex_type(t, ctx)?,
                (None, [t]) => self.simple_type(t, ctx, None)?,
                _ => {
                    return Err(invalid(
                        "src-type-alternative.1",
                        "xs:alternative needs either @type or one inline type",
                    ));
                }
            };
            let test = match attr(a, "test") {
                Some(test) => Some(self.compile_xpath(a, &test, ctx, Vec::new())?),
                None if i + 1 == alternatives.len() => None,
                None => {
                    return Err(invalid(
                        "s4s-elt-invalid-content",
                        "only the last xs:alternative may leave out @test",
                    ));
                }
            };
            table.push(TypeAlternative { test, type_def });
        }
        Ok(table)
    }

    /// `xs:NOTATION` may only be used through a type derived from it with
    /// an enumeration (Part 2, §3.3.19, enumeration-required-notation):
    /// checked for the types of elements, attributes and simple content.
    fn check_notation_types(&self) -> R<()> {
        fn bare(s: &Schema, t: TypeRef) -> bool {
            match t {
                TypeRef::Builtin(AtomicType::Notation) => true,
                TypeRef::Defined(id) => match &s.type_def(id).kind {
                    TypeKind::Simple(st) => match &st.variety {
                        Variety::Atomic(AtomicType::Notation) => st.facets.enumeration.is_none(),
                        Variety::Atomic(_) => false,
                        Variety::List(item) => bare(s, *item),
                        Variety::Union(members) => members.iter().any(|m| bare(s, *m)),
                    },
                    TypeKind::Complex(ct) => match ct.content {
                        Content::Simple(t) => bare(s, t),
                        _ => false,
                    },
                },
                _ => false,
            }
        }
        let s = &self.schema;
        let used = s
            .elements
            .iter()
            .map(|e| e.type_def)
            .chain(s.attributes.iter().map(|a| a.type_def));
        for t in used {
            if bare(s, t) {
                return Err(invalid(
                    "enumeration-required-notation",
                    "xs:NOTATION can only be used through a type derived from it by enumeration",
                ));
            }
        }
        Ok(())
    }

    /// Each type alternative's type must be `xs:error` or derived from its
    /// element's declared type (e-props-correct.7).
    fn check_type_tables(&self) -> R<()> {
        let error = self.schema.type_named(XS_NAMESPACE, "error");
        for e in &self.schema.elements {
            for a in &e.alternatives {
                if Some(a.type_def) != error && !self.schema.derives(a.type_def, e.type_def, true) {
                    return Err(invalid(
                        "e-props-correct.7",
                        format!(
                            "a type alternative of {} is not derived from its declared type",
                            display(&e.name)
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Adds the assertion facets among `facets` to `st`.
    fn assertion_facets(
        &self,
        st: &mut SimpleType,
        facets: &[NodeHandle],
        ctx: &DocContext,
    ) -> R<()> {
        for f in facets.iter().filter(|f| is_xs(f, "assertion")) {
            st.assertions.push(self.assertion(f, ctx)?);
        }
        Ok(())
    }

    /// Compiles an `xs:assert` or `xs:assertion` (§3.13.2): its `test` in
    /// the static context of its schema document, with `$value` declared.
    fn assertion(&self, node: &NodeHandle, ctx: &DocContext) -> R<Assertion> {
        let Some(test) = attr(node, "test") else {
            return Err(invalid(
                "s4s-att-must-appear",
                format!("xs:{} needs @test", local_name(node)),
            ));
        };
        self.compile_xpath(node, &test, ctx, vec![QName::local("value")])
    }

    /// Compiles the XPath `test` of `node` (an assertion or a type
    /// alternative) with the caller's XPath implementation.
    fn compile_xpath(
        &self,
        node: &NodeHandle,
        test: &str,
        ctx: &DocContext,
        variables: Vec<QName>,
    ) -> R<Assertion> {
        let what = format!("xs:{}", local_name(node));
        let Some(xpath) = &self.xpath else {
            return Err(unsupported(format!(
                "{what} needs an XPath implementation (load_with_xpath)"
            )));
        };
        let context = Arc::new(self.xpath_context(node, ctx, variables));
        let compiled = xpath
            .compile(test, XPathLanguage::Xsd11, &context)
            .map_err(|e| match e.code.as_str() {
                // Names of the schema's own types are not in the static
                // context yet.
                "XPST0051" => unsupported(format!(
                    "{what} names a type of the schema, which is not supported yet"
                )),
                _ => invalid(
                    if what == "xs:alternative" {
                        "src-type-alternative"
                    } else {
                        "as-props-correct"
                    },
                    format!("'{}' is not a valid XPath expression: {e}", test.trim()),
                ),
            })?;
        Ok(Assertion {
            test: test.into(),
            context,
            compiled,
        })
    }

    /// The static context of XPath in a schema (§3.13.2,
    /// `xpathDefaultNamespace`): the namespaces in scope at `node`, the
    /// default element namespace it or its schema document names, and the
    /// document's base URI.
    fn xpath_context(
        &self,
        node: &NodeHandle,
        ctx: &DocContext,
        variables: Vec<QName>,
    ) -> XPathStaticContext {
        let namespaces = node.tree().in_scope_namespaces(node.key());
        let default = match attr(node, "xpathDefaultNamespace")
            .or_else(|| ctx.xpath_default.clone())
            .map(|v| collapse(&v))
            .as_deref()
        {
            None | Some("##local") => None,
            Some("##targetNamespace") => Some(ctx.target.to_string()),
            Some("##defaultNamespace") => namespaces
                .iter()
                .find(|(p, _)| p.is_empty())
                .map(|(_, u)| u.to_string()),
            Some(uri) => Some(uri.to_owned()),
        };
        XPathStaticContext {
            namespaces: namespaces
                .iter()
                .filter(|(p, _)| !p.is_empty())
                .map(|(p, u)| (p.to_string(), u.to_string()))
                .collect(),
            default_element_namespace: default.filter(|d| !d.is_empty()),
            base_uri: node.tree().base_uri(node.key()).map(|u| u.to_string()),
            variables,
        }
    }

    /// Resolves what each `xs:keyref` refers to and the references to
    /// identity constraints.
    fn resolve_constraint_references(&mut self) -> R<()> {
        for (_, id, refer) in std::mem::take(&mut self.refers) {
            let Some(target) = self.constraints.get(&refer).copied() else {
                return Err(self.missing(
                    &refer,
                    format!("no identity constraint is named {}", display(&refer)),
                ));
            };
            let t = &self.schema.identity_constraints[target.0];
            if matches!(t.category, Category::KeyRef(_)) {
                return Err(invalid(
                    "c-props-correct.1",
                    format!("a keyref refers to the keyref {}", display(&refer)),
                ));
            }
            let fields = t.fields.len();
            let c = &mut self.schema.identity_constraints[id.0];
            if c.fields.len() != fields {
                return Err(invalid(
                    "c-props-correct.2",
                    format!(
                        "the keyref {} has {} fields and the constraint it refers to {fields}",
                        display(&c.name),
                        c.fields.len()
                    ),
                ));
            }
            c.category = Category::KeyRef(target);
        }
        for (_, element, category, name) in std::mem::take(&mut self.constraint_refs) {
            let Some(target) = self.constraints.get(&name).copied() else {
                return Err(self.missing(
                    &name,
                    format!("no identity constraint is named {}", display(&name)),
                ));
            };
            let same = matches!(
                (
                    category,
                    self.schema.identity_constraints[target.0].category
                ),
                ("unique", Category::Unique)
                    | ("key", Category::Key)
                    | ("keyref", Category::KeyRef(_))
            );
            if !same {
                return Err(invalid(
                    "src-identity-constraint.2",
                    format!(
                        "xs:{category} refers to {}, which is not a {category}",
                        display(&name)
                    ),
                ));
            }
            let list = &mut self.schema.elements[element.0].identity_constraints;
            if !list.contains(&target) {
                list.push(target);
            }
        }
        Ok(())
    }

    /// Sets an element declaration's default or fixed value: now, or once
    /// its type is complete.
    fn element_value_when_complete(&mut self, node: &NodeHandle, id: ElementId) -> R<()> {
        let type_def = self.schema.elements[id.0].type_def;
        if let TypeRef::Defined(t) = type_def
            && self.incomplete.contains(&t)
        {
            self.pending_values.push((node.clone(), id));
            return Ok(());
        }
        self.schema.elements[id.0].value = self.element_value(node, type_def)?;
        Ok(())
    }

    /// The `@default` or `@fixed` of an element declaration: valid for a
    /// simple type or simple content, any text for mixed content that may
    /// be empty (`cos-valid-default`, `e-props-correct.2`).
    fn element_value(&self, node: &NodeHandle, t: TypeRef) -> R<Option<ValueConstraint>> {
        let Some((fixed, text)) = value_attribute(node, "src-element.1")? else {
            return Ok(None);
        };
        let simple = match t {
            TypeRef::AnyType => None,
            TypeRef::Defined(id) => match &self.schema.types[id.0].kind {
                TypeKind::Simple(_) => Some(t),
                TypeKind::Complex(ct) => match &ct.content {
                    Content::Simple(s) => Some(*s),
                    Content::Elements {
                        particle,
                        mixed: true,
                    } if emptiable(particle) => None,
                    Content::Any => None,
                    _ => {
                        return Err(invalid(
                            "cos-valid-default.2.1",
                            "an element with a default or fixed value needs simple or mixed content",
                        ));
                    }
                },
            },
            _ => Some(t),
        };
        let Some(simple) = simple else {
            return Ok(Some(ValueConstraint {
                fixed,
                values: vec![AtomicValue::untyped(text.clone())],
                lexical: text,
            }));
        };
        let scope = Scope::of(node);
        match super::simple::normalized_value(&self.schema, simple, &text, &scope) {
            Ok((lexical, values)) => Ok(Some(ValueConstraint {
                fixed,
                lexical,
                values,
            })),
            Err((_, m)) => Err(invalid(
                "e-props-correct.2",
                format!(
                    "the element's {} value '{text}' is not valid: {m}",
                    which(fixed)
                ),
            )),
        }
    }
}
