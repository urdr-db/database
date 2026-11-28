//! Node constructors (XQuery 3.1, section 3.9).
//!
//! Every constructor makes a new tree ([`urdr_xml_parse::Tree`]) whose root
//! is the constructed node. Nested direct constructors and literal content
//! are built straight into their parent's tree, which gives the same nodes
//! as building each one and copying it, without the copy. So are the
//! constructors an enclosed expression reaches through a sequence, a
//! conditional, a FLWOR expression, a simple map or a pragma
//! ([`Builder::walk`]): each node is the one its copy would be, with the
//! namespaces the copy would have. A document constructor found that way
//! builds its content as children of the open node, as a document node
//! in content gives its children. Every other node that comes from an
//! enclosed expression is copied. The walk also goes through a call of
//! `urdr:attributes-first`, which XSLT puts around the content of the
//! elements it makes, and applies the function's rules for attributes
//! itself as the items come ([`Lead`]).
//!
//! Namespaces: an element's declarations are those of its namespace
//! declaration attributes, plus what *namespace fixup* adds so that the
//! prefixes of its name and attributes are bound. Copied elements keep
//! their in-scope namespaces under `copy-namespaces preserve` (the
//! default) and only the ones their names use under `no-preserve`. Under
//! `copy-namespaces no-inherit` a copied element does not inherit the
//! namespaces of its new parent: the copy undeclares them (an empty URI),
//! so its in-scope namespaces are only its own. An element below the
//! copied node keeps exactly its own in-scope namespaces and, under
//! `inherit`, those of the new parent: none that a copied ancestor has
//! and it lacks.
//!
//! Types: under `declare construction preserve`, the default, a
//! constructed element is `xs:anyType` and a copied element or attribute
//! keeps its type annotation, typed value and `nilled`, `is-id` and
//! `is-idrefs` properties; the finished tree is wrapped in a
//! [`PreservedTree`] that answers them. Copying a node whose typed value
//! holds a QName or NOTATION is then the error `XQTY0086` when the copy
//! cannot keep the namespaces it needs: under `copy-namespaces
//! no-preserve`, or for an attribute copied on its own. Under `strip`,
//! every node is untyped.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xdm::{
    AtomicType, AtomicValue, Item, NodeHandle, NodeKey, NodeKind, Payload, QName, TreeId,
    TreeSource, TypeAnnotation,
};
use urdr_xml_parse::TreeBuilder;
use urdr_xq_plan::{CopyNamespaces, NodeName, Op, OpKind, Span};
use urdr_xsd_types::facets::is_ncname;

use crate::eval::{Cx, R, atomize_all, eval, focuses, truth};
use crate::{DynamicError, Reservation};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

/// Memory counted for each constructed node, besides its text.
const NODE_BYTES: usize = 64;

type Binding = (Arc<str>, Arc<str>);

/// Evaluates a constructor operator to the node it makes, or to nothing
/// (`text { () }`). The maps that rose out of an element's content
/// ([`urdr_xq_plan::StaticScope::rising_maps`]) are left in `risen`, in
/// the order they were met: the items that follow the node in the
/// constructor's result.
pub(crate) fn construct(op: &Op, cx: &Cx<'_>, risen: &mut Vec<Item>) -> R<Option<Item>> {
    let span = op.span;
    let mut b = Builder::new(cx, span)?;
    match &op.kind {
        OpKind::ElementConstructor { copy_base, .. } => {
            b.element(op, cx, false)?;
            b.copied_base(copy_base.as_deref(), cx)?;
        }
        OpKind::DocumentConstructor {
            content,
            copy,
            copy_base,
        } => {
            b.document_opens(span)?;
            b.content(content, cx, *copy)?;
            b.document_closes(span)?;
            b.copied_base(copy_base.as_deref(), cx)?;
        }
        OpKind::AttributeConstructor { name, value } => {
            let name = lone_attribute_name(attribute_name(name, cx, span)?);
            let value = parts(value, cx)?;
            let value = xml_id_value(&name, &value);
            b.tree
                .attribute(name, &value)
                .map_err(|e| xml_error(&e, span))?;
        }
        OpKind::TextConstructor(e) => {
            let Some(text) = joined(e, cx)? else {
                return Ok(None);
            };
            b.tree.text_root(&text).map_err(|e| xml_error(&e, span))?;
        }
        OpKind::CommentConstructor(e) => {
            let text = comment(e, cx)?;
            b.tree.comment(&text).map_err(|e| xml_error(&e, span))?;
        }
        OpKind::PiConstructor { target, value } => {
            let (target, data) = pi(target, value, cx, span)?;
            b.tree
                .processing_instruction(&target, &data)
                .map_err(|e| xml_error(&e, span))?;
        }
        OpKind::NamespaceConstructor { prefix, uri } => {
            let (prefix, uri) = namespace(prefix, uri, cx, span)?;
            b.tree
                .namespace(&prefix, &uri)
                .map_err(|e| xml_error(&e, span))?;
        }
        _ => return Ok(None),
    }
    // Written out here and not left to [`Builder::finished`], which
    // takes the builder whole: moved there, it is copied.
    let types = std::mem::take(&mut b.types);
    if !b.risen.is_empty() {
        *risen = std::mem::take(&mut b.risen);
    }
    let tree = b
        .tree
        .finish_marked(b.mark.take())
        .map_err(|e| xml_error(&e, span))?;
    Ok(Some(rooted(tree, types)))
}

/// The root of `tree` as the node its constructor gives: with `types`,
/// if any node of the tree has a type or a property to keep.
#[inline(always)]
fn rooted(tree: Arc<urdr_xml_parse::Tree>, types: Types) -> Item {
    if types.constructed.is_empty() && types.copied.is_empty() {
        return Item::Node(tree.root_handle());
    }
    let root = tree.root();
    let preserved: Arc<dyn TreeSource> = Arc::new(PreservedTree::new(tree, types));
    Item::Node(NodeHandle::new(preserved, root))
}

/// Evaluates `body` and builds its value into a new document node, as
/// `document { $value }` does under `construction preserve` and
/// `copy-namespaces preserve, inherit` for a variable that holds the
/// value, but without building the nodes `body` constructs apart and
/// copying them where [`Builder::walk`] reaches their constructors.
/// `base_uri` is the base URI of the document node.
///
/// The document node is a result tree: a map or function item in the
/// value is `SENR0001`, and the message of `XPTY0004` for an attribute or
/// namespace node in it starts with [`RESULT_CONTENT`].
pub(crate) fn result_document(body: &Op, cx: &Cx<'_>, base_uri: Option<&str>) -> R<Item> {
    let span = body.span;
    let mut b = Builder::new(cx, span)?;
    b.tree = TreeBuilder::fragment().with_base_uri(base_uri);
    b.preserve = true;
    b.keep_ids = false;
    b.result = true;
    b.tree.start_document().map_err(|e| xml_error(&e, span))?;
    b.frames.push(Frame::document());
    let copy = CopyNamespaces {
        preserve: true,
        inherit: true,
    };
    let mut previous_atomic = false;
    b.walk(body, cx, &cx.scope, copy, span, &mut previous_atomic)?;
    b.end(span)?;
    let types = std::mem::take(&mut b.types);
    let tree = b
        .tree
        .finish_marked(b.mark.take())
        .map_err(|e| xml_error(&e, span))?;
    if types.constructed.is_empty() && types.copied.is_empty() {
        return Ok(Item::Node(tree.root_handle()));
    }
    let root = tree.root();
    let preserved: Arc<dyn TreeSource> = Arc::new(PreservedTree::new(tree, types));
    Ok(Item::Node(NodeHandle::new(preserved, root)))
}

/// The name of an attribute made on its own: a namespaced attribute
/// needs a prefix even with no element.
pub(crate) fn lone_attribute_name(name: QName) -> QName {
    match name
        .namespace()
        .filter(|_| name.prefix().is_none_or(str::is_empty))
    {
        Some(uri) => QName::new(Some(uri), Some("ns0"), name.local_name()),
        None => name,
    }
}

/// What a copied node keeps under `construction preserve`.
#[derive(Debug, Clone)]
struct Kept {
    annotation: Option<TypeAnnotation>,
    typed: Option<Vec<AtomicValue>>,
    nilled: Option<bool>,
    is_id: bool,
    is_idrefs: bool,
}

impl Kept {
    fn of(tree: &dyn TreeSource, node: NodeKey) -> Self {
        Self {
            annotation: tree.type_annotation(node),
            typed: tree.typed_value(node),
            nilled: tree.nilled(node),
            is_id: tree.is_id(node),
            is_idrefs: tree.is_idrefs(node),
        }
    }

    /// Whether the node is what a tree that was not validated has, so
    /// that the copy needs no record. Asked before [`Kept::of`], which
    /// reads the typed value: for an untyped element that is the text of
    /// everything below it.
    fn is_plain(tree: &dyn TreeSource, node: NodeKey) -> bool {
        let annotation = tree.type_annotation(node);
        let untyped = match tree.kind(node) {
            NodeKind::Element => matches!(annotation, Some(TypeAnnotation::Untyped)),
            _ => matches!(
                annotation,
                Some(TypeAnnotation::Atomic(AtomicType::UntypedAtomic))
            ),
        };
        untyped && tree.nilled(node) != Some(true) && !tree.is_idrefs(node) && !tree.is_id(node)
    }

    /// Whether the typed value holds a QName or NOTATION, which needs the
    /// namespaces of the node it came from.
    fn namespace_sensitive(&self) -> bool {
        self.typed.iter().flatten().any(|v| {
            let t = v.type_annotation();
            t.is_subtype_of(AtomicType::QName) || t.is_subtype_of(AtomicType::Notation)
        })
    }
}

/// The hash of a node key in the tables of [`Types`]. The keys of a
/// constructed tree are numbers the tree builder gives out in order,
/// never values a query chooses, so the tables need no keyed hash of
/// cryptographic strength, and the default one costs several hundred
/// instructions for every constructed element. A query does choose
/// which of the numbers are elements, so the hash starts from a number
/// drawn once for the process ([`ByKey`]): which keys share a slot
/// cannot be worked out from the query.
#[derive(Debug, Clone, Copy)]
struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }

    fn write_u64(&mut self, n: u64) {
        // 2^64 divided by the golden ratio: an odd number whose
        // multiples spread over the whole range. A product is well
        // mixed at the top only, so its top half is folded down, and
        // once more after a second product: then the low bits, which a
        // table picks its slot by, and the high bits, which it marks
        // the slot with, both depend on every bit the keys differ in.
        const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;
        let h = (self.0 ^ n).wrapping_mul(SPREAD);
        let h = (h ^ (h >> 32)).wrapping_mul(SPREAD);
        self.0 = h ^ (h >> 32);
    }
}

/// Makes the [`KeyHasher`] of a table: every hash starts from the seed.
#[derive(Debug, Clone, Copy)]
struct ByKey(u64);

impl Default for ByKey {
    /// With the seed of this process, which the keyed hash of the
    /// standard library draws from the system's random numbers once.
    fn default() -> Self {
        static SEED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        ByKey(*SEED.get_or_init(|| {
            std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), 0_u8)
        }))
    }
}

impl std::hash::BuildHasher for ByKey {
    type Hasher = KeyHasher;

    fn build_hasher(&self) -> KeyHasher {
        KeyHasher(self.0)
    }
}

/// The types of a constructed tree under `construction preserve`.
#[derive(Debug, Default)]
struct Types {
    /// Elements made by constructors: `xs:anyType`.
    constructed: HashSet<NodeKey, ByKey>,
    /// Copies of typed nodes. A copy of an untyped node has no entry.
    copied: HashMap<NodeKey, Kept, ByKey>,
}

/// A constructed tree with the types `construction preserve` gives its
/// nodes; everything else is the inner tree's.
#[derive(Debug)]
struct PreservedTree {
    inner: Arc<urdr_xml_parse::Tree>,
    types: Types,
    /// The ID table, built over this tree (whose `is-id` properties can
    /// differ from the inner tree's) the first time `fn:id` asks.
    ids: std::sync::OnceLock<urdr_xdm::IdIndex>,
}

impl PreservedTree {
    fn new(inner: Arc<urdr_xml_parse::Tree>, types: Types) -> Self {
        Self {
            inner,
            types,
            ids: std::sync::OnceLock::new(),
        }
    }
}

impl TreeSource for PreservedTree {
    fn tree_id(&self) -> TreeId {
        self.inner.tree_id()
    }

    fn place(&self) -> Option<&urdr_xdm::Place> {
        self.inner.place()
    }

    fn root(&self) -> NodeKey {
        self.inner.root()
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        self.inner.kind(node)
    }

    fn name(&self, node: NodeKey) -> Option<QName> {
        self.inner.name(node)
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.parent(node)
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.first_child(node)
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.next_sibling(node)
    }

    fn links_backward(&self) -> bool {
        self.inner.links_backward()
    }

    fn previous_in_order(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.previous_in_order(node)
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.first_attribute(node)
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.next_attribute(node)
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.inner.in_scope_namespaces(node)
    }

    fn each_in_scope_namespace(&self, node: NodeKey, visit: &mut dyn FnMut(&str, &str) -> bool) {
        self.inner.each_in_scope_namespace(node, visit);
    }

    fn declares_namespaces(&self, node: NodeKey) -> bool {
        self.inner.declares_namespaces(node)
    }

    fn string_value(&self, node: NodeKey) -> String {
        self.inner.string_value(node)
    }

    fn string_value_ref(&self, node: NodeKey) -> Option<&str> {
        self.inner.string_value_ref(node)
    }

    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.inner.base_uri(node)
    }

    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.inner.document_uri(node)
    }

    fn unparsed_entity(&self, node: NodeKey, name: &str) -> Option<urdr_xdm::UnparsedEntity> {
        self.inner.unparsed_entity(node, name)
    }

    fn unparsed_entities(&self, node: NodeKey) -> Vec<(Arc<str>, urdr_xdm::UnparsedEntity)> {
        self.inner.unparsed_entities(node)
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.inner.compare(a, b)
    }

    fn type_annotation(&self, node: NodeKey) -> Option<TypeAnnotation> {
        if let Some(k) = self.types.copied.get(&node) {
            return k.annotation.clone();
        }
        if self.types.constructed.contains(&node) {
            return Some(TypeAnnotation::AnyType);
        }
        self.inner.type_annotation(node)
    }

    fn typed_value(&self, node: NodeKey) -> Option<Vec<AtomicValue>> {
        match self.types.copied.get(&node) {
            Some(k) => k.typed.clone(),
            None => self.inner.typed_value(node),
        }
    }

    fn nilled(&self, node: NodeKey) -> Option<bool> {
        match self.types.copied.get(&node) {
            Some(k) => k.nilled,
            None => self.inner.nilled(node),
        }
    }

    fn is_id(&self, node: NodeKey) -> bool {
        match self.types.copied.get(&node) {
            Some(k) => k.is_id,
            None => self.inner.is_id(node),
        }
    }

    fn id_index(&self) -> Option<&urdr_xdm::IdIndex> {
        Some(
            self.ids
                .get_or_init(|| urdr_xdm::IdIndex::build(self, self.inner.root())),
        )
    }

    fn is_idrefs(&self, node: NodeKey) -> bool {
        match self.types.copied.get(&node) {
            Some(k) => k.is_idrefs,
            None => self.inner.is_idrefs(node),
        }
    }

    fn escaping_disabled(&self, node: NodeKey) -> bool {
        self.inner.escaping_disabled(node)
    }
}

fn xml_error(e: &urdr_xml_parse::XmlError, span: Span) -> DynamicError {
    DynamicError::w3c("XQTY0024", e.to_string(), span)
}

/// One open element or document node.
struct Frame {
    /// The in-scope namespaces; an empty URI undeclares the default.
    scope: Vec<Binding>,
    /// The declarations on this element itself.
    own: Vec<Binding>,
    /// Prefixes that namespace fixup bound on this element (for its name
    /// or an attribute's), rather than a declaration.
    fixup: Vec<Arc<str>>,
    /// Prefixes undeclared only because the parent's namespace fixup
    /// bound them, which a namespace node may bind again.
    released: Vec<Arc<str>>,
    /// The attributes added so far, for duplicate checks.
    attributes: Vec<QName>,
    /// Whether a child other than an attribute or namespace was added.
    content: bool,
    document: bool,
    /// The element's name; `None` for a document node.
    name: Option<QName>,
    /// Set for an element built in place of a copy of it
    /// ([`Builder::walk`]), and for the elements built into that one.
    region: Option<Region>,
    /// Set while the content `urdr:attributes-first` is given is built
    /// into this element.
    lead: Option<Box<Lead>>,
}

impl Frame {
    fn document() -> Self {
        Self {
            scope: Vec::new(),
            own: Vec::new(),
            fixup: Vec::new(),
            released: Vec::new(),
            attributes: Vec::new(),
            content: false,
            document: true,
            name: None,
            region: None,
            lead: None,
        }
    }
}

/// XSLT's rules for the attributes of an element (XSLT 3.0, section
/// 11.1.3), kept while the argument of `urdr:attributes-first` is built
/// straight into the element instead of being computed whole and given
/// to the function: of the attributes among the leading attribute and
/// namespace nodes, one replaces an earlier one of the same name, and an
/// attribute after any other item is `XTDE0410`.
struct Lead {
    /// The leading attribute and namespace nodes, which are added when
    /// another item comes or the argument ends; `None` after that.
    held: Option<Vec<Held>>,
    /// Where the call is, and the static context it runs in: where an
    /// error of the function is raised.
    span: Span,
    scope: Option<Arc<urdr_xq_plan::StaticScope>>,
}

/// A leading attribute or namespace node of a [`Lead`].
enum Held {
    /// A constructed attribute: its name and value.
    Attribute(QName, String),
    /// A constructed namespace node: its prefix and URI.
    Namespace(String, String),
    /// An attribute or namespace node to copy.
    Node(NodeHandle),
}

impl Held {
    /// The name, of an attribute.
    fn attribute(&self) -> Option<QName> {
        match self {
            Self::Attribute(name, _) => Some(name.clone()),
            Self::Namespace(..) => None,
            Self::Node(n) if n.kind() == NodeKind::Attribute => n.name(),
            Self::Node(_) => None,
        }
    }
}

/// Whether `function` is `urdr:attributes-first`.
pub(crate) fn is_attributes_first(function: &urdr_xq_functions::BuiltinFunction) -> bool {
    function.namespace == urdr_xq_functions::Namespace::Urdr && function.local == "attributes-first"
}

/// Whether `function` is `urdr:in-scope-namespaces`.
pub(crate) fn is_in_scope_namespaces(function: &urdr_xq_functions::BuiltinFunction) -> bool {
    function.namespace == urdr_xq_functions::Namespace::Urdr
        && function.local == "in-scope-namespaces"
}

/// Where an element stands that [`Builder::walk`] builds straight into
/// the node a copy of it would go to, instead of building it as a tree of
/// its own and copying that.
///
/// The other fields of its [`Frame`] are those the element has as a tree
/// of its own: its namespaces start from nothing, so every choice
/// namespace fixup makes (which prefix an attribute gets, what a
/// namespace node conflicts with) is the one made there. This holds what
/// the copy has where it goes, under `copy-namespaces preserve, inherit`:
/// the namespaces of its new parent and its own.
struct Region {
    /// The frame of the node the copy goes to: the node that was open
    /// when the walk found the constructor.
    target: usize,
    /// The element's in-scope namespaces in the tree being built; an
    /// empty URI is a prefix bound to nothing.
    real: Vec<Binding>,
}

/// The declarations a copy of an element gets where it goes, given the
/// declarations `own` it has as (part of) a tree of its own, and `real`,
/// the in-scope namespaces of its parent in the tree being built, which
/// become its own.
///
/// It declares what differs from its parent there. `apart` is the copied
/// node itself, which inherits the rest. An element below it that lacks a
/// binding its parent has (`own` undeclares it) takes the binding of
/// `target`, the node the copy goes to, or none (XQuery 3.1, section
/// 3.9.1.3, rule 1e). Last, the element's own name `prefix`, in the
/// namespace `uri`, is bound as namespace fixup binds it on a copy: an
/// element in no namespace has no default namespace.
fn copied_declarations(
    own: &[Binding],
    apart: bool,
    target: &[Binding],
    real: &mut Vec<Binding>,
    prefix: &str,
    uri: &str,
) -> Vec<Binding> {
    let mut changed: Vec<Binding> = Vec::new();
    for (p, u) in own {
        let now = lookup(&changed, p)
            .or_else(|| lookup(real, p))
            .unwrap_or("");
        if !u.is_empty() {
            if !same(now, u) {
                bind(&mut changed, p, u);
            }
        } else if !apart && !now.is_empty() {
            let there = lookup(target, p).unwrap_or("");
            if !same(there, now) {
                bind(&mut changed, p, there);
            }
        }
    }
    if prefix != "xml" {
        let now = lookup(&changed, prefix)
            .or_else(|| lookup(real, prefix))
            .unwrap_or("");
        if !same(now, uri) {
            bind(&mut changed, prefix, uri);
        }
    }
    for binding in &changed {
        bind_shared(real, binding);
    }
    changed
}

/// Declares `prefix` as `uri` on the open element `frame`, after its
/// start: in a [`Region`], only if the element does not have the binding
/// in the tree being built, as a copy declares only what its new parent
/// lacks.
fn declare(
    tree: &mut TreeBuilder,
    frame: &mut Frame,
    prefix: &str,
    uri: &str,
    span: Span,
) -> R<()> {
    if let Some(region) = &mut frame.region {
        if lookup(&region.real, prefix) == Some(uri) {
            return Ok(());
        }
        bind(&mut region.real, prefix, uri);
    }
    tree.namespace(prefix, uri).map_err(|e| xml_error(&e, span))
}

/// Whether [`Builder::walk`] goes through `op` to the operators below
/// it; every other operator in the content of a constructor is evaluated
/// and its items are added.
pub(crate) fn walked(op: &Op) -> bool {
    matches!(
        op.kind,
        OpKind::Sequence(_)
            | OpKind::If { .. }
            | OpKind::Typeswitch { .. }
            | OpKind::Flwor { .. }
            | OpKind::SimpleMap { .. }
            | OpKind::Scope { .. }
            | OpKind::Compat { .. }
            | OpKind::Collation { .. }
            | OpKind::UserCall { .. }
            | OpKind::DynamicCall { .. }
    ) || matches!(&op.kind, OpKind::Call { function, args }
        if args.len() == 1 && is_attributes_first(function))
        || matches!(&op.kind, OpKind::DocumentConstructor { copy, .. }
            if copy.preserve && copy.inherit)
        || matches!(&op.kind, OpKind::TransformWith { modify, copy, .. }
            if matches!(modify.kind, OpKind::Empty) && copy.preserve)
}

/// Whether `op` is a node constructor that [`Builder::walk`] builds into
/// the open node.
pub(crate) fn built(op: &Op) -> bool {
    matches!(
        op.kind,
        OpKind::ElementConstructor { .. }
            | OpKind::AttributeConstructor { .. }
            | OpKind::TextConstructor(_)
            | OpKind::CommentConstructor(_)
            | OpKind::PiConstructor { .. }
            | OpKind::NamespaceConstructor { .. }
    )
}

/// The static context of the constructor of the open node, as
/// [`Cx::scope`] has it: where an error of adding to the node is raised
/// ([`placed`]).
pub(crate) type Outer = Option<Arc<urdr_xq_plan::StaticScope>>;

/// What [`Builder::walks_into`] asks of a declared function, whatever
/// the builder: its body is one of the operators [`Builder::walk`] does
/// more for than evaluate it, and a call has nothing to do with the
/// result but to hand it on.
pub(crate) fn may_walk_into(f: &urdr_xq_plan::UserFunction) -> bool {
    f.ret.is_none()
        && f.memo == urdr_xq_plan::Memo::Never
        && !f.updating
        && f.body.as_deref().is_some_and(|b| walked(b) || built(b))
}

/// `e`, raised while adding to the open node what code running under
/// `cx` gave: marked as raised where the constructor of that node is
/// (`outer`), as it is when the value is computed first and added after,
/// and not in the module whose code gave the value.
pub(crate) fn placed(e: DynamicError, cx: &Cx<'_>, outer: &Outer) -> DynamicError {
    let same = match (&cx.scope, outer) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    };
    if same {
        e
    } else {
        e.raised_in(outer.as_ref().and_then(|s| s.module.as_ref()))
    }
}

/// Whether two prefixes or two namespaces are the same. Both are empty
/// for every element in no namespace, and then no byte is compared:
/// comparing two empty strings byte for byte is slow on some processors
/// when one of them is the `""` of the program, which is at no address
/// that can be read.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && (a.is_empty() || a == b)
}

fn lookup<'s>(scope: &'s [Binding], prefix: &str) -> Option<&'s str> {
    scope
        .iter()
        .rev()
        .find(|(p, _)| same(p, prefix))
        .map(|(_, u)| &**u)
}

/// Binds `prefix` to `uri` in `scope`, as its last binding. The counted
/// strings of the binding the prefix had there are kept where they say
/// the same: an element that is given the bindings its parent has, as
/// every element `xsl:copy` copies is, then allocates no string.
fn bind(scope: &mut Vec<Binding>, prefix: &str, uri: &str) {
    let was = scope
        .iter()
        .position(|(p, _)| same(p, prefix))
        .map(|at| scope.remove(at));
    scope.retain(|(p, _)| !same(p, prefix));
    scope.push(match was {
        Some((p, u)) if same(&u, uri) => (p, u),
        Some((p, _)) => (p, Arc::from(uri)),
        None => (Arc::from(prefix), Arc::from(uri)),
    });
}

/// [`bind`] for a binding that has its counted strings, which are
/// shared and not made again.
fn bind_shared(scope: &mut Vec<Binding>, binding: &Binding) {
    scope.retain(|(p, _)| !same(p, &binding.0));
    scope.push(binding.clone());
}

/// What the open node was before the content of a document constructor
/// was built as its children ([`Builder::document_within_opens`]).
pub(crate) struct Within {
    /// The open node's frame.
    open: usize,
    /// Whether it was a document node.
    was: bool,
    /// Its [`Lead`].
    lead: Option<Box<Lead>>,
    /// The construction mode of its constructor.
    outside: (bool, bool),
    /// Whether it was the result tree.
    result: bool,
}

pub(crate) struct Builder<'c> {
    tree: TreeBuilder,
    frames: Vec<Frame>,
    held: Reservation,
    cx: &'c crate::DynamicContext,
    /// Nodes added since the last interrupt check.
    since_check: usize,
    /// `construction preserve`: record the types below. This and
    /// `keep_ids` are the construction mode of the constructor whose node
    /// is open, under which what is added to that node is copied; a
    /// constructor found by [`Builder::walk`] sets its own while its node
    /// is open.
    preserve: bool,
    /// Under `construction strip`, copies still keep `is-id` and
    /// `is-idrefs` (an XSLT host's rule).
    keep_ids: bool,
    /// The document node being built is a result tree
    /// ([`result_document`]), and it is the open node.
    result: bool,
    /// How many open elements are under a [`Lead`]: none, nearly always,
    /// and then no item is looked at for one.
    leads: usize,
    /// The key of the maps that rise out of element content
    /// ([`urdr_xq_plan::StaticScope::rising_maps`]), and those met so far.
    rising: Option<Arc<str>>,
    risen: Vec<Item>,
    types: Types,
    /// The mark of the tree, taken when the builder was made, where the
    /// thread makes its trees in a scope of a divided piece of work
    /// ([`urdr_xdm::TreeMark::early`]); `None` anywhere else, and the
    /// tree is marked when it is finished.
    mark: Option<urdr_xdm::TreeMark>,
}

impl<'c> Builder<'c> {
    pub(crate) fn new(cx: &Cx<'c>, span: Span) -> R<Self> {
        let ctx = cx.q.ctx;
        Ok(Self {
            tree: TreeBuilder::fragment().with_base_uri(cx.base_uri().map(|b| &**b)),
            frames: Vec::new(),
            held: ctx.interrupt.reserve(0, span)?,
            cx: ctx,
            since_check: 0,
            preserve: !cx.scope().construction_strip,
            keep_ids: cx.scope().strip_keeps_ids,
            result: false,
            leads: 0,
            rising: cx.scope().rising_maps.clone(),
            risen: Vec::new(),
            types: Types::default(),
            mark: urdr_xdm::TreeMark::early(),
        })
    }

    /// The node the builder built, the root of its tree, for a
    /// constructor written at `span`. The maps that rose out of an
    /// element's content are left in `risen` ([`construct`]).
    pub(crate) fn finished(mut self, risen: &mut Vec<Item>, span: Span) -> R<Item> {
        let types = std::mem::take(&mut self.types);
        if !self.risen.is_empty() {
            *risen = std::mem::take(&mut self.risen);
        }
        let tree = self
            .tree
            .finish_marked(self.mark.take())
            .map_err(|e| xml_error(&e, span))?;
        Ok(rooted(tree, types))
    }

    /// Counts one node of `text_len` bytes against the memory limit, and
    /// checks for cancellation now and then.
    fn count(&mut self, text_len: usize, span: Span) -> R<()> {
        self.held.grow(NODE_BYTES + text_len, span)?;
        self.since_check += 1;
        if self.since_check >= 1024 {
            self.since_check = 0;
            self.cx.interrupt.check(span)?;
        }
        Ok(())
    }

    fn scope(&self) -> &[Binding] {
        self.frames.last().map_or(&[], |f| &f.scope)
    }

    /// Marks content (not an attribute or namespace) in the open element.
    fn started(&mut self) {
        if let Some(f) = self.frames.last_mut() {
            f.content = true;
        }
    }

    pub(crate) fn text(&mut self, s: &str, span: Span) -> R<()> {
        if s.is_empty() {
            return Ok(());
        }
        self.count(s.len(), span)?;
        self.started();
        self.tree.text(s);
        Ok(())
    }

    /// A copy of a text node: one marked to be serialized without
    /// escaping keeps its mark.
    fn copy_text(&mut self, tree: &dyn TreeSource, node: NodeKey, span: Span) -> R<()> {
        let s = value_of(tree, node);
        if !tree.escaping_disabled(node) {
            return self.text(&s, span);
        }
        if s.is_empty() {
            return Ok(());
        }
        self.count(s.len(), span)?;
        self.started();
        self.tree
            .text_unescaped(&s)
            .map_err(|e| xml_error(&e, span))
    }

    /// The in-scope namespaces of the open node `i` in the tree being
    /// built.
    fn real(&self, i: usize) -> &[Binding] {
        match self.frames.get(i) {
            Some(f) => f.region.as_ref().map_or(&f.scope, |r| &r.real),
            None => &[],
        }
    }

    /// Opens an element named `name` with the declarations `own`, adding
    /// the declaration its own name needs.
    fn start_element(&mut self, name: QName, own: Vec<Binding>, span: Span) -> R<()> {
        self.open_element(name, own, false, span)
    }

    /// [`Self::start_element`]; `apart` for an element built in place of
    /// a copy of it, which starts a [`Region`]: its namespaces are those
    /// it has as the root of a tree of its own.
    fn open_element(
        &mut self,
        name: QName,
        mut own: Vec<Binding>,
        apart: bool,
        span: Span,
    ) -> R<()> {
        self.count(0, span)?;
        self.started();
        let parent = self.frames.len().checked_sub(1);
        let apart = apart && parent.is_some();
        let mut scope = if apart {
            Vec::new()
        } else {
            self.scope().to_vec()
        };
        own.retain(|(p, _)| &**p != "xml");
        for binding in &own {
            bind_shared(&mut scope, binding);
        }
        let prefix = name.prefix().unwrap_or("");
        let uri = name.namespace().unwrap_or("");
        let mut fixup = Vec::new();
        if prefix != "xml" && !same(lookup(&scope, prefix).unwrap_or(""), uri) {
            if own.iter().any(|(p, _)| same(p, prefix)) {
                return Err(DynamicError::w3c(
                    "XQDY0102",
                    format!(
                        "the prefix '{prefix}' of the element name is bound to another namespace"
                    ),
                    span,
                ));
            }
            let binding: Binding = (Arc::from(prefix), Arc::from(uri));
            bind_shared(&mut scope, &binding);
            fixup.push(Arc::clone(&binding.0));
            own.push(binding);
        }
        let mut region = match parent {
            Some(p) if apart => Some(Region {
                target: p,
                real: self.real(p).to_vec(),
            }),
            Some(p) => self
                .frames
                .get(p)
                .and_then(|f| f.region.as_ref())
                .map(|r| Region {
                    target: r.target,
                    real: r.real.clone(),
                }),
            None => None,
        };
        let declared = match &mut region {
            None => own.clone(),
            Some(r) => {
                let target: &[Binding] = match self.frames.get(r.target) {
                    Some(f) => f
                        .region
                        .as_ref()
                        .map_or(f.scope.as_slice(), |t| t.real.as_slice()),
                    None => &[],
                };
                copied_declarations(&own, apart, target, &mut r.real, prefix, uri)
            }
        };
        self.tree
            .start_element(name.clone(), declared)
            .map_err(|e| xml_error(&e, span))?;
        self.frames.push(Frame {
            scope,
            own,
            fixup,
            released: Vec::new(),
            attributes: Vec::new(),
            content: false,
            document: false,
            name: Some(name),
            region,
            lead: None,
        });
        Ok(())
    }

    fn end(&mut self, span: Span) -> R<()> {
        self.frames.pop();
        self.tree.end().map_err(|e| xml_error(&e, span))
    }

    /// Adds an attribute to the open element, binding its prefix.
    pub(crate) fn attribute(&mut self, name: QName, value: &str, span: Span) -> R<()> {
        self.count(value.len(), span)?;
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        if frame.document {
            let node = if self.result && self.frames.len() == 1 {
                RESULT_CONTENT
            } else {
                DOCUMENT_CONTENT
            };
            return Err(DynamicError::w3c(
                "XPTY0004",
                format!("{node} attributes"),
                span,
            ));
        }
        if frame.content {
            return Err(DynamicError::w3c(
                "XQTY0024",
                "an attribute follows other content of the element",
                span,
            ));
        }
        if frame
            .attributes
            .iter()
            .any(|a| a.local_name() == name.local_name() && a.namespace() == name.namespace())
        {
            return Err(DynamicError::w3c(
                "XQDY0025",
                format!("the element has two attributes named {name}"),
                span,
            ));
        }
        let name = match name.namespace() {
            None | Some(XML_NS) => name,
            Some(uri) => {
                let prefix = name.prefix().filter(|p| !p.is_empty());
                let bound = prefix.and_then(|p| lookup(&frame.scope, p));
                if prefix.is_some() && bound == Some(uri) {
                    name
                } else {
                    // Keep the prefix if this element can declare it, else
                    // use one already bound to the URI, else make one.
                    // (A prefix this element undeclares may be bound again.)
                    let usable = prefix
                        .filter(|p| !frame.own.iter().any(|(q, u)| &**q == *p && !u.is_empty()));
                    let existing = frame
                        .scope
                        .iter()
                        .rev()
                        .find(|(p, u)| {
                            !p.is_empty() && &**u == uri && lookup(&frame.scope, p) == Some(uri)
                        })
                        .map(|(p, _)| p.to_string());
                    let chosen = match (usable, existing) {
                        (Some(p), _) => p.to_owned(),
                        (None, Some(p)) => p,
                        (None, None) => (0..)
                            .map(|i| format!("ns{i}"))
                            .find(|p| lookup(&frame.scope, p).is_none())
                            .unwrap_or_default(),
                    };
                    if lookup(&frame.scope, &chosen) != Some(uri) {
                        bind(&mut frame.scope, &chosen, uri);
                        bind(&mut frame.own, &chosen, uri);
                        frame.fixup.push(Arc::from(chosen.as_str()));
                        declare(&mut self.tree, frame, &chosen, uri, span)?;
                    }
                    QName::new(Some(uri), Some(&chosen), name.local_name())
                }
            }
        };
        frame.attributes.push(name.clone());
        let value = xml_id_value(&name, value);
        self.tree
            .attribute(name, &value)
            .map_err(|e| xml_error(&e, span))
    }

    /// Adds a namespace binding to the open element.
    fn namespace(&mut self, prefix: &str, uri: &str, span: Span) -> R<()> {
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        if frame.document {
            let node = if self.result && self.frames.len() == 1 {
                RESULT_CONTENT
            } else {
                DOCUMENT_CONTENT
            };
            return Err(DynamicError::w3c(
                "XPTY0004",
                format!("{node} namespace nodes"),
                span,
            ));
        }
        if frame.content {
            return Err(DynamicError::w3c(
                "XQTY0024",
                "a namespace node follows other content of the element",
                span,
            ));
        }
        if prefix == "xml" {
            return Ok(());
        }
        // A binding that conflicts with the element's own name: a prefix
        // fixup chose is renamed, anything else is an error.
        if let Some(name) = frame.name.clone()
            && same(name.prefix().unwrap_or(""), prefix)
            && !name.in_namespace(uri)
        {
            let from_fixup = frame.fixup.iter().any(|p| same(p, prefix));
            if prefix.is_empty() && name.namespace().unwrap_or("").is_empty() {
                return Err(DynamicError::w3c(
                    "XQDY0102",
                    format!("{NO_NAMESPACE_DEFAULT} '{uri}' on an element in no namespace"),
                    span,
                ));
            }
            if prefix.is_empty() || !from_fixup {
                return Err(DynamicError::w3c(
                    "XQDY0102",
                    format!(
                        "the namespace node binds '{prefix}', which the element's name binds to another namespace"
                    ),
                    span,
                ));
            }
            let name_uri = name.namespace().unwrap_or("");
            let chosen = (0..)
                .map(|i| format!("ns{i}"))
                .find(|p| lookup(&frame.scope, p).is_none())
                .unwrap_or_default();
            let renamed = QName::new(Some(name_uri), Some(&chosen), name.local_name());
            self.tree
                .rename_open(renamed.clone())
                .map_err(|e| xml_error(&e, span))?;
            frame.own.retain(|(p, _)| &**p != prefix);
            frame.fixup.retain(|p| &**p != prefix);
            bind(&mut frame.scope, &chosen, name_uri);
            bind(&mut frame.own, &chosen, name_uri);
            frame.fixup.push(Arc::from(chosen.as_str()));
            frame.name = Some(renamed);
            declare(&mut self.tree, frame, &chosen, name_uri, span)?;
        }
        match frame.own.iter().find(|(p, _)| same(p, prefix)) {
            // A namespace node for the binding fixup made: the binding is
            // now the element's own, so another for the prefix conflicts.
            Some((_, u)) if same(u, uri) => {
                frame.fixup.retain(|p| !same(p, prefix));
                return Ok(());
            }
            // A prefix this element undeclares may be bound again; the
            // default namespace only when the undeclaration came from the
            // parent's fixup.
            Some((_, u))
                if u.is_empty()
                    && (!prefix.is_empty() || frame.released.iter().any(|p| same(p, prefix))) => {}
            Some(_) => {
                return Err(DynamicError::w3c(
                    "XQDY0102",
                    format!("the prefix '{prefix}' is bound to two namespaces on one element"),
                    span,
                ));
            }
            None => {}
        }
        bind(&mut frame.scope, prefix, uri);
        match frame.scope.last().cloned() {
            Some(binding) => bind_shared(&mut frame.own, &binding),
            None => bind(&mut frame.own, prefix, uri),
        }
        declare(&mut self.tree, frame, prefix, uri, span)
    }

    /// For the root of a new tree that is a shallow copy of the node
    /// `source` gives (the `urdr:copy-base-uri` pragma): the base URI of
    /// that node becomes the root's, and a document keeps the unparsed
    /// entities of the document it copies.
    fn copied_base(&mut self, source: Option<&Op>, cx: &Cx<'_>) -> R<()> {
        let Some(source) = source else {
            return Ok(());
        };
        if let Some(Item::Node(n)) = eval(source, cx.clone()).next().transpose()? {
            if let Some(base) = n.tree().base_uri(n.key()) {
                self.tree.copied_base_uri(&base);
            }
            if n.kind() == NodeKind::Document {
                self.tree.unparsed_entities(entities_of(&n));
            }
        }
        Ok(())
    }

    /// Builds an element constructor into the tree: as the root of the
    /// tree or the child its parent's constructor holds directly, or,
    /// with `apart`, in place of a copy of the element it makes on its
    /// own ([`Self::walk`]).
    fn element(&mut self, op: &Op, cx: &Cx<'_>, apart: bool) -> R<()> {
        let OpKind::ElementConstructor {
            name,
            namespaces,
            inherited,
            content,
            copy,
            ..
        } = &op.kind
        else {
            return Ok(());
        };
        let outside = self.element_opens(name, namespaces, inherited, cx, apart, op.span)?;
        for c in content {
            self.content(c, cx, *copy)?;
        }
        self.element_closes(outside, op.span)
    }

    /// Opens the element of an element constructor written at `span`,
    /// whose code runs under `cx`: what [`Self::element`] does before
    /// the content is added. What it returns goes to
    /// [`Self::element_closes`] when the content is there.
    #[inline(always)]
    pub(crate) fn element_opens(
        &mut self,
        name: &NodeName,
        namespaces: &[Binding],
        inherited: &[Binding],
        cx: &Cx<'_>,
        apart: bool,
        span: Span,
    ) -> R<(bool, bool)> {
        let name = element_name(name, cx, span)?;
        let mut own = namespaces.to_vec();
        let prefix = name.prefix().unwrap_or("");
        let mut released = Vec::new();
        match self.frames.last().filter(|f| !apart && !f.document) {
            // The root of a new tree, or a child of its document node:
            // the namespace declaration attributes of enclosing direct
            // constructors are in scope, unless the element's own name
            // binds the prefix otherwise.
            None => {
                for (p, u) in inherited.iter().rev() {
                    let taken = own.iter().any(|(q, _)| q == p)
                        || (same(p, prefix) && !name.in_namespace(u));
                    if !taken {
                        own.push((Arc::clone(p), Arc::clone(u)));
                    }
                }
            }
            // Built into its parent: it inherits the parent's declarations,
            // but not the bindings namespace fixup made for the parent's
            // names, which are not in its static scope.
            Some(parent) => {
                for p in &parent.fixup {
                    let declared = own.iter().any(|(q, _)| q == p);
                    if !declared
                        && !same(p, prefix)
                        && lookup(&parent.scope, p).is_some_and(|u| !u.is_empty())
                    {
                        own.push((Arc::clone(p), Arc::from("")));
                        released.push(Arc::clone(p));
                    }
                }
            }
        }
        self.open_element(name, own, apart, span)?;
        if let Some(f) = self.frames.last_mut() {
            f.released = released;
        }
        // The element and what is copied into it are under the mode of
        // its own constructor; an element found by a walk may stand in a
        // node whose constructor has another ([`Self::builds_as`]).
        let outside = self.mode_of(cx);
        if self.preserve
            && let Some(k) = self.tree.open_key()
        {
            self.types.constructed.insert(k);
        }
        Ok(outside)
    }

    /// Closes the element [`Self::element_opens`] opened.
    #[inline(always)]
    pub(crate) fn element_closes(&mut self, outside: (bool, bool), span: Span) -> R<()> {
        self.set_mode(outside);
        self.end(span)
    }

    /// Records the type of a copy of `node`, which is the node added last
    /// (an attribute) or the open element. A namespace-sensitive value
    /// is `XQTY0086` unless `keeps_namespaces`.
    fn keep(
        &mut self,
        tree: &dyn TreeSource,
        node: NodeKey,
        copy: Option<NodeKey>,
        keeps_namespaces: bool,
        span: Span,
    ) -> R<()> {
        if !self.preserve {
            // An untyped copy, which may keep the ID properties.
            if self.keep_ids
                && let Some(k) = copy
                && (tree.is_id(node) || tree.is_idrefs(node))
            {
                let element = tree.kind(node) == NodeKind::Element;
                self.types.copied.insert(
                    k,
                    Kept {
                        annotation: Some(if element {
                            TypeAnnotation::Untyped
                        } else {
                            TypeAnnotation::Atomic(AtomicType::UntypedAtomic)
                        }),
                        typed: Some(vec![AtomicValue::untyped(tree.string_value(node))]),
                        nilled: element.then_some(false),
                        is_id: tree.is_id(node),
                        is_idrefs: tree.is_idrefs(node),
                    },
                );
            }
            return Ok(());
        }
        if Kept::is_plain(tree, node) {
            return Ok(());
        }
        let kept = Kept::of(tree, node);
        if !keeps_namespaces && kept.namespace_sensitive() {
            return Err(DynamicError::w3c(
                "XQTY0086",
                "under construction preserve, a copied node whose typed value holds a QName \
                 or NOTATION would lose the namespaces it needs",
                span,
            ));
        }
        if let Some(k) = copy {
            self.types.copied.insert(k, kept);
        }
        Ok(())
    }

    /// Adds one operand of an element or document constructor's content.
    pub(crate) fn content(&mut self, op: &Op, cx: &Cx<'_>, copy: CopyNamespaces) -> R<()> {
        let span = op.span;
        // Every constructor takes one count of the scope its thread is
        // in when it begins ([`urdr_xdm::Place::skip`]), also one that
        // its parent's constructor holds directly.
        match &op.kind {
            OpKind::Empty => Ok(()),
            OpKind::ElementConstructor { .. } => {
                urdr_xdm::Place::skip();
                self.element(op, cx, false)
            }
            OpKind::AttributeConstructor { name, value } => {
                urdr_xdm::Place::skip();
                let name = attribute_name(name, cx, span)?;
                let value = parts(value, cx)?;
                self.attribute(name, &value, span)
            }
            OpKind::TextConstructor(e) => {
                urdr_xdm::Place::skip();
                match joined(e, cx)? {
                    Some(text) => self.text(&text, span),
                    None => Ok(()),
                }
            }
            OpKind::CommentConstructor(e) => {
                urdr_xdm::Place::skip();
                let text = comment(e, cx)?;
                self.count(text.len(), span)?;
                self.started();
                self.tree.comment(&text).map_err(|e| xml_error(&e, span))
            }
            OpKind::PiConstructor { target, value } => {
                urdr_xdm::Place::skip();
                let (target, data) = pi(target, value, cx, span)?;
                self.count(data.len(), span)?;
                self.started();
                self.tree
                    .processing_instruction(&target, &data)
                    .map_err(|e| xml_error(&e, span))
            }
            OpKind::NamespaceConstructor { prefix, uri } => {
                urdr_xdm::Place::skip();
                let (prefix, uri) = namespace(prefix, uri, cx, span)?;
                self.namespace(&prefix, &uri, span)
            }
            _ => {
                let mut previous_atomic = false;
                // Only where a copy keeps and inherits namespaces is a node
                // built in place the node its copy would be. The bindings
                // of namespace nodes are the same in every mode.
                let bindings = matches!(&op.kind, OpKind::Call { function, args }
                    if args.len() == 1 && is_in_scope_namespaces(function));
                if bindings || (copy.preserve && copy.inherit && walked(op)) {
                    self.walk(op, cx, &cx.scope, copy, span, &mut previous_atomic)
                } else {
                    self.items(op, cx, &cx.scope, copy, span, &mut previous_atomic)
                }
            }
        }
    }

    /// Adds the value of `op` item by item: nodes are copied.
    /// `previous_atomic` is whether the item before the value, in the
    /// same enclosed expression, was an atomic value; `at` is the place
    /// of that expression, and `outer` the context of the constructor
    /// whose content it is ([`placed`]).
    fn items(
        &mut self,
        op: &Op,
        cx: &Cx<'_>,
        outer: &Outer,
        copy: CopyNamespaces,
        at: Span,
        previous_atomic: &mut bool,
    ) -> R<()> {
        for item in eval(op, cx.clone()) {
            self.item(item?, previous_atomic, copy, at)
                .map_err(|e| placed(e, cx, outer))?;
        }
        Ok(())
    }

    /// Whether a node that code under `scope` constructs may be built
    /// straight into the open node: the constructor of the open node has
    /// the same construction mode, or it has `preserve`, under which a
    /// copy keeps every type and property the node was built with.
    pub(crate) fn builds_as(&self, scope: &urdr_xq_plan::StaticScope) -> bool {
        scope.rising_maps == self.rising
            && (self.preserve
                || (scope.construction_strip != self.preserve
                    && scope.strip_keeps_ids == self.keep_ids))
    }

    /// The mode under which one copy of a node into the open node leaves
    /// what two copies leave: the copy `transform with {}` makes in code
    /// under `scope`, and then the copy of that copy into the open node.
    /// The first copy keeps the types only where the copies of copy
    /// clauses follow the construction mode
    /// ([`urdr_xq_plan::StaticScope::typed_copy_clauses`]) and the mode
    /// is `preserve`. A copy under `preserve` keeps what the node has, so
    /// with one such copy the other one decides; two copies that both
    /// lose the types keep the ID properties only if both keep them.
    fn copied_twice(&self, scope: &urdr_xq_plan::StaticScope) -> (bool, bool) {
        let first = if scope.typed_copy_clauses {
            (!scope.construction_strip, scope.strip_keeps_ids)
        } else {
            (false, false)
        };
        let second = (self.preserve, self.keep_ids);
        if second.0 {
            first
        } else if first.0 {
            second
        } else {
            (false, first.1 && second.1)
        }
    }

    /// Starts a document node as the root of the tree, for a document
    /// constructor written at `span`.
    pub(crate) fn document_opens(&mut self, span: Span) -> R<()> {
        self.tree
            .start_document()
            .map_err(|e| xml_error(&e, span))?;
        self.frames.push(Frame::document());
        Ok(())
    }

    /// Ends the document node [`Self::document_opens`] started.
    pub(crate) fn document_closes(&mut self, span: Span) -> R<()> {
        self.end(span)
    }

    /// Whether the content of a document constructor in code under
    /// `scope` may be built as the children of the open node
    /// ([`Self::walk`]): there is an open node, and the content's nodes
    /// may be built into it ([`Self::builds_as`]).
    pub(crate) fn takes_document(&self, scope: &urdr_xq_plan::StaticScope) -> bool {
        !self.frames.is_empty() && self.builds_as(scope)
    }

    /// Makes the open node take what a document node takes, for the
    /// content of a document constructor that code under `cx` builds as
    /// its children ([`Self::walk`]): no attribute, no namespace node,
    /// and no rules of a [`Lead`]. What it returns goes to
    /// [`Self::document_within_closes`] when the content is there.
    #[inline(always)]
    pub(crate) fn document_within_opens(&mut self, cx: &Cx<'_>) -> Within {
        let open = self.frames.len().saturating_sub(1);
        let (was, lead) = match self.frames.last_mut() {
            Some(f) => (std::mem::replace(&mut f.document, true), f.lead.take()),
            None => (false, None),
        };
        if lead.is_some() {
            self.leads -= 1;
        }
        // Its content is copied into it under its own mode, and it is
        // not the result tree that the open node may be.
        let outside = self.mode_of(cx);
        let result = std::mem::take(&mut self.result);
        Within {
            open,
            was,
            lead,
            outside,
            result,
        }
    }

    /// Gives the open node back what [`Self::document_within_opens`]
    /// took from it.
    #[inline(always)]
    pub(crate) fn document_within_closes(&mut self, within: Within) {
        let Within {
            open,
            was,
            lead,
            outside,
            result,
        } = within;
        self.result = result;
        self.set_mode(outside);
        if lead.is_some() {
            self.leads += 1;
        }
        if let Some(f) = self.frames.get_mut(open) {
            f.document = was;
            f.lead = lead;
        }
    }

    /// Makes the construction mode of the code `cx` runs the builder's,
    /// for a node that code constructs, and returns the mode to give
    /// back to [`Self::set_mode`] when the node is closed.
    fn mode_of(&mut self, cx: &Cx<'_>) -> (bool, bool) {
        let scope = cx.scope();
        self.set_mode((!scope.construction_strip, scope.strip_keeps_ids))
    }

    fn set_mode(&mut self, (preserve, keep_ids): (bool, bool)) -> (bool, bool) {
        (
            std::mem::replace(&mut self.preserve, preserve),
            std::mem::replace(&mut self.keep_ids, keep_ids),
        )
    }

    /// Adds the value of `op`, as [`Self::items`] does, without building
    /// the nodes it constructs apart and copying them: a sequence, a
    /// conditional, a FLWOR expression, a simple map, the operators
    /// that only change the static context and a call of a declared
    /// function ([`Self::walks_into`]) are walked through, and a
    /// constructor found there builds its node straight into the open
    /// node; a document constructor builds its children there. Any other
    /// operator is evaluated and its items are added.
    ///
    /// What is computed, in which order, the errors and the nodes are
    /// those of [`Self::items`]: an element is built as a [`Region`], so
    /// it is the copy, under `copy-namespaces preserve, inherit`, of the
    /// element it would be on its own. The caller walks only under that
    /// mode, but for a call of `urdr:in-scope-namespaces`, whose bindings
    /// are the same in every mode ([`Self::bindings_of`]). To build the
    /// body of a function into the open node, call this with the body
    /// and the context the body runs in.
    pub(crate) fn walk(
        &mut self,
        mut op: &Op,
        cx: &Cx<'_>,
        outer: &Outer,
        copy: CopyNamespaces,
        at: Span,
        previous_atomic: &mut bool,
    ) -> R<()> {
        loop {
            let span = op.span;
            return match &op.kind {
                OpKind::Empty => Ok(()),
                OpKind::Sequence(ops) => {
                    for o in ops {
                        self.walk(o, cx, outer, copy, at, previous_atomic)?;
                    }
                    Ok(())
                }
                OpKind::If {
                    cond,
                    then,
                    otherwise,
                } => {
                    op = if truth(cond, cx)? { then } else { otherwise };
                    continue;
                }
                OpKind::Typeswitch {
                    operand,
                    cases,
                    named,
                    default_var,
                    default,
                } => {
                    // The case is chosen as `eval` chooses it; its result
                    // is built here like the branch of a conditional.
                    let default = (default_var.as_ref(), &**default);
                    let (inner, ret) =
                        crate::eval::type_case(operand, cases, named.as_deref(), default, cx)?;
                    return self.walk(ret, &inner, outer, copy, at, previous_atomic);
                }
                OpKind::Flwor { clauses, ret } => {
                    for env in crate::flwor::tuples(clauses, cx) {
                        let inner = cx.with_env(env?);
                        self.walk(ret, &inner, outer, copy, at, previous_atomic)?;
                    }
                    Ok(())
                }
                OpKind::SimpleMap { input, mapping } => {
                    for focus in focuses(eval(input, cx.clone()), mapping, cx, span)? {
                        let inner = cx.with_focus(focus?);
                        self.walk(mapping, &inner, outer, copy, at, previous_atomic)?;
                    }
                    Ok(())
                }
                OpKind::Scope { scope, body } if self.builds_as(scope) => {
                    let inner = Cx {
                        scope: Some(Arc::clone(scope)),
                        ..cx.clone()
                    };
                    self.walk(body, &inner, outer, copy, at, previous_atomic)
                        .map_err(|e| e.raised_in(scope.module.as_ref()))
                }
                OpKind::Compat { xpath1, body } => {
                    let inner = Cx {
                        xpath1: Some(*xpath1),
                        ..cx.clone()
                    };
                    self.walk(body, &inner, outer, copy, at, previous_atomic)
                }
                OpKind::Collation { uri, body } => {
                    let collation = crate::eval::collation_named(uri.as_deref(), cx, span)?;
                    let inner = Cx {
                        collation: Some(collation),
                        ..cx.clone()
                    };
                    self.walk(body, &inner, outer, copy, at, previous_atomic)
                }
                OpKind::Call { function, args }
                    if args.len() == 1 && is_attributes_first(function) && self.takes_lead() =>
                {
                    let open = self.lead_opens(span, &cx.scope);
                    self.walk(&args[0], cx, outer, copy, at, previous_atomic)?;
                    // The argument ends: the leading nodes are all there is.
                    self.leading_ends(copy, at)
                        .map_err(|e| placed(e, cx, outer))?;
                    self.lead_closes(open);
                    Ok(())
                }
                // `base transform with {}` gives a copy of each node of
                // `base`, and the content of a constructor copies that
                // copy. The node is copied here once instead, as the
                // two copies in turn would leave it
                // ([`Self::copied_twice`]). `xsl:copy-of` is written
                // that way.
                OpKind::TransformWith {
                    base,
                    modify,
                    copy: within,
                } if matches!(modify.kind, OpKind::Empty)
                    && within.preserve
                    && !self.frames.is_empty() =>
                {
                    let items = crate::eval::values(base, cx)?;
                    if items.iter().any(|i| !matches!(i, Item::Node(_))) {
                        return Err(DynamicError::w3c(
                            "XUTY0013",
                            "a copy source must be exactly one node",
                            base.span,
                        ));
                    }
                    let mode = self.copied_twice(cx.scope());
                    let outside = self.set_mode(mode);
                    let mut added = Ok(());
                    for item in items {
                        added = match item {
                            // An attribute a lead holds is copied when
                            // the lead ends, under the mode of that
                            // time: it is copied apart first, as it
                            // was, where that is another mode.
                            Item::Node(n)
                                if mode != outside
                                    && n.kind() == NodeKind::Attribute
                                    && self.leads != 0
                                    && self.frames.last().is_some_and(|f| f.lead.is_some()) =>
                            {
                                let copied = if cx.scope().typed_copy_clauses {
                                    deep_copy(&n, *within, cx, base.span)
                                } else {
                                    untyped_copy(&n, *within, cx, base.span)
                                };
                                copied.and_then(|n| {
                                    self.item(Item::Node(n), previous_atomic, copy, at)
                                        .map_err(|e| placed(e, cx, outer))
                                })
                            }
                            item => {
                                // The copy would have been a tree of
                                // its own.
                                urdr_xdm::Place::skip();
                                self.item(item, previous_atomic, copy, at)
                                    .map_err(|e| placed(e, cx, outer))
                            }
                        };
                        if added.is_err() {
                            break;
                        }
                    }
                    self.set_mode(outside);
                    added
                }
                OpKind::Call { function, args }
                    if args.len() == 1
                        && is_in_scope_namespaces(function)
                        && self.takes_bindings() =>
                {
                    // Under the rules of another language version the
                    // call is answered as it is anywhere else.
                    let Some(rules) = crate::functions::library_rules(function, 1, cx) else {
                        return self.items(op, cx, outer, copy, at, previous_atomic);
                    };
                    let given = crate::eval::argument(&args[0], cx)?;
                    self.bindings_of(
                        function,
                        rules,
                        given,
                        cx,
                        outer,
                        copy,
                        (span, at),
                        previous_atomic,
                    )
                }
                // A document node in the content gives its children, so
                // its content is built as the children of the open node.
                // While it is, the open node takes what a document node
                // takes: no attribute, no namespace node, and no rules of
                // a [`Lead`]. An element in it is the root of a
                // [`Region`], as one found in the content itself is.
                OpKind::DocumentConstructor {
                    content,
                    copy: within,
                    ..
                } if within.preserve && within.inherit && self.takes_document(cx.scope()) => {
                    urdr_xdm::Place::skip();
                    *previous_atomic = false;
                    self.leading_ends(copy, at)
                        .map_err(|e| placed(e, cx, outer))?;
                    let open = self.document_within_opens(cx);
                    let mut atomic = false;
                    self.walk(content, cx, &cx.scope, *within, content.span, &mut atomic)?;
                    self.document_within_closes(open);
                    Ok(())
                }
                OpKind::ElementConstructor { .. } => {
                    urdr_xdm::Place::skip();
                    *previous_atomic = false;
                    self.leading_ends(copy, at)
                        .map_err(|e| placed(e, cx, outer))?;
                    self.element(op, cx, true)
                }
                OpKind::AttributeConstructor { name, value } => {
                    urdr_xdm::Place::skip();
                    let name = lone_attribute_name(attribute_name(name, cx, span)?);
                    let value = parts(value, cx)?;
                    *previous_atomic = false;
                    match self.leading(Held::Attribute(name, value))? {
                        Some(Held::Attribute(name, value)) => self
                            .attribute(name, &value, at)
                            .map_err(|e| placed(e, cx, outer)),
                        _ => Ok(()),
                    }
                }
                OpKind::TextConstructor(e) => {
                    urdr_xdm::Place::skip();
                    match joined(e, cx)? {
                        Some(text) => {
                            *previous_atomic = false;
                            self.leading_ends(copy, at)
                                .and_then(|()| self.text(&text, at))
                                .map_err(|e| placed(e, cx, outer))
                        }
                        None => Ok(()),
                    }
                }
                OpKind::CommentConstructor(e) => {
                    urdr_xdm::Place::skip();
                    let text = comment(e, cx)?;
                    *previous_atomic = false;
                    self.leading_ends(copy, at)
                        .and_then(|()| self.count(text.len(), at))
                        .and_then(|()| {
                            self.started();
                            self.tree.comment(&text).map_err(|e| xml_error(&e, at))
                        })
                        .map_err(|e| placed(e, cx, outer))
                }
                OpKind::PiConstructor { target, value } => {
                    urdr_xdm::Place::skip();
                    let (target, data) = pi(target, value, cx, span)?;
                    *previous_atomic = false;
                    self.leading_ends(copy, at)
                        .and_then(|()| self.count(data.len(), at))
                        .and_then(|()| {
                            self.started();
                            self.tree
                                .processing_instruction(&target, &data)
                                .map_err(|e| xml_error(&e, at))
                        })
                        .map_err(|e| placed(e, cx, outer))
                }
                OpKind::NamespaceConstructor { prefix, uri } => {
                    urdr_xdm::Place::skip();
                    let (prefix, uri) = namespace(prefix, uri, cx, span)?;
                    *previous_atomic = false;
                    match self.leading(Held::Namespace(prefix, uri))? {
                        Some(Held::Namespace(prefix, uri)) => self
                            .namespace(&prefix, &uri, at)
                            .map_err(|e| placed(e, cx, outer)),
                        _ => Ok(()),
                    }
                }
                OpKind::UserCall { function, args } if self.walks_into(*function, cx) => self.call(
                    *function,
                    args,
                    cx,
                    outer,
                    copy,
                    (span, at),
                    previous_atomic,
                ),
                OpKind::DynamicCall { function, args } => {
                    self.dynamic_call(function, args, cx, outer, copy, (span, at), previous_atomic)
                }
                _ => self.items(op, cx, outer, copy, at, previous_atomic),
            };
        }
    }

    /// Whether a call of declared function number `function` is walked
    /// through: its body is one of the operators [`Self::walk`] does
    /// more for than evaluate it, it runs under this builder's
    /// construction mode, and the call has nothing to do with the result
    /// but to hand it on: no declared result type to convert it to, no
    /// memo to keep it in, and no updates.
    pub(crate) fn walks_into(&self, function: usize, cx: &Cx<'_>) -> bool {
        cx.q.functions
            .get(function)
            .is_some_and(|f| may_walk_into(f) && self.builds_as(&cx.q.scope))
    }

    /// Adds the result of a call of declared function number `function`
    /// ([`Self::walks_into`]) by walking its body: the arguments in
    /// order, each computed before the body runs, the nesting limit and
    /// the conversion of the arguments as [`crate::functions`] has them
    /// for any call. `spans` are the place of the call and the place of
    /// the enclosed expression it is in.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn call(
        &mut self,
        function: usize,
        args: &[Op],
        cx: &Cx<'_>,
        outer: &Outer,
        copy: CopyNamespaces,
        (span, at): (Span, Span),
        previous_atomic: &mut bool,
    ) -> R<()> {
        if cx.q.functions[function].body.is_none() {
            return Ok(());
        }
        let args = args
            .iter()
            .map(|a| crate::eval::argument(a, cx))
            .collect::<R<Vec<_>>>()?;
        self.given(function, args, cx, outer, copy, (span, at), previous_atomic)
    }

    /// [`Self::call`] once the arguments are computed, for a caller that
    /// computed them from steps ([`crate::building`]). A body that runs
    /// from its steps ([`crate::prepared`]) is built from them.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn call_given(
        &mut self,
        function: usize,
        args: Vec<urdr_xdm::Sequence>,
        cx: &Cx<'_>,
        outer: &Outer,
        copy: CopyNamespaces,
        spans: (Span, Span),
        previous_atomic: &mut bool,
    ) -> R<()> {
        self.given(function, args, cx, outer, copy, spans, previous_atomic)
    }

    /// What [`Self::call`] and [`Self::call_given`] do with the
    /// arguments. It is part of its caller, so that a body walked the
    /// old way is one call away from the one who walks into it, as it
    /// was before there were steps: a level of recursion through the
    /// content of a constructor then takes no more of the stack than it
    /// did.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn given(
        &mut self,
        function: usize,
        args: Vec<urdr_xdm::Sequence>,
        cx: &Cx<'_>,
        outer: &Outer,
        copy: CopyNamespaces,
        (span, at): (Span, Span),
        previous_atomic: &mut bool,
    ) -> R<()> {
        let f = &cx.q.functions[function];
        let Some(body) = f.body.as_deref() else {
            return Ok(());
        };
        if crate::prepared::runs(cx.q.ctx)
            && args.len() == f.params.len()
            && let Some(prepared) = crate::prepared::body(f, &cx.q.functions)
            && prepared.runs()
        {
            let walk = crate::building::Walk { outer, copy, at };
            return self.call_prepared(f, prepared, args, cx, &walk, span, previous_atomic);
        }
        let (_depth, inner) = crate::functions::enter_declared(f, args, cx, span)?;
        self.walk(body, &inner, outer, copy, at, previous_atomic)
    }

    /// Builds the prepared body `prepared` of `f` for a call with `args`
    /// from a caller that does not run from steps itself.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn call_prepared(
        &mut self,
        f: &urdr_xq_plan::UserFunction,
        prepared: &crate::steps::Body,
        mut args: Vec<urdr_xdm::Sequence>,
        cx: &Cx<'_>,
        walk: &crate::building::Walk<'_>,
        span: Span,
        previous_atomic: &mut bool,
    ) -> R<()> {
        let _depth = cx.q.enter(span)?;
        // Every call is a chance to stop a long-running query.
        cx.q.ctx.interrupt.check(span)?;
        for (p, value) in f.params.iter().zip(args.iter_mut()) {
            *value = crate::functions::parameter(p, std::mem::take(value), cx, span)?;
        }
        let frames = cx.q.spare.frames(args, prepared.places);
        let inner = crate::functions::body_context(cx, crate::eval::Env::default());
        let mut run = crate::prepared::Run::new(inner, frames);
        run.build(&prepared.root, self, walk, previous_atomic)?;
        cx.q.spare.keep(run.frame);
        Ok(())
    }

    /// Adds the result of the dynamic function call `function(args)`.
    /// Where the function item is a named reference to a declared
    /// function that [`Self::walks_into`] holds for (as the entries of a
    /// stylesheet's table of template rules are), its body is walked as
    /// for a call by name ([`Self::call`]). Any other item is called as
    /// [`crate::functions::dynamic_call`] calls it, and the items of the
    /// result are added.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn dynamic_call(
        &mut self,
        function: &Op,
        args: &[Op],
        cx: &Cx<'_>,
        outer: &Outer,
        copy: CopyNamespaces,
        (span, at): (Span, Span),
        previous_atomic: &mut bool,
    ) -> R<()> {
        let f = crate::functions::called(function, cx, span)?;
        if let Some(i) = crate::functions::declared(&f, args.len(), cx)
            && self.walks_into(i, cx)
        {
            return self.call(i, args, cx, outer, copy, (span, at), previous_atomic);
        }
        let args = args
            .iter()
            .map(|a| crate::eval::values(a, cx))
            .collect::<R<Vec<_>>>()?;
        for item in crate::functions::apply(&f, args, cx, span)? {
            self.item(item, previous_atomic, copy, at)
                .map_err(|e| placed(e, cx, outer))?;
        }
        Ok(())
    }

    /// Whether a call of `urdr:in-scope-namespaces` in the content gives
    /// its bindings straight to the open node ([`Self::bindings_of`]):
    /// there is an open node.
    pub(crate) fn takes_bindings(&self) -> bool {
        !self.frames.is_empty()
    }

    /// Adds what `urdr:in-scope-namespaces` gives for `given`, its one
    /// argument, as [`Self::item`] adds the namespace nodes of its value
    /// one by one. This is how `xsl:copy` gives an element the namespaces
    /// of the one it copies, so it runs once for every element an
    /// identity transformation writes.
    ///
    /// For an element the nodes are not made: each binding goes where
    /// its node would go, in the same order and with the same errors.
    /// Anything else, and a function whose `rules` do more than keep the
    /// argument, the function library answers, as it does for a call
    /// that is not built here.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bindings_of(
        &mut self,
        function: &urdr_xq_functions::BuiltinFunction,
        rules: Option<&[crate::functions::ArgumentRule]>,
        given: urdr_xdm::Sequence,
        cx: &Cx<'_>,
        outer: &Outer,
        copy: CopyNamespaces,
        (span, at): (Span, Span),
        previous_atomic: &mut bool,
    ) -> R<()> {
        let kept = rules
            .unwrap_or_default()
            .iter()
            .all(|r| matches!(r, crate::functions::ArgumentRule::Keep));
        let element = match given.as_slice() {
            [Item::Node(n)] if kept && n.kind() == NodeKind::Element => Some(n),
            _ => None,
        };
        let Some(element) = element else {
            let nodes = crate::functions::library_given(function, rules, &mut [given], cx, span)?;
            for node in nodes.iter() {
                self.item(node.clone(), previous_atomic, copy, at)
                    .map_err(|e| placed(e, cx, outer))?;
            }
            return Ok(());
        };
        cx.q.ctx.interrupt.check(span)?;
        // Each binding as the tree has it: no list of them is built.
        let mut failed = None;
        element.each_declared_namespace(&mut |prefix, uri| {
            *previous_atomic = false;
            match self.binding(prefix, uri, at) {
                Ok(()) => true,
                Err(e) => {
                    failed = Some(e);
                    false
                }
            }
        });
        match failed {
            Some(e) => Err(placed(e, cx, outer)),
            None => Ok(()),
        }
    }

    /// Adds the binding of a namespace node that came as an item of the
    /// content, as [`Self::item`] adds the node: held if the open element
    /// is under a [`Lead`] that still holds its leading nodes, and added
    /// now otherwise.
    fn binding(&mut self, prefix: &str, uri: &str, span: Span) -> R<()> {
        if self.leads != 0
            && let Some(held) = self
                .frames
                .last_mut()
                .and_then(|f| f.lead.as_mut())
                .and_then(|l| l.held.as_mut())
        {
            held.push(Held::Namespace(prefix.to_owned(), uri.to_owned()));
            return Ok(());
        }
        self.namespace(prefix, uri, span)
    }

    /// Whether the argument of `urdr:attributes-first`, called where the
    /// open node takes content, is built straight into that node under a
    /// [`Lead`]: the node is an element and is under no `Lead` yet.
    pub(crate) fn takes_lead(&self) -> bool {
        self.frames
            .last()
            .is_some_and(|f| f.lead.is_none() && !f.document)
    }

    /// Puts the open element ([`Self::takes_lead`]) under a [`Lead`] for
    /// a call of `urdr:attributes-first` written at `span`, in code that
    /// runs in the static context `scope`. What it returns goes to
    /// [`Self::lead_closes`] when the argument is built and
    /// [`Self::leading_ends`] has been told.
    pub(crate) fn lead_opens(&mut self, span: Span, scope: &Outer) -> usize {
        if let Some(f) = self.frames.last_mut() {
            f.lead = Some(Box::new(Lead {
                held: Some(Vec::new()),
                span,
                scope: scope.clone(),
            }));
        }
        self.leads += 1;
        self.frames.len().saturating_sub(1)
    }

    /// Ends the [`Lead`] that [`Self::lead_opens`] began.
    pub(crate) fn lead_closes(&mut self, open: usize) {
        if let Some(f) = self.frames.get_mut(open) {
            f.lead = None;
        }
        self.leads -= 1;
    }

    /// [`Self::leading`] for a constructed attribute: its name and value
    /// to add now, or nothing when a [`Lead`] holds it.
    pub(crate) fn leading_attribute(
        &mut self,
        name: QName,
        value: String,
    ) -> R<Option<(QName, String)>> {
        Ok(match self.leading(Held::Attribute(name, value))? {
            Some(Held::Attribute(name, value)) => Some((name, value)),
            _ => None,
        })
    }

    /// The attribute `name` with the value `value` as a tree of its own,
    /// in a builder that has built nothing: what [`construct`] makes of
    /// an attribute constructor.
    pub(crate) fn attribute_alone(mut self, name: QName, value: &str, span: Span) -> R<Item> {
        let value = xml_id_value(&name, value);
        self.tree
            .attribute(name, &value)
            .map_err(|e| xml_error(&e, span))?;
        self.finished(&mut Vec::new(), span)
    }

    /// A text node of `text` as a tree of its own, in a builder that has
    /// built nothing: what [`construct`] makes of a text constructor.
    pub(crate) fn text_alone(mut self, text: &str, span: Span) -> R<Item> {
        self.tree.text_root(text).map_err(|e| xml_error(&e, span))?;
        self.finished(&mut Vec::new(), span)
    }

    /// Holds `node`, an attribute or namespace node that came as an item
    /// of the content, if the open element is under a [`Lead`] that has
    /// seen only such nodes, and gives it back to be added now otherwise.
    ///
    /// # Errors
    /// `XTDE0410` for an attribute after another item under a [`Lead`].
    #[inline]
    fn leading(&mut self, node: Held) -> R<Option<Held>> {
        if self.leads == 0 {
            return Ok(Some(node));
        }
        self.held(node)
    }

    /// [`Self::leading`] when some open element is under a [`Lead`].
    #[inline(never)]
    fn held(&mut self, node: Held) -> R<Option<Held>> {
        let Some(lead) = self.frames.last_mut().and_then(|f| f.lead.as_mut()) else {
            return Ok(Some(node));
        };
        match &mut lead.held {
            Some(held) => {
                held.push(node);
                Ok(None)
            }
            None if matches!(node, Held::Namespace(..))
                || matches!(&node, Held::Node(n) if n.kind() == NodeKind::Namespace) =>
            {
                Ok(Some(node))
            }
            None => Err(DynamicError::w3c(
                "XTDE0410",
                "an attribute is added to an element after its other content",
                lead.span,
            )
            .raised_in(lead.scope.as_ref().and_then(|s| s.module.as_ref()))),
        }
    }

    /// An item other than an attribute or namespace node comes, or the
    /// content ends: under a [`Lead`], the leading nodes it holds are
    /// added, without the attributes a later one of them replaces.
    #[inline]
    pub(crate) fn leading_ends(&mut self, copy: CopyNamespaces, at: Span) -> R<()> {
        if self.leads == 0 {
            return Ok(());
        }
        self.release(copy, at)
    }

    /// [`Self::leading_ends`] when some open element is under a [`Lead`].
    #[inline(never)]
    fn release(&mut self, copy: CopyNamespaces, at: Span) -> R<()> {
        let Some(held) = self
            .frames
            .last_mut()
            .and_then(|f| f.lead.as_mut())
            .and_then(|l| l.held.take())
        else {
            return Ok(());
        };
        let names: Vec<Option<QName>> = held.iter().map(Held::attribute).collect();
        for (p, node) in held.into_iter().enumerate() {
            if names[p].is_some() && names[p + 1..].contains(&names[p]) {
                continue;
            }
            match node {
                Held::Attribute(name, value) => self.attribute(name, &value, at)?,
                Held::Namespace(prefix, uri) => self.namespace(&prefix, &uri, at)?,
                Held::Node(n) => self.copy(n.tree().as_ref(), n.key(), copy, at)?,
            }
        }
        Ok(())
    }

    /// Adds one item of an enclosed expression's value. Adjacent atomic
    /// values are joined with a space.
    #[inline]
    pub(crate) fn item(
        &mut self,
        item: Item,
        previous_atomic: &mut bool,
        copy: CopyNamespaces,
        span: Span,
    ) -> R<()> {
        if self.leads != 0 && self.frames.last().is_some_and(|f| f.lead.is_some()) {
            match item {
                Item::Node(n) if matches!(n.kind(), NodeKind::Attribute | NodeKind::Namespace) => {
                    *previous_atomic = false;
                    return match self.leading(Held::Node(n))? {
                        Some(Held::Node(n)) => self.copy(n.tree().as_ref(), n.key(), copy, span),
                        _ => Ok(()),
                    };
                }
                _ => self.leading_ends(copy, span)?,
            }
        }
        // A rising map leaves the content of the elements it is in; one
        // that would pass a document node on its way is content of that
        // document, which cannot hold it.
        if let (Item::Map(m), Some(key)) = (&item, &self.rising)
            && !self.frames.is_empty()
            && self.frames.iter().all(|f| !f.document)
            && m.contains_key(&AtomicValue::string(Arc::clone(key)))
        {
            self.risen.push(item);
            return Ok(());
        }
        self.member(item, previous_atomic, copy, span)
    }

    /// [`Self::item`] for an item that is not under a [`Lead`]: the
    /// member of an array is not an item of the content.
    fn member(
        &mut self,
        item: Item,
        previous_atomic: &mut bool,
        copy: CopyNamespaces,
        span: Span,
    ) -> R<()> {
        match item {
            Item::Atomic(a) => {
                if *previous_atomic {
                    self.text(" ", span)?;
                }
                *previous_atomic = true;
                self.text(&atomic_string(&a), span)
            }
            Item::Array(a) => {
                for member in a.members() {
                    for i in member.iter() {
                        self.member(i.clone(), previous_atomic, copy, span)?;
                    }
                }
                Ok(())
            }
            // Among the items of a result tree it is the error of
            // sequence normalization (Serialization 3.1, section 2).
            Item::Map(_) | Item::Function(_) if self.result && self.frames.len() == 1 => {
                Err(DynamicError::w3c(
                    "SENR0001",
                    "a function item or map cannot be in a result tree",
                    span,
                ))
            }
            Item::Map(_) | Item::Function(_) => Err(DynamicError::w3c(
                "XQTY0105",
                "a function item or map cannot be the content of a node",
                span,
            )),
            Item::Node(n) => {
                *previous_atomic = false;
                self.copy(n.tree().as_ref(), n.key(), copy, span)
            }
        }
    }

    /// Copies a node, and everything below it, into the open node. A
    /// document node is replaced by its children.
    fn copy(
        &mut self,
        tree: &dyn TreeSource,
        node: NodeKey,
        copy: CopyNamespaces,
        span: Span,
    ) -> R<()> {
        match tree.kind(node) {
            NodeKind::Attribute => {
                let Some(name) = tree.name(node) else {
                    return Ok(());
                };
                self.attribute(name, &value_of(tree, node), span)?;
                // An attribute copied on its own has no namespaces with it.
                let k = self.tree.last_key();
                self.keep(tree, node, k, false, span)
            }
            NodeKind::Namespace => {
                let prefix = tree.name(node).map(|n| n.local_name().to_owned());
                self.namespace(prefix.as_deref().unwrap_or(""), &value_of(tree, node), span)
            }
            NodeKind::Text => self.copy_text(tree, node, span),
            NodeKind::Comment | NodeKind::ProcessingInstruction => self.leaf(tree, node, span),
            NodeKind::Document | NodeKind::Element => {
                // The namespaces the copies below the copied node may
                // inherit: the new parent's, under `inherit`.
                let target: Vec<Binding> = if copy.inherit {
                    self.scope().to_vec()
                } else {
                    Vec::new()
                };
                // Walk the subtree without recursion: `open` holds the
                // source elements being copied.
                let mut open: Vec<NodeKey> = Vec::new();
                let mut next = if tree.kind(node) == NodeKind::Element {
                    self.open_copy(tree, node, copy, None, false, span)?;
                    open.push(node);
                    tree.first_child(node)
                } else {
                    tree.first_child(node)
                };
                loop {
                    match next {
                        Some(k) => match tree.kind(k) {
                            NodeKind::Element => {
                                let below = !open.is_empty();
                                self.open_copy(tree, k, copy, Some(&target), below, span)?;
                                open.push(k);
                                next = tree.first_child(k);
                            }
                            NodeKind::Text => {
                                self.copy_text(tree, k, span)?;
                                next = tree.next_sibling(k);
                            }
                            _ => {
                                self.leaf(tree, k, span)?;
                                next = tree.next_sibling(k);
                            }
                        },
                        None => {
                            let Some(k) = open.pop() else {
                                return Ok(());
                            };
                            self.end(span)?;
                            if open.is_empty() && k == node {
                                return Ok(());
                            }
                            next = tree.next_sibling(k);
                        }
                    }
                }
            }
        }
    }

    fn leaf(&mut self, tree: &dyn TreeSource, node: NodeKey, span: Span) -> R<()> {
        let value = value_of(tree, node);
        self.count(value.len(), span)?;
        self.started();
        let r = if tree.kind(node) == NodeKind::Comment {
            self.tree.comment(&value)
        } else {
            let target = tree.name(node).map(|n| n.local_name().to_owned());
            self.tree
                .processing_instruction(target.as_deref().unwrap_or(""), &value)
        };
        r.map_err(|e| xml_error(&e, span))
    }

    /// Opens a copy of a source element with its attributes. `target` is
    /// `None` for the copied node itself, and for an element below it the
    /// namespaces it may inherit from the new parent of the copied node.
    /// `below` says that the element's parent is an element being copied
    /// too, whose copy is the open element.
    ///
    /// Such an element that declares no namespace of its own
    /// ([`TreeSource::declares_namespaces`]) has the namespaces of its
    /// parent. Under `preserve` the copy of the parent has them all, bound
    /// as in the source, and none besides that the element would have to
    /// undeclare: what the parent's copy inherited from the new parent of
    /// the copied node its children inherit as well, and what they must
    /// not inherit (`no-inherit`) the parent's copy undeclared already.
    /// So the element needs no declaration, and its namespaces are not
    /// asked for: collecting them walks up the source tree and makes a
    /// list, for every element copied. (This holds for a source whose
    /// names use only prefixes that are bound where they stand, which
    /// every tree is.)
    fn open_copy(
        &mut self,
        tree: &dyn TreeSource,
        node: NodeKey,
        copy: CopyNamespaces,
        target: Option<&[Binding]>,
        below: bool,
        span: Span,
    ) -> R<()> {
        let Some(name) = tree.name(node) else {
            return Ok(());
        };
        if below && copy.preserve && !tree.declares_namespaces(node) {
            self.start_element(name, Vec::new(), span)?;
            return self.copy_attributes(tree, node, copy, span);
        }
        let mut own = Vec::new();
        let source = if copy.preserve {
            tree.in_scope_namespaces(node)
        } else {
            Vec::new()
        };
        let scope = self.scope();
        for (p, u) in &source {
            if &**p != "xml" && !same(lookup(scope, p).unwrap_or(""), u) {
                own.push((Arc::clone(p), Arc::clone(u)));
            }
        }
        // Bindings of the new parent the copy does not get: under
        // `no-inherit`, every one the source element lacks; below the
        // copied node, those that come from its copied ancestors rather
        // than from the new parent of the copy (XQuery 3.1, section
        // 3.9.1.3, rule 1e). They are undeclared, or bound back to the
        // new parent's namespace, except prefixes the element's names use,
        // which namespace fixup binds.
        let mut dropped: Vec<Binding> = Vec::new();
        if target.is_some() || !copy.inherit {
            for (p, u) in scope {
                if &**p == "xml" || u.is_empty() || source.iter().any(|(q, _)| q == p) {
                    continue;
                }
                let replacement = match target.and_then(|t| lookup(t, p)) {
                    Some(t) if t == &**u => continue,
                    Some(t) => Arc::from(t),
                    None => Arc::from(""),
                };
                dropped.push((Arc::clone(p), replacement));
            }
        }
        if !dropped.is_empty() {
            let mut used = vec![name.prefix().unwrap_or("").to_owned()];
            let mut a = tree.first_attribute(node);
            while let Some(k) = a {
                if let Some(p) = tree.name(k).as_ref().and_then(QName::prefix) {
                    used.push(p.to_owned());
                }
                a = tree.next_attribute(k);
            }
            own.extend(
                dropped
                    .into_iter()
                    .filter(|(p, _)| !used.iter().any(|q| q == &**p)),
            );
        }
        self.start_element(name, own, span)?;
        self.copy_attributes(tree, node, copy, span)
    }

    /// The second half of [`Self::open_copy`]: the type of the element
    /// that was opened, and its attributes.
    fn copy_attributes(
        &mut self,
        tree: &dyn TreeSource,
        node: NodeKey,
        copy: CopyNamespaces,
        span: Span,
    ) -> R<()> {
        let element = self.tree.open_key();
        self.keep(tree, node, element, copy.preserve, span)?;
        let mut a = tree.first_attribute(node);
        while let Some(k) = a {
            if let Some(name) = tree.name(k) {
                self.attribute(name, &value_of(tree, k), span)?;
                let copied = self.tree.last_key();
                self.keep(tree, k, copied, copy.preserve, span)?;
            }
            a = tree.next_attribute(k);
        }
        Ok(())
    }
}

/// The string value of a node, lent by a tree that keeps it as one
/// string, so that a copy of a text node or an attribute does not make
/// the string twice.
fn value_of(tree: &dyn TreeSource, node: NodeKey) -> std::borrow::Cow<'_, str> {
    match tree.string_value_ref(node) {
        Some(value) => std::borrow::Cow::Borrowed(value),
        None => std::borrow::Cow::Owned(tree.string_value(node)),
    }
}

/// The value of an attribute named `name`: an `xml:id` value has its
/// whitespace collapsed (xml:id 1.0, section 4).
fn xml_id_value<'v>(name: &QName, value: &'v str) -> std::borrow::Cow<'v, str> {
    if name.namespace() == Some(XML_NS) && name.local_name() == "id" {
        value
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .into()
    } else {
        value.into()
    }
}

/// The string form of an atomic value.
pub(crate) fn atomic_string(a: &AtomicValue) -> String {
    match a.payload() {
        Payload::String(s) => s.to_string(),
        _ => urdr_xsd_types::to_string(a),
    }
}

/// The atomized value of `op` with items joined by spaces; `None` for the
/// empty sequence.
pub(crate) fn joined(op: &Op, cx: &Cx<'_>) -> R<Option<String>> {
    let atoms = atomize_all(eval(op, cx.clone()), op.span)?;
    Ok(joined_atoms(&atoms))
}

/// The atomic values `atoms` as text, joined by spaces; `None` for no
/// value.
#[inline]
pub(crate) fn joined_atoms(atoms: &[AtomicValue]) -> Option<String> {
    match atoms {
        [] => None,
        // The commonest value by far: nothing to join.
        [one] => Some(atomic_string(one)),
        _ => Some(
            atoms
                .iter()
                .map(atomic_string)
                .collect::<Vec<_>>()
                .join(" "),
        ),
    }
}

/// An attribute value: the parts concatenated.
fn parts(value: &[Op], cx: &Cx<'_>) -> R<String> {
    let mut out = String::new();
    for p in value {
        if let Some(s) = joined(p, cx)? {
            out.push_str(&s);
        }
    }
    Ok(out)
}

fn comment(op: &Op, cx: &Cx<'_>) -> R<String> {
    let text = joined(op, cx)?.unwrap_or_default();
    if text.contains("--") || text.ends_with('-') {
        return Err(DynamicError::w3c(
            "XQDY0072",
            "a comment cannot contain '--' or end with '-'",
            op.span,
        ));
    }
    Ok(text)
}

/// The target and data of a processing instruction.
fn pi(target: &NodeName, value: &Op, cx: &Cx<'_>, span: Span) -> R<(String, String)> {
    let target = match target {
        NodeName::Static(q) => q.local_name().to_owned(),
        NodeName::Computed { expr, .. } => {
            let a = single_name_value(expr, cx)?;
            if !is_stringish(&a) {
                return Err(DynamicError::w3c(
                    "XPTY0004",
                    "the target of a processing instruction must be a string",
                    span,
                ));
            }
            let s = atomic_string(&a).trim().to_owned();
            if !is_ncname(&s) {
                return Err(DynamicError::w3c(
                    "XQDY0041",
                    format!("'{s}' is not a valid processing-instruction target"),
                    span,
                ));
            }
            s
        }
    };
    if target.eq_ignore_ascii_case("xml") {
        return Err(DynamicError::w3c(
            "XQDY0064",
            "a processing instruction cannot be named 'xml'",
            span,
        ));
    }
    let data = joined(value, cx)?.unwrap_or_default();
    let data = data.trim_start_matches([' ', '\t', '\n', '\r']).to_owned();
    if data.contains("?>") {
        return Err(DynamicError::w3c(
            "XQDY0026",
            "a processing instruction cannot contain '?>'",
            span,
        ));
    }
    Ok((target, data))
}

/// The prefix and URI of a namespace node.
fn namespace(prefix: &NodeName, uri: &Op, cx: &Cx<'_>, span: Span) -> R<(String, String)> {
    let prefix = match prefix {
        NodeName::Static(q) => q.local_name().to_owned(),
        NodeName::Computed { expr, .. } => {
            let atoms = atomize_all(eval(expr, cx.clone()), expr.span)?;
            match atoms.as_slice() {
                [] => String::new(),
                [a] if is_stringish(a) => {
                    let s = atomic_string(a).trim().to_owned();
                    if !s.is_empty() && !is_ncname(&s) {
                        return Err(DynamicError::w3c(
                            "XQDY0074",
                            format!("'{s}' is not a valid namespace prefix"),
                            span,
                        ));
                    }
                    s
                }
                _ => {
                    return Err(DynamicError::w3c(
                        "XPTY0004",
                        "a namespace prefix must be a single string",
                        span,
                    ));
                }
            }
        }
    };
    let uri = joined(uri, cx)?.unwrap_or_default();
    if prefix == "xmlns"
        || uri == XMLNS_NS
        || (prefix == "xml") != (uri == XML_NS)
        || uri.is_empty()
    {
        return Err(DynamicError::w3c(
            "XQDY0101",
            format!("the prefix '{prefix}' cannot be bound to '{uri}'"),
            span,
        ));
    }
    Ok((prefix, uri))
}

fn is_stringish(a: &AtomicValue) -> bool {
    matches!(
        a.type_annotation().primitive(),
        AtomicType::String | AtomicType::UntypedAtomic
    )
}

/// The single atomic value of a computed name.
fn single_name_value(expr: &Op, cx: &Cx<'_>) -> R<AtomicValue> {
    let mut atoms = atomize_all(eval(expr, cx.clone()), expr.span)?;
    if atoms.len() != 1 {
        return Err(DynamicError::w3c(
            "XPTY0004",
            "a computed name must be a single atomic value",
            expr.span,
        ));
    }
    Ok(atoms.remove(0))
}

/// Resolves a computed name. Strings are lexical QNames; an unprefixed
/// one takes the namespace bound to the empty prefix, if any.
fn resolve(name: &NodeName, cx: &Cx<'_>, span: Span) -> R<QName> {
    match name {
        NodeName::Static(q) => Ok(q.clone()),
        NodeName::Computed { expr, namespaces } => resolve_computed(expr, namespaces, cx, span),
    }
}

/// Resolves the value of `expr` as a computed name against `namespaces`.
fn resolve_computed(expr: &Op, namespaces: &[Binding], cx: &Cx<'_>, span: Span) -> R<QName> {
    let a = single_name_value(expr, cx)?;
    if let Payload::QName(q) = a.payload() {
        return Ok(q.clone());
    }
    if !is_stringish(&a) {
        return Err(DynamicError::w3c(
            "XPTY0004",
            "a computed name must be a QName or a string",
            span,
        ));
    }
    let s = atomic_string(&a);
    let s = s.trim();
    let invalid =
        || DynamicError::w3c("XQDY0074", format!("'{s}' is not a valid QName here"), span);
    // An EQName, `Q{uri}local` (XQuery 3.1, section 3.9.3.1); whitespace in
    // the URI is collapsed as in a URI literal.
    if let Some((uri, local)) = s.strip_prefix("Q{").and_then(|r| r.split_once('}')) {
        if !is_ncname(local) || uri.contains('{') {
            return Err(invalid());
        }
        let uri = uri.split_whitespace().collect::<Vec<_>>().join(" ");
        return Ok(QName::new(
            Some(uri.as_str()).filter(|u| !u.is_empty()),
            None,
            local,
        ));
    }
    let (prefix, local) = match s.split_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, s),
    };
    if !is_ncname(local) || prefix.is_some_and(|p| !is_ncname(p)) {
        return Err(invalid());
    }
    let uri = match prefix {
        Some(p) => Some(lookup(namespaces, p).ok_or_else(invalid)?),
        None => lookup(namespaces, "").filter(|u| !u.is_empty()),
    };
    Ok(QName::new(uri, prefix, local))
}

fn element_name(name: &NodeName, cx: &Cx<'_>, span: Span) -> R<QName> {
    checked_element_name(resolve(name, cx, span)?, span)
}

fn checked_element_name(q: QName, span: Span) -> R<QName> {
    let prefix = q.prefix().unwrap_or("");
    let uri = q.namespace().unwrap_or("");
    if prefix == "xmlns" || uri == XMLNS_NS || (prefix == "xml") != (uri == XML_NS) {
        return Err(DynamicError::w3c(
            "XQDY0096",
            format!("{q} cannot name an element"),
            span,
        ));
    }
    Ok(q)
}

pub(crate) fn attribute_name(name: &NodeName, cx: &Cx<'_>, span: Span) -> R<QName> {
    checked_attribute_name(resolve(name, cx, span)?, span)
}

fn checked_attribute_name(q: QName, span: Span) -> R<QName> {
    let prefix = q.prefix().unwrap_or("");
    let uri = q.namespace().unwrap_or("");
    if prefix == "xmlns"
        || uri == XMLNS_NS
        || (uri.is_empty() && q.local_name() == "xmlns")
        || (prefix == "xml" && uri != XML_NS)
        || (uri == XML_NS && !prefix.is_empty() && prefix != "xml")
    {
        return Err(DynamicError::w3c(
            "XQDY0044",
            format!("{q} cannot name an attribute"),
            span,
        ));
    }
    if uri == XML_NS && prefix.is_empty() {
        return Ok(QName::new(Some(XML_NS), Some("xml"), q.local_name()));
    }
    Ok(q)
}

/// The start of the message of the `XPTY0004` error for an attribute or
/// namespace node in the content of a document node, which XSLT reports
/// as `XTDE0420`.
pub const DOCUMENT_CONTENT: &str = "a document node cannot have";

/// The start of the message of `XPTY0004` for an attribute or namespace
/// node among the items [`crate::evaluate_to_document`] builds its
/// document node from.
pub const RESULT_CONTENT: &str = "the document node of a result cannot have";

/// The start of the message of the `XQDY0102` error for a default
/// namespace given to an element in no namespace, which XSLT reports as
/// `XTDE0440`.
pub const NO_NAMESPACE_DEFAULT: &str = "a namespace node declares the default namespace";

/// A parentless deep copy of `node`, as `copy $v := node` makes (XQuery
/// Update 3.0, section 5.6): an element keeps its in-scope namespaces
/// under `copy-namespaces preserve`, only those its names use under
/// `no-preserve`; a document node keeps its children.
pub(crate) fn deep_copy(
    node: &NodeHandle,
    copy: CopyNamespaces,
    cx: &Cx<'_>,
    span: Span,
) -> R<NodeHandle> {
    let scope = cx.scope();
    copy_node(
        node,
        copy,
        !scope.construction_strip,
        scope.strip_keeps_ids,
        cx,
        span,
    )
}

/// [`deep_copy`] without type annotations, whatever the construction
/// mode: the copy that validation annotates afresh.
pub(crate) fn untyped_copy(
    node: &NodeHandle,
    copy: CopyNamespaces,
    cx: &Cx<'_>,
    span: Span,
) -> R<NodeHandle> {
    copy_node(node, copy, false, false, cx, span)
}

/// The unparsed entities of the document `node`, for a copy of it.
fn entities_of(node: &NodeHandle) -> Vec<urdr_xml_parse::doctype::UnparsedEntity> {
    node.unparsed_entities()
        .into_iter()
        .map(
            |(name, (system_id, public_id))| urdr_xml_parse::doctype::UnparsedEntity {
                name: name.to_string(),
                system_id: system_id.to_string(),
                public_id: public_id.map(|p| p.to_string()),
            },
        )
        .collect()
}

fn copy_node(
    node: &NodeHandle,
    copy: CopyNamespaces,
    keep_types: bool,
    keep_ids: bool,
    cx: &Cx<'_>,
    span: Span,
) -> R<NodeHandle> {
    let mut b = Builder::new(cx, span)?;
    b.preserve = keep_types;
    b.keep_ids = keep_ids;
    let tree = node.tree().as_ref();
    let key = node.key();
    match node.kind() {
        NodeKind::Document => {
            // The copy keeps the document's unparsed entities.
            b.tree.unparsed_entities(entities_of(node));
            b.tree.start_document().map_err(|e| xml_error(&e, span))?;
            b.frames.push(Frame::document());
            b.copy(tree, key, copy, span)?;
            b.end(span)?;
        }
        NodeKind::Element | NodeKind::Comment | NodeKind::ProcessingInstruction => {
            b.copy(tree, key, copy, span)?;
        }
        NodeKind::Attribute => {
            let Some(name) = node.name() else {
                return Ok(node.clone());
            };
            let value = node.string_value();
            b.count(value.len(), span)?;
            b.tree
                .attribute(name, &value)
                .map_err(|e| xml_error(&e, span))?;
            // The copy keeps the type and typed value of the original.
            let copied = b.tree.last_key();
            b.keep(tree, key, copied, true, span)?;
        }
        NodeKind::Text => {
            let value = node.string_value();
            b.count(value.len(), span)?;
            let r = if node.escaping_disabled() {
                b.tree.text_root_unescaped(&value)
            } else {
                b.tree.text_root(&value)
            };
            r.map_err(|e| xml_error(&e, span))?;
        }
        NodeKind::Namespace => {
            let prefix = node.name().map(|n| n.local_name().to_owned());
            b.tree
                .namespace(prefix.as_deref().unwrap_or(""), &node.string_value())
                .map_err(|e| xml_error(&e, span))?;
        }
    }
    // A copied document or element keeps the base URI of the original
    // (XSLT 3.0, section 11.9.1).
    if matches!(node.kind(), NodeKind::Document | NodeKind::Element) {
        if let Some(base) = tree.base_uri(key) {
            b.tree.copied_base_uri(&base);
        }
    }
    // Under `construction preserve` the copy keeps the types of the
    // original's nodes.
    let types = std::mem::take(&mut b.types);
    let tree = b
        .tree
        .finish_marked(b.mark.take())
        .map_err(|e| xml_error(&e, span))?;
    if types.constructed.is_empty() && types.copied.is_empty() {
        return Ok(tree.root_handle());
    }
    let root = tree.root();
    let preserved: Arc<dyn TreeSource> = Arc::new(PreservedTree::new(tree, types));
    Ok(NodeHandle::new(preserved, root))
}

/// The nodes an `insert` or `replace` expression's source makes (XQuery
/// Update 3.0, sections 5.1 and 5.3): copies of its attribute nodes, and
/// its other items processed as the content of an element constructor
/// (atomic values become text, adjacent text is merged, a document node
/// gives its children).
pub(crate) struct UpdateContent {
    /// The attribute nodes, copied.
    pub(crate) attributes: Vec<NodeHandle>,
    /// The other nodes, copied.
    pub(crate) nodes: Vec<NodeHandle>,
    /// Whether an attribute came after something else (`XUTY0004`).
    pub(crate) attribute_after_other: bool,
}

/// Builds the [`UpdateContent`] of `items`.
pub(crate) fn update_content(
    items: Vec<Item>,
    mode: CopyNamespaces,
    cx: &Cx<'_>,
    span: Span,
) -> R<UpdateContent> {
    let mut flat = Vec::with_capacity(items.len());
    flatten(items, &mut flat);
    let mut attributes = Vec::new();
    let mut others = Vec::new();
    let mut attribute_after_other = false;
    for item in flat {
        match item {
            Item::Node(n) if n.kind() == NodeKind::Attribute => {
                attribute_after_other |= !others.is_empty();
                attributes.push(deep_copy(&n, CopyNamespaces::default(), cx, span)?);
            }
            other => others.push(other),
        }
    }
    let mut nodes = Vec::new();
    if !others.is_empty() {
        // Build the other items as the children of a scratch element,
        // which declares no namespaces, so the copies keep only their own.
        let mut b = Builder::new(cx, span)?;
        b.start_element(QName::new(None, None, "content"), Vec::new(), span)?;
        let mut previous_atomic = false;
        for item in others {
            // Copied as an element constructor copies its content, in
            // the prolog's `copy-namespaces` mode.
            b.item(item, &mut previous_atomic, mode, span)?;
        }
        b.end(span)?;
        // Under `construction preserve` the copies keep their types.
        let types = std::mem::take(&mut b.types);
        let tree = b
            .tree
            .finish_marked(b.mark.take())
            .map_err(|e| xml_error(&e, span))?;
        let root = if types.constructed.is_empty() && types.copied.is_empty() {
            tree.root_handle()
        } else {
            let root = tree.root();
            let preserved: Arc<dyn TreeSource> = Arc::new(PreservedTree::new(tree, types));
            NodeHandle::new(preserved, root)
        };
        nodes = root.children().collect();
    }
    Ok(UpdateContent {
        attributes,
        nodes,
        attribute_after_other,
    })
}

/// The members of arrays in `items`, recursively, in place of the arrays.
fn flatten(items: Vec<Item>, out: &mut Vec<Item>) {
    for item in items {
        match item {
            Item::Array(a) => {
                for member in a.members() {
                    flatten(member.iter().cloned().collect(), out);
                }
            }
            other => out.push(other),
        }
    }
}

/// The new name of a node that `rename node` renames (XQuery Update 3.0,
/// section 5.4): resolved like the name of a computed constructor of the
/// node's kind. `namespaces` are the statically known namespaces, with
/// the default element namespace under the empty prefix.
pub(crate) fn new_name(
    kind: NodeKind,
    expr: &Op,
    namespaces: &[Binding],
    cx: &Cx<'_>,
    span: Span,
) -> R<QName> {
    match kind {
        NodeKind::Element => {
            checked_element_name(resolve_computed(expr, namespaces, cx, span)?, span)
        }
        NodeKind::Attribute => {
            let named: Vec<Binding> = namespaces
                .iter()
                .filter(|(p, _)| !p.is_empty())
                .cloned()
                .collect();
            let q = checked_attribute_name(resolve_computed(expr, &named, cx, span)?, span)?;
            // A namespaced attribute needs a prefix.
            match q.namespace() {
                Some(uri) if q.prefix().is_none_or(str::is_empty) => {
                    Ok(QName::new(Some(uri), Some("ns0"), q.local_name()))
                }
                _ => Ok(q),
            }
        }
        _ => {
            // A processing instruction's target is an NCName: the default
            // element namespace does not apply to it.
            let named: Vec<Binding> = namespaces
                .iter()
                .filter(|(p, _)| !p.is_empty())
                .cloned()
                .collect();
            let q = resolve_computed(expr, &named, cx, span)?;
            if q.prefix().is_some_and(|p| !p.is_empty()) || q.namespace().is_some() {
                return Err(DynamicError::w3c(
                    "XUDY0025",
                    format!("a processing instruction cannot be renamed to {q}"),
                    span,
                ));
            }
            if q.local_name().eq_ignore_ascii_case("xml") {
                return Err(DynamicError::w3c(
                    "XQDY0064",
                    "a processing instruction cannot be named 'xml'",
                    span,
                ));
            }
            Ok(q)
        }
    }
}

/// The atomized value of `op` joined by spaces, as `replace value of`
/// uses it; the empty string for the empty sequence.
pub(crate) fn update_text(op: &Op, cx: &Cx<'_>) -> R<String> {
    Ok(joined(op, cx)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::hash::BuildHasher;
    use std::sync::Arc;

    use super::{Binding, ByKey, NodeKey, bind, bind_shared, lookup};

    /// How many of 4,096 slots, and how many of the 128 marks, the keys
    /// `n << shift ^ fixed` for `n` below 4,096 use under `build`.
    fn spread(build: ByKey, shift: u32, fixed: u64) -> (usize, usize) {
        let hashes: Vec<u64> = (0..4096_u64)
            .map(|n| build.hash_one(NodeKey((n << shift) ^ fixed)))
            .collect();
        let slots: HashSet<u64> = hashes.iter().map(|h| h & 0xFFF).collect();
        let marks: HashSet<u64> = hashes.iter().map(|h| h >> 57).collect();
        (slots.len(), marks.len())
    }

    /// Keys that count up land in slots and under marks about as evenly
    /// as random numbers would: a table of 4,096 slots sees more than
    /// half of them used by 4,096 keys (random gives 63%), and every one
    /// of the 128 marks.
    ///
    /// A key of a constructed tree is the place of a node in its table, a
    /// number below 2^32. For keys that count in those bits it holds
    /// under every seed tried: none of 1.5 million random ones used
    /// fewer than 2,479 slots. The test takes seeds that are the same at
    /// every run, not the seed of the process, which would make it a
    /// test that can fail on one run and pass on the next.
    #[test]
    fn keys_in_order_spread_over_the_table() {
        // Any numbers will do; these are the multiples of an odd one.
        let seeds = (0..64_u64).map(|i| ByKey(i.wrapping_mul(0xD1B5_4A32_D192_ED03)));
        let pinned = [ByKey(1), ByKey(u64::MAX), ByKey(0x0123_4567_89AB_CDEF)];
        for build in seeds.chain(pinned) {
            for shift in [0, 3, 8, 20] {
                for fixed in [0_u64, 7, 0xABCD_0000_0000_0000] {
                    let (slots, marks) = spread(build, shift, fixed);
                    assert!(slots > 2048, "{build:?}, shift {shift}: {slots} slots");
                    assert_eq!(marks, 128, "{build:?}, shift {shift}");
                }
            }
        }
    }

    /// Keys that differ only above bit 32, which no constructed tree
    /// has, spread as well under most seeds, and these four are pinned.
    /// Under about one seed in a thousand they do not (keys that count
    /// from bit 40 then use a third of the slots, where random numbers
    /// use 63%), which would make such a table slower, not wrong.
    #[test]
    fn keys_in_high_bits_spread_under_the_pinned_seeds() {
        let seeds = [
            ByKey(0),
            ByKey(1),
            ByKey(u64::MAX),
            ByKey(0x0123_4567_89AB_CDEF),
        ];
        for build in seeds {
            for shift in [32, 40] {
                for fixed in [0_u64, 7, 0xABCD_0000_0000_0000] {
                    let (slots, marks) = spread(build, shift, fixed);
                    assert!(slots > 2048, "{build:?}, shift {shift}: {slots} slots");
                    assert_eq!(marks, 128, "{build:?}, shift {shift}");
                }
            }
        }
    }

    /// The seed changes which keys share a slot: of 4,096 keys that
    /// land in one slot of 4,096 under one seed, hardly any two do
    /// under another.
    #[test]
    fn the_seed_decides_which_keys_share_a_slot() {
        let (one, other) = (ByKey(1), ByKey(2));
        let together: Vec<u64> = (0..u64::MAX)
            .filter(|n| one.hash_one(NodeKey(*n)) & 0xFFF == 0)
            .take(4096)
            .collect();
        let slots: HashSet<u64> = together
            .iter()
            .map(|n| other.hash_one(NodeKey(*n)) & 0xFFF)
            .collect();
        assert!(slots.len() > 2048, "{} slots", slots.len());
        // Every table of a process starts from the same seed.
        assert_eq!(ByKey::default().0, ByKey::default().0);
    }

    /// A prefix bound again to the namespace it has keeps its counted
    /// strings and becomes the last binding; bound to another namespace
    /// it keeps the prefix's; a binding that has its strings shares
    /// them. A scope never lists a prefix twice.
    #[test]
    fn a_binding_made_again_keeps_its_strings() {
        let mut scope: Vec<Binding> = Vec::new();
        bind(&mut scope, "a", "urn:a");
        bind(&mut scope, "", "urn:d");
        let (a, d) = (scope[0].clone(), scope[1].clone());
        bind(&mut scope, "a", "urn:a");
        assert_eq!(scope.len(), 2);
        assert!(Arc::ptr_eq(&scope[0].0, &d.0) && Arc::ptr_eq(&scope[0].1, &d.1));
        assert!(Arc::ptr_eq(&scope[1].0, &a.0) && Arc::ptr_eq(&scope[1].1, &a.1));
        bind(&mut scope, "", "urn:e");
        assert_eq!(scope.len(), 2);
        assert!(Arc::ptr_eq(&scope[1].0, &d.0));
        assert_eq!((&*scope[1].0, &*scope[1].1), ("", "urn:e"));
        assert_eq!(lookup(&scope, "a"), Some("urn:a"));
        assert_eq!(lookup(&scope, ""), Some("urn:e"));
        let mut other: Vec<Binding> = vec![(Arc::from("a"), Arc::from("urn:old"))];
        bind_shared(&mut other, &a);
        assert_eq!(other.len(), 1);
        assert!(Arc::ptr_eq(&other[0].0, &a.0) && Arc::ptr_eq(&other[0].1, &a.1));
    }
}
