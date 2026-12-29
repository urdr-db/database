//! Logical query plans: lowering from the analyzed syntax tree, rewrites
//! and `EXPLAIN` output.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! [`lower`] turns a main module that `urdr-xq-analyze` has checked into a
//! tree of plan operators ([`Op`]) that `urdr-xq-exec` runs as lazy
//! iterators (decision 27). Lowering applies the rewrites that hold for
//! every input:
//!
//! - abbreviations are expanded: `//` becomes a
//!   `descendant-or-self::node()` step, and a leading `/` a [`OpKind::Root`];
//! - **step merging**: `descendant-or-self::node()/child::T` becomes
//!   `descendant::T` when the child step's predicates cannot be positional
//!   (they return a boolean and never call `fn:position` or `fn:last`),
//!   which saves one pass over every node of the document;
//! - literals are parsed into atomic values once.
//!
//! [`use_path_index`] is the index hook (P1-02, used with P1-14): it
//! replaces paths from the document node by [`OpKind::IndexScan`]s that a
//! structural path index can answer, and [`index_scans`] lists them so the
//! host can look them up before the query runs.
//!
//! [`use_range_indexes`] does the same for declared range indexes: a
//! filtered path whose predicates compare an index's key expressions with
//! a literal or an external variable reads one slice of the index
//! ([`OpKind::RangeScan`]), but only where the index's typed keys compare
//! exactly as the query does (decision 56). [`range_scans`] lists them.
//!
//! [`use_fulltext_indexes`] lets a host's full-text index answer calls
//! of `ft:search` on such paths ([`OpKind::FullTextScan`], FT-03);
//! [`fulltext_scans`] lists them.
//!
//! [`check_static_types`] applies the optional static typing feature: it
//! infers static types and raises type errors pessimistically.
//!
//! [`explain`] writes a plan as indented text.
//!
//! Lowering covers paths, comparisons, variables (global and local), FLWOR
//! expressions (window clauses included), conditionals, quantifiers,
//! arithmetic, sequence, set and node operators, type expressions,
//! `switch`, `typeswitch`, `try`/`catch`, function calls and items, maps,
//! arrays and node constructors. Everything else is reported
//! as [`PlanError::not_implemented`] (`urdr:NIMP0001`). Local variables get
//! numbers unique within the plan ([`LocalVar`]).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod context;
mod explain;
mod fulltext;
mod index;
mod inline;
mod kept;
mod keyed;
mod lower;
mod range;
mod schema;
mod typecheck;
mod types;
mod visit;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

pub use context::{ContextUse, context_scans, context_use};
pub use explain::explain;
pub use fulltext::{
    FullTextCandidate, FullTextScanRef, fulltext_candidates, fulltext_scans, options_may_boost,
    use_fulltext_indexes,
};
pub use index::{
    DocumentCall, IndexPath, IndexStep, ScanRef, ValueKey, ValueTest, counts_its_argument,
    document_calls, exact_scan, index_scans, use_path_index,
};
pub use inline::inline_document_sources;
pub use kept::Kept;
pub use keyed::{FunctionFacts, KeyedPredicate, Reads, keyed_predicate, position_free, repeatable};
pub use lower::{LowerOptions, lower, lower_in, lower_with, lower_with_base};
pub use range::{
    KeyKind, RangeBound, RangeField, RangeIndexSpec, RangeScanRef, operand_fits, range_scans,
    same_expression, use_range_indexes,
};
pub use schema::{
    SchemaDecl, SchemaTypeRef, Schemas, ValidateMode, attribute_decl, element_decls, type_named,
};
pub use typecheck::check_static_types;
pub use types::{any_sequence, empty_sequence, is_item_subtype, is_subtype, parse_seq_type};
pub use urdr_xq_functions::ops::ArithOp;
pub use urdr_xq_syntax::Span;
pub use urdr_xsd_types::Comparison;
pub use visit::{any_operator, changes_nodes_in_place, revalidates};

use urdr_xdm::{AtomicType, AtomicValue, NodeKind};

/// The namespace of W3C error codes (`err:` prefix).
pub const ERR_NAMESPACE: &str = "http://www.w3.org/2005/xqt-errors";
/// The namespace of Urdr's own error codes (`urdr:` prefix).
pub const URDR_NAMESPACE: &str = "urn:urdr:errors";

/// The annotation that marks a function whose results the evaluator may
/// keep for the rest of the run: `%Q{urn:urdr:internal}memo`, as
/// `(namespace, local name)`. Only code Urðr generates writes it (the
/// XSLT compiler's `xsl:key` tables and indexes, and `xsl:function`
/// with `new-each-time="no"` or `cache="yes"`); see
/// [`UserFunction::memo`].
pub const MEMO_ANNOTATION: (&str, &str) = ("urn:urdr:internal", "memo");

/// Like [`MEMO_ANNOTATION`], for a function that must behave as if every
/// call ran its body (an XSLT function that is not declared
/// `new-each-time="no"`): `%Q{urn:urdr:internal}memo-unobserved`. See
/// [`Memo::Unobserved`].
pub const MEMO_UNOBSERVED_ANNOTATION: (&str, &str) = ("urn:urdr:internal", "memo-unobserved");

/// Whether the evaluator keeps a function's results
/// ([`UserFunction::memo`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Memo {
    /// Every call runs the body.
    #[default]
    Never,
    /// Declared with [`MEMO_ANNOTATION`]: the result of every call is
    /// kept, new nodes included, so equal calls return the same nodes.
    Always,
    /// Declared with [`MEMO_UNOBSERVED_ANNOTATION`]: the result of a
    /// call is kept only when the call made no new node and wrote
    /// nothing with `fn:trace`, so that reusing it cannot be told from
    /// running the body again.
    Unobserved,
}

/// The axes plans navigate. The namespace axis is not supported yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Axis {
    Child,
    Descendant,
    Attribute,
    SelfAxis,
    DescendantOrSelf,
    FollowingSibling,
    Following,
    Parent,
    Ancestor,
    PrecedingSibling,
    Preceding,
    AncestorOrSelf,
    /// The namespace axis (XPath only): an element's namespace nodes.
    Namespace,
}

impl Axis {
    /// The axis name as written in XPath.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Axis::Child => "child",
            Axis::Descendant => "descendant",
            Axis::Attribute => "attribute",
            Axis::SelfAxis => "self",
            Axis::DescendantOrSelf => "descendant-or-self",
            Axis::FollowingSibling => "following-sibling",
            Axis::Following => "following",
            Axis::Parent => "parent",
            Axis::Ancestor => "ancestor",
            Axis::PrecedingSibling => "preceding-sibling",
            Axis::Preceding => "preceding",
            Axis::AncestorOrSelf => "ancestor-or-self",
            Axis::Namespace => "namespace",
        }
    }

    /// Whether the axis is a reverse axis: its nodes are numbered for
    /// predicates in reverse document order.
    #[must_use]
    pub fn is_reverse(self) -> bool {
        matches!(
            self,
            Axis::Parent
                | Axis::Ancestor
                | Axis::PrecedingSibling
                | Axis::Preceding
                | Axis::AncestorOrSelf
        )
    }

    /// The node kind a name test on this axis matches: attributes on the
    /// attribute axis, namespace nodes on the namespace axis, elements
    /// elsewhere.
    #[must_use]
    pub fn principal_kind(self) -> NodeKind {
        match self {
            Axis::Attribute => NodeKind::Attribute,
            Axis::Namespace => NodeKind::Namespace,
            _ => NodeKind::Element,
        }
    }
}

/// A node test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeTest {
    /// `node()`: any node.
    AnyKind,
    /// A kind test without a name: `element()`, `text()`, `comment()`,
    /// `document-node()` and so on.
    Kind(NodeKind),
    /// `processing-instruction(target)`.
    Pi(Arc<str>),
    /// A name test (or `element(name)`, `attribute(name)`), matching nodes
    /// of `kind`.
    Name {
        /// The node kind to match.
        kind: NodeKind,
        /// The namespace URI to match; `None` matches any, `Some("")` no namespace.
        namespace: Option<Arc<str>>,
        /// The local name to match; `None` matches any.
        local: Option<Arc<str>>,
    },
    /// `document-node(element(...))`: a document node with exactly one
    /// element child, besides comments and processing instructions, that
    /// matches the inner test.
    Document(Box<NodeTest>),
    /// `element(name, type)` or `attribute(name, type)`: a node that
    /// passes `test` and whose type annotation is the named type or
    /// derived from it.
    Typed {
        /// The test without the type.
        test: Box<NodeTest>,
        /// The type's namespace URI.
        namespace: Arc<str>,
        /// The type's local name.
        local: Arc<str>,
        /// `element(name, type?)`: also a nilled element.
        nillable: bool,
        /// The type's definition, for subtyping by derivation (`None`
        /// for `xs:numeric`, which has none).
        ty: Option<SchemaTypeRef>,
    },
    /// `schema-element(N)` or `schema-attribute(N)`: a node of `kind`
    /// that one of `decls` accepts by name and type (SA-06).
    Schema {
        /// `Element` or `Attribute`.
        kind: NodeKind,
        /// The declarations: `N` first, then the actual members of its
        /// substitution group (not abstract or blocked ones).
        decls: Vec<SchemaDecl>,
    },
}

/// One plan operator with the source span it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    /// What the operator does.
    pub kind: OpKind,
    /// Where it is written in the query, for error messages.
    pub span: Span,
}

impl Op {
    /// Creates an operator.
    #[must_use]
    pub fn new(kind: OpKind, span: Span) -> Self {
        Self { kind, span }
    }
}

/// Statically known namespaces as `(prefix, uri)`, innermost last.
pub type Namespaces = Arc<[(Arc<str>, Arc<str>)]>;

/// Plan operators.
#[derive(Debug, Clone, PartialEq)]
pub enum OpKind {
    /// The empty sequence.
    Empty,
    /// A constant atomic value.
    Literal(AtomicValue),
    /// The concatenation of the operands' results (`e1, e2`).
    Sequence(Vec<Op>),
    /// The context item (`.`).
    ContextItem,
    /// The context position (`fn:position()`).
    Position,
    /// The context size (`fn:last()`).
    Last,
    /// A call of a built-in function. Arguments the function takes from
    /// the context (`fn:string()`) are already explicit.
    Call {
        /// The function.
        function: &'static urdr_xq_functions::BuiltinFunction,
        /// The arguments.
        args: Vec<Op>,
    },
    /// The root of the context node's tree, which must be a document node
    /// (a leading `/`).
    Root,
    /// One axis step from the context node, with its predicates applied in
    /// axis order.
    AxisStep {
        /// The axis.
        axis: Axis,
        /// The node test.
        test: NodeTest,
        /// Predicates, applied left to right.
        predicates: Vec<Op>,
    },
    /// `input/step`: evaluates `step` with each node of `input` as context
    /// item. Node results come out in document order without duplicates.
    Path {
        /// The nodes to start from.
        input: Box<Op>,
        /// The step evaluated for each of them.
        step: Box<Op>,
    },
    /// `input[predicate]`.
    Filter {
        /// The sequence to filter.
        input: Box<Op>,
        /// The predicate.
        predicate: Box<Op>,
    },
    /// A general comparison (`=`, `!=`, `<`, ...): true if any pair of
    /// atomized items compares true.
    GeneralComparison {
        /// The comparison.
        op: Comparison,
        /// Left operand.
        lhs: Box<Op>,
        /// Right operand.
        rhs: Box<Op>,
    },
    /// A value comparison (`eq`, `ne`, `lt`, ...).
    ValueComparison {
        /// The comparison.
        op: Comparison,
        /// Left operand.
        lhs: Box<Op>,
        /// Right operand.
        rhs: Box<Op>,
    },
    /// `lhs and rhs`.
    And(Box<Op>, Box<Op>),
    /// `lhs or rhs`.
    Or(Box<Op>, Box<Op>),
    /// The nodes a path index finds for `path`, in document order: in the
    /// context node's document, or in the documents of `source`. With a
    /// `value`, the host may return only the nodes that can have it, and
    /// possibly more: the predicate it came from stays above the scan as a
    /// filter. When the host has no index result for this scan,
    /// `fallback` (the original path) is evaluated instead.
    IndexScan {
        /// Identifies the scan within the plan, for the host's results.
        id: usize,
        /// The path to look up.
        path: IndexPath,
        /// Where the path starts: `None` for the context node's document
        /// (a leading `/`), or the call of `fn:doc` or `fn:collection` it
        /// starts from (decision `collection-uris`).
        source: Option<Box<Op>>,
        /// A value the found nodes must have, for the value index.
        value: Option<ValueKey>,
        /// The same path as ordinary steps.
        fallback: Box<Op>,
    },
    /// The nodes a declared range index finds in the context node's
    /// document for one key range, in document order: every node of
    /// `fallback` whose key may lie in the range, and possibly more. The
    /// predicates that led to the scan stay above it as filters, so the
    /// final result is exact. Without a host result, `fallback` (the path
    /// the index targets) is evaluated instead.
    RangeScan {
        /// Identifies the scan within the plan, for the host's results.
        id: usize,
        /// The position of the index in the list given to
        /// [`use_range_indexes`].
        index: usize,
        /// The index's name, for `EXPLAIN`.
        name: Arc<str>,
        /// The lower end of the key range.
        lower: RangeBound,
        /// The upper end of the key range.
        upper: RangeBound,
        /// The nodes the index targets, as an ordinary plan.
        fallback: Box<Op>,
    },
    /// A call of `ft:search` answered by a host's full-text index (FT-03):
    /// the units of index `index` on `paths` from `source` that match
    /// `query`, best first, which the host looks up before the query
    /// runs. Without a host result, `fallback` (the call itself, which
    /// searches the nodes directly) is evaluated instead.
    FullTextScan {
        /// Identifies the scan among the plan's full-text scans, for the
        /// host's results.
        id: usize,
        /// The name of the index the host chose.
        index: Arc<str>,
        /// The `fn:doc` or `fn:collection` call the paths start from.
        source: Box<Op>,
        /// The searched paths, each a unit path of the index.
        paths: Vec<IndexPath>,
        /// The query argument: a literal or an external variable.
        query: Box<Op>,
        /// The options argument, if any.
        options: Option<Box<Op>>,
        /// The `limit` option, when the options show it as a literal.
        limit: Option<usize>,
        /// The `ft:search` call.
        fallback: Box<Op>,
    },
    /// A reference to a global variable (`$name`).
    Variable {
        /// The variable's name.
        name: VarName,
        /// Where its value comes from.
        source: VarSource,
    },
    /// A reference to a local variable: one bound by a FLWOR clause, a
    /// quantifier, a `typeswitch` case or a `catch` clause.
    LocalVariable(LocalVar),
    /// `if (cond) then a else b`.
    If {
        /// The condition, by its effective boolean value.
        cond: Box<Op>,
        /// The `then` branch.
        then: Box<Op>,
        /// The `else` branch.
        otherwise: Box<Op>,
    },
    /// A FLWOR expression: a stream of variable bindings ("tuples") made
    /// by the clauses, and `ret` evaluated once per tuple.
    Flwor {
        /// The clauses, in order.
        clauses: Vec<Clause>,
        /// The `return` expression.
        ret: Box<Op>,
    },
    /// `expr contains text selection without content ignore` (XQuery
    /// Full Text). The selection keeps the syntax tree's shape with its
    /// embedded expressions lowered; the module's `declare ft-option`
    /// is already applied to it (an outer `WithOptions`).
    FtContains {
        /// The items searched.
        expr: Box<Op>,
        /// The full-text selection.
        selection: Box<urdr_xq_syntax::ast::FtSelection<Op>>,
        /// `without content`: nodes whose text is left out.
        ignore: Option<Box<Op>>,
    },
    /// The full-text score of an expression's value, an `xs:double`
    /// from 0 to 1 (`let score $s := e`).
    FtScore(Box<Op>),
    /// `some` or `every $x in e, ... satisfies c`.
    Quantified {
        /// `true` for `every`.
        every: bool,
        /// The variables and the sequences they range over, in order.
        bindings: Vec<(LocalVar, Option<SeqType>, Op)>,
        /// The condition.
        satisfies: Box<Op>,
    },
    /// An arithmetic operator on single atomized operands.
    Arithmetic {
        /// The operator.
        op: ArithOp,
        /// Left operand.
        lhs: Box<Op>,
        /// Right operand.
        rhs: Box<Op>,
    },
    /// Unary `-` (`negate`) or `+`.
    Unary {
        /// `true` for minus.
        negate: bool,
        /// The operand.
        operand: Box<Op>,
    },
    /// `lhs to rhs`: the integers from one to the other.
    Range(Box<Op>, Box<Op>),
    /// `a || b || ...`: the string values joined.
    Concat(Vec<Op>),
    /// `union`, `intersect` or `except` on node sequences.
    SetOperation {
        /// The operator.
        op: SetOp,
        /// Left operand.
        lhs: Box<Op>,
        /// Right operand.
        rhs: Box<Op>,
    },
    /// `is`, `<<` or `>>` on single nodes.
    NodeComparison {
        /// The comparison.
        op: NodeOrder,
        /// Left operand.
        lhs: Box<Op>,
        /// Right operand.
        rhs: Box<Op>,
    },
    /// `input ! mapping`: `mapping` evaluated with each item of `input` as
    /// context item, results concatenated in order.
    SimpleMap {
        /// The items to map.
        input: Box<Op>,
        /// The expression evaluated for each.
        mapping: Box<Op>,
    },
    /// `e instance of T`.
    InstanceOf {
        /// The operand.
        input: Box<Op>,
        /// The type.
        ty: SeqType,
    },
    /// `e treat as T`: the value, or `XPDY0050` if it does not match.
    TreatAs {
        /// The operand.
        input: Box<Op>,
        /// The type.
        ty: SeqType,
    },
    /// `e cast as T` (`castable` set: `e castable as T`).
    Cast {
        /// The operand.
        input: Box<Op>,
        /// The target type.
        target: AtomicType,
        /// `T?`: the empty sequence is allowed.
        optional: bool,
        /// `castable as` rather than `cast as`.
        castable: bool,
        /// A cast to a built-in list type (`xs:NMTOKENS`, `xs:IDREFS`,
        /// `xs:ENTITIES`): `target` is its item type, and the result is
        /// one value per whitespace-separated token.
        list: bool,
        /// For a cast to `xs:QName` or `xs:NOTATION` of a value only known
        /// at run time, the statically known namespaces as `(prefix,
        /// uri)`, innermost last, which resolve its prefix; `None`
        /// otherwise.
        namespaces: Option<Namespaces>,
    },
    /// `e cast as T` and `e castable as T` for a simple type `T` of the
    /// in-scope schema definitions, and its constructor function (SA-06).
    CastSchema {
        /// The operand.
        input: Box<Op>,
        /// The target type.
        target: SchemaTypeRef,
        /// `T?`: the empty sequence is allowed.
        optional: bool,
        /// `castable as` rather than `cast as`.
        castable: bool,
        /// The statically known namespaces, which resolve prefixes in
        /// `xs:QName` values.
        namespaces: Namespaces,
    },
    /// `validate { e }`: a validated copy of the document or element `e`
    /// (SA-06).
    Validate {
        /// The operand.
        input: Box<Op>,
        /// Strict, lax or against a type.
        mode: ValidateMode,
        /// The in-scope schema definitions.
        schemas: Schemas,
    },
    /// `cast as xs:numeric` and `castable as xs:numeric`: a numeric value
    /// stays as it is, anything else is cast to `xs:double`, the first
    /// member of the union.
    CastNumeric {
        /// The operand.
        input: Box<Op>,
        /// `xs:numeric?`: the empty sequence is allowed.
        optional: bool,
        /// `castable as` rather than `cast as`.
        castable: bool,
    },
    /// `cast as xs:error` and `castable as xs:error`: `xs:error` is the
    /// XSD 1.1 union type with no members, so no value can be cast to it;
    /// only the empty sequence, with `?`, gives a result.
    CastError {
        /// The operand.
        input: Box<Op>,
        /// `xs:error?`: the empty sequence is allowed.
        optional: bool,
        /// `castable as` rather than `cast as`.
        castable: bool,
    },
    /// `switch (operand) case ... return ... default return ...`.
    Switch {
        /// The operand, atomized to at most one value.
        operand: Box<Op>,
        /// The cases: operands compared with `fn:deep-equal`, and results.
        cases: Vec<(Vec<Op>, Op)>,
        /// The default result.
        default: Box<Op>,
    },
    /// `typeswitch (operand) case ... default ...`.
    Typeswitch {
        /// The operand.
        operand: Box<Op>,
        /// The cases, tried in order.
        cases: Vec<TypeCase>,
        /// The cases the typeswitch begins with, by the element name each
        /// asks for, where that finds a case faster than trying them.
        named: Option<Arc<NamedCases>>,
        /// The default case's variable.
        default_var: Option<LocalVar>,
        /// The default result.
        default: Box<Op>,
    },
    /// `try { body } catch ...`.
    TryCatch {
        /// The guarded expression.
        body: Box<Op>,
        /// The catch clauses, tried in order.
        catches: Vec<Catch>,
    },
    /// The root of a query that declares functions: the functions, which
    /// [`OpKind::UserCall`] and [`FunctionRef::User`] name by index, and
    /// the query body.
    Program {
        /// The declared functions.
        functions: Arc<[UserFunction]>,
        /// The default collation the prolog declares, when it is not the
        /// codepoint collation: comparisons of strings and functions
        /// without a collation argument use it.
        default_collation: Option<Arc<str>>,
        /// The main module's statically known namespaces and decimal
        /// formats, which values only known at run time are resolved with.
        scope: Arc<StaticScope>,
        /// The static base URI, which relative URIs given to
        /// `fn:unparsed-text`, `fn:json-doc` and `fn:doc` resolve against.
        base_uri: Option<Arc<str>>,
        /// Collations the host defines under its own URIs, as `(uri,
        /// known)` (`LowerOptions::collations`).
        collations: Arc<[(Arc<str>, Arc<str>)]>,
        /// `declare context item`, if any module of the query has one.
        context_item: Option<ContextItemDecl>,
        /// The query body.
        body: Box<Op>,
    },
    /// `body`, evaluated in the static context of another module than the
    /// main one: the lowerer wraps the function bodies, inline function
    /// bodies and variable initializers of a query that imports library
    /// modules, so that each sees its own module's namespaces and decimal
    /// formats.
    Scope {
        /// The module's static context.
        scope: Arc<StaticScope>,
        /// The expression.
        body: Box<Op>,
    },
    /// `body`, evaluated with XPath 1.0 compatibility mode on or off
    /// (`xpath1`), whatever the query's: the pragma
    /// `(# urdr:xpath1-compatibility yes #)`, which XSLT uses for a
    /// region whose `[xsl:]version` differs from its stylesheet's.
    /// Functions called inside it keep their own mode.
    Compat {
        /// Whether XPath 1.0 compatibility mode is on.
        xpath1: bool,
        /// The expression.
        body: Box<Op>,
    },
    /// `body`, evaluated with another default collation than the query's:
    /// the pragma `(# urdr:default-collation URI #)`, which XSLT uses for
    /// an element with its own `[xsl:]default-collation`. `None` is the
    /// codepoint collation. Functions called inside it keep their own.
    Collation {
        /// The collation URI, which the planner checked.
        uri: Option<Arc<str>>,
        /// The expression.
        body: Box<Op>,
    },
    /// A static call of a declared function.
    UserCall {
        /// Index into the program's functions.
        function: usize,
        /// The arguments.
        args: Vec<Op>,
    },
    /// A named function reference (`fn:count#1`, `local:f#2`).
    FunctionRef(FunctionRef),
    /// An inline function expression: a function item that keeps the
    /// local variables in scope where it is written.
    InlineFunction(Arc<InlineFunction>),
    /// `map { k: v, ... }`.
    MapConstructor(Vec<(Op, Op)>),
    /// `[a, b]` (each operand is one member) or `array { e }` (each item
    /// of the single operand is a member).
    ArrayConstructor {
        /// The member expressions.
        members: Vec<Op>,
        /// `array { e }`.
        curly: bool,
    },
    /// `base?key`, or `?key` with the context item as base (`base` is
    /// `None`).
    Lookup {
        /// The maps or arrays looked into.
        base: Option<Box<Op>>,
        /// The key.
        key: LookupKey,
    },
    /// A dynamic function call (`$f(1, 2)`).
    DynamicCall {
        /// Gives the function item.
        function: Box<Op>,
        /// The arguments.
        args: Vec<Op>,
    },
    /// A partial function application (`f(?, 2)`): a function item whose
    /// parameters are the placeholders (`None`).
    PartialApply {
        /// Gives the function item applied.
        function: Box<Op>,
        /// The arguments; `None` for a placeholder.
        args: Vec<Option<Op>>,
    },
    /// A direct or computed element constructor.
    ElementConstructor {
        /// The element name.
        name: NodeName,
        /// Namespace declaration attributes of a direct constructor, as
        /// `(prefix, uri)`; the prefix is empty for the default namespace.
        namespaces: Vec<(Arc<str>, Arc<str>)>,
        /// The namespace declaration attributes of the direct constructors
        /// that enclose this one, innermost last. They are in scope for an
        /// element built as the root of a new tree (an element nested
        /// directly inside another is built into its parent and inherits
        /// them from there).
        inherited: Arc<[(Arc<str>, Arc<str>)]>,
        /// The content: each operand is one enclosed expression or one run
        /// of literal text. Atomic values are joined with spaces only
        /// within one operand.
        content: Vec<Op>,
        /// The `copy-namespaces` mode for copied nodes.
        copy: CopyNamespaces,
        /// Gives the node this element is a shallow copy of (the
        /// `urdr:copy-base-uri` pragma): as the root of a new tree, the
        /// element takes the base URI of that node rather than the
        /// static base URI.
        copy_base: Option<Box<Op>>,
    },
    /// A direct or computed attribute constructor. The value is the
    /// concatenation of the parts, each atomized and joined with spaces.
    AttributeConstructor {
        /// The attribute name.
        name: NodeName,
        /// The value parts.
        value: Vec<Op>,
    },
    /// `document { e }`.
    DocumentConstructor {
        /// The content.
        content: Box<Op>,
        /// The `copy-namespaces` mode for copied nodes.
        copy: CopyNamespaces,
        /// Gives the node whose base URI the document takes, as for
        /// [`OpKind::ElementConstructor`].
        copy_base: Option<Box<Op>>,
    },
    /// `text { e }`.
    TextConstructor(Box<Op>),
    /// A direct or computed comment constructor.
    CommentConstructor(Box<Op>),
    /// A direct or computed processing-instruction constructor.
    PiConstructor {
        /// The target: a static name or an expression.
        target: NodeName,
        /// The content.
        value: Box<Op>,
    },
    /// `namespace prefix { uri }`.
    NamespaceConstructor {
        /// The prefix: a static name (empty for the default namespace) or
        /// an expression.
        prefix: NodeName,
        /// The namespace URI.
        uri: Box<Op>,
    },
    /// `insert node(s) source <position> target` (XQuery Update): adds
    /// insert primitives to the pending update list and returns `()`.
    Insert {
        /// The nodes to insert.
        source: Box<Op>,
        /// Where.
        position: InsertPosition,
        /// The target node.
        target: Box<Op>,
        /// The prolog's `copy-namespaces` mode, which the inserted copies
        /// and the update follow.
        copy: CopyNamespaces,
    },
    /// `delete node(s) target` (XQuery Update).
    Delete(Box<Op>),
    /// `replace node target with replacement` (XQuery Update).
    ReplaceNode {
        /// The node to replace.
        target: Box<Op>,
        /// The replacement.
        replacement: Box<Op>,
        /// The prolog's `copy-namespaces` mode, which the copies of the
        /// replacement and the update follow.
        copy: CopyNamespaces,
    },
    /// `replace value of node target with value` (XQuery Update).
    ReplaceValue {
        /// The node whose value changes.
        target: Box<Op>,
        /// The new value.
        value: Box<Op>,
    },
    /// `rename node target as name` (XQuery Update).
    Rename {
        /// The node to rename.
        target: Box<Op>,
        /// The new name.
        name: Box<Op>,
        /// The statically known namespaces as `(prefix, uri)`, for a
        /// lexical QName; an empty prefix is the default element
        /// namespace, which only an element's new name uses.
        namespaces: Namespaces,
        /// The prolog's `copy-namespaces` mode, which the update follows.
        copy: CopyNamespaces,
    },
    /// `copy $v := e, … modify m return r` (XQuery Update): binds deep
    /// copies, applies the updates `modify` makes to them, then evaluates
    /// `ret`.
    CopyModify {
        /// The copied variables and what they copy.
        copies: Vec<(LocalVar, Op)>,
        /// The updating expression.
        modify: Box<Op>,
        /// The result.
        ret: Box<Op>,
        /// The prolog's `copy-namespaces` mode, which the copies follow.
        copy: CopyNamespaces,
    },
    /// `base transform with { modify }` (XQuery Update 3.0): each item of
    /// `base` copied and changed by `modify`, with the copy as context
    /// item.
    TransformWith {
        /// The nodes to copy.
        base: Box<Op>,
        /// The updating expression.
        modify: Box<Op>,
        /// The prolog's `copy-namespaces` mode, which the copies follow.
        copy: CopyNamespaces,
    },
    /// `fn:put(node, uri)` (XQuery Update): records that `node` is to be
    /// stored under `uri` once the updates are applied. The parameters
    /// argument of the 3.0 form is not used.
    Put {
        /// The node to store.
        node: Box<Op>,
        /// Where.
        uri: Box<Op>,
    },
    /// `urdr:delete-document(uri)` (decision U-D4): records that the
    /// stored document `uri` is to be deleted once the updates are
    /// applied.
    DeleteDocument {
        /// The document's URI.
        uri: Box<Op>,
    },
    /// `urdr:rename-document(uri, to)` (decision U-D4): records that the
    /// stored document `uri` is to move to `to` once the updates are
    /// applied.
    RenameDocument {
        /// The document's URI.
        uri: Box<Op>,
        /// Its new URI.
        to: Box<Op>,
    },
    /// `invoke updating f(args)` (XQuery Update 3.0).
    InvokeUpdating {
        /// The function.
        function: Box<Op>,
        /// The arguments.
        args: Vec<Op>,
    },
}

/// The name of a constructed node.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeName {
    /// A name known statically.
    Static(urdr_xdm::QName),
    /// A name computed at run time. A string is a lexical QName, resolved
    /// against the statically known namespaces at the constructor.
    Computed {
        /// Gives the name.
        expr: Box<Op>,
        /// The statically known namespaces as `(prefix, uri)`. An entry
        /// with an empty prefix is the default namespace for the name.
        namespaces: Arc<[(Arc<str>, Arc<str>)]>,
    },
}

/// The context item declarations of a query (XQuery 3.1, section 4.17).
#[derive(Debug, Clone, PartialEq)]
pub struct ContextItemDecl {
    /// The types the initial context item must have: one for each
    /// declaration, in the main module or a library, that names a type.
    pub types: Vec<ItemTest>,
    /// `true` unless the main module declares a value that is not
    /// `external`; the host's context item is used then.
    pub external: bool,
    /// The main module's value, or the default of an `external`
    /// declaration, used when the host gives no context item.
    pub value: Option<Box<Op>>,
}

/// The `copy-namespaces` mode of the prolog (XQuery 3.1, section 4.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyNamespaces {
    /// `preserve` (the default) rather than `no-preserve`.
    pub preserve: bool,
    /// `inherit` (the default) rather than `no-inherit`.
    pub inherit: bool,
}

impl Default for CopyNamespaces {
    fn default() -> Self {
        Self {
            preserve: true,
            inherit: true,
        }
    }
}

/// The key of a lookup.
#[derive(Debug, Clone, PartialEq)]
pub enum LookupKey {
    /// `?*`: every value.
    Wildcard,
    /// `?name`: a string key.
    Name(Arc<str>),
    /// `?3`: an integer key or array position.
    Integer(i64),
    /// `?(expr)`: each atomic value of the expression.
    Expr(Box<Op>),
}

/// A parameter of a declared or inline function.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// The parameter variable.
    pub var: LocalVar,
    /// The declared type.
    pub ty: Option<SeqType>,
}

/// What the evaluator needs of a module's static context: the namespaces
/// that resolve names it only learns at run time (the prefix of a string
/// cast to `xs:QName` in a general comparison or by `xs:QName#1`, and of
/// a decimal format name computed for `fn:format-number`), the module's
/// decimal formats, and its base URI.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StaticScope {
    /// The statically known namespaces after the prolog, as `(prefix,
    /// uri)`, innermost last; the empty prefix is the default element
    /// namespace.
    pub namespaces: Namespaces,
    /// The decimal formats the module declares.
    pub decimal_formats: Arc<[DecimalFormatDecl]>,
    /// The module's static base URI, which nodes constructed in it get.
    pub base_uri: Option<Arc<str>>,
    /// The in-scope schema definitions, whose simple types
    /// `fn:function-lookup` finds the constructor functions of.
    pub schemas: Schemas,
    /// `declare construction strip`: constructed elements are
    /// `xs:untyped` and copies lose their types. The default, `preserve`,
    /// makes constructed elements `xs:anyType` and copies keep their type
    /// annotations (XQuery 3.1, sections 3.9.1.3 and 4.6).
    pub construction_strip: bool,
    /// `declare revalidation strict` or `lax` (XQuery Update 3.0, section
    /// 3.1): how the updates the module's code makes are revalidated once
    /// applied. `None` for `skip`, the default.
    pub revalidation: Option<ValidateMode>,
    /// Copies under `construction strip` keep the `is-id` and `is-idrefs`
    /// properties of the original, as XSLT requires
    /// ([`LowerOptions::strip_keeps_ids`]).
    pub strip_keeps_ids: bool,
    /// The copies of `copy … modify` and `transform with` follow the
    /// construction mode, as XSLT's deep copies need
    /// ([`LowerOptions::typed_copy_clauses`]); otherwise they are untyped.
    pub typed_copy_clauses: bool,
    /// A map with this key among the items of an element's content is
    /// not part of the content: the element constructor gives it after
    /// the element ([`LowerOptions::rising_maps`]). `None` in XQuery,
    /// where such a map is `XQTY0105`.
    pub rising_maps: Option<Arc<str>>,
    /// Whether the evaluator may use the schemas Urdr builds in for the
    /// results of `fn:json-to-xml` and `fn:analyze-string`: false for a
    /// host that is not schema-aware ([`LowerOptions::no_builtin_schemas`]).
    pub builtin_schemas: bool,
    /// The library module this code comes from, when the host gave it a
    /// place ([`LowerOptions::places`]); the evaluator marks errors
    /// leaving its code with it.
    pub module: Option<Arc<ModulePlace>>,
    /// Which of the host's document sets `fn:doc`, `fn:doc-available`
    /// and `fn:collection` read in this code: 0 for the available
    /// documents of the dynamic context, as everywhere in XQuery; `n`
    /// for the host's set `n` (counted from 1), which an enclosing
    /// `urdr:documents n` pragma or [`LowerOptions::documents`] names.
    /// XSLT uses it for the code of a package whose `xsl:strip-space`
    /// rules differ from the top-level package's (XSLT 3.0, section 4.3).
    pub documents: u32,
}

/// Where a library module came from: its static base URI, and what names
/// it, with its text, in errors raised in its code (decision
/// `module-imports`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModulePlace {
    /// How messages name it, such as `/edition/modules/text.xqm`.
    pub name: Arc<str>,
    /// Its static base URI, unless it declares its own, such as
    /// `urdr:/edition/modules/text.xqm`. `fn:static-base-uri()` and
    /// relative URIs in its code use it.
    pub base_uri: Arc<str>,
    /// Its text, which spans of errors in its code refer to.
    pub text: Arc<str>,
}

impl ModulePlace {
    /// The line and column, both from 1, of byte offset `offset` in the
    /// module's text; the column counts characters.
    #[must_use]
    pub fn line_column(&self, offset: u32) -> (usize, usize) {
        let text = &*self.text;
        let mut end = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let before = &text[..end];
        let line = before.matches('\n').count() + 1;
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        (line, before[start..].chars().count() + 1)
    }
}

impl StaticScope {
    /// The static context of a query that declares nothing: the
    /// predeclared namespaces (XQuery 3.1, section C.2) and no decimal
    /// formats.
    #[must_use]
    pub fn predeclared() -> Self {
        StaticScope {
            namespaces: lower::PREDECLARED
                .iter()
                .map(|(p, u)| (Arc::from(*p), Arc::from(*u)))
                .collect(),
            decimal_formats: Arc::from(Vec::new()),
            base_uri: None,
            schemas: Schemas::default(),
            construction_strip: false,
            revalidation: None,
            strip_keeps_ids: false,
            typed_copy_clauses: false,
            rising_maps: None,
            builtin_schemas: true,
            module: None,
            documents: 0,
        }
    }
}

/// A `declare (default) decimal-format` of the prolog.
#[derive(Debug, Clone, PartialEq)]
pub struct DecimalFormatDecl {
    /// The format's name; `None` for the default format.
    pub name: Option<VarName>,
    /// The properties as written: `(name, value)`.
    pub properties: Vec<(String, String)>,
}

/// A function declared in the prolog.
#[derive(Debug, Clone, PartialEq)]
pub struct UserFunction {
    /// The function name.
    pub name: VarName,
    /// The parameters.
    pub params: Vec<Param>,
    /// The declared return type.
    pub ret: Option<SeqType>,
    /// The body; `None` for an external function.
    pub body: Option<Arc<Op>>,
    /// Declared `%updating` (XQuery Update): calls produce updates.
    pub updating: bool,
    /// Declared with [`MEMO_ANNOTATION`] or
    /// [`MEMO_UNOBSERVED_ANNOTATION`]: the result depends only on the
    /// arguments, so a call whose arguments hold only nodes and atomic
    /// values may reuse the result of an earlier call with the same
    /// arguments for the rest of the run: nodes compared by identity,
    /// atomic values by type and `op:same-key`.
    pub memo: Memo,
    /// What the evaluator keeps about the body, made the first time the
    /// function runs.
    pub kept: Kept,
}

/// An inline function expression.
#[derive(Debug, Clone, PartialEq)]
pub struct InlineFunction {
    /// The parameters.
    pub params: Vec<Param>,
    /// The declared return type.
    pub ret: Option<SeqType>,
    /// The body.
    pub body: Arc<Op>,
    /// Declared `%updating` (XQuery Update).
    pub updating: bool,
}

/// Where an `insert` expression puts its nodes (XQuery Update).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertPosition {
    /// `into`
    Into,
    /// `as first into`
    AsFirstInto,
    /// `as last into`
    AsLastInto,
    /// `after`
    After,
    /// `before`
    Before,
}

/// What a named function reference names.
#[derive(Debug, Clone, PartialEq)]
pub enum FunctionRef {
    /// A built-in function with this arity.
    Builtin(&'static urdr_xq_functions::BuiltinFunction, usize),
    /// A declared function, by index into the program's functions.
    User(usize),
    /// A built-in function that reads the focus (`fn:name#0`,
    /// `fn:position#0`) or the static context (`fn:function-lookup#2`,
    /// `fn:static-base-uri#0`): the function item keeps the focus and the
    /// module scope where the reference is evaluated.
    Focused(&'static urdr_xq_functions::BuiltinFunction, usize),
    /// The constructor function `xs:T#1`.
    Constructor(AtomicType),
    /// `xs:error#1`, which accepts only the empty sequence.
    ErrorConstructor,
    /// The constructor function of a built-in list type, by its item
    /// type: `xs:NMTOKENS#1` is `ListConstructor(NmToken)`.
    ListConstructor(AtomicType),
    /// The constructor function of a simple type of the in-scope schema
    /// definitions, `s:T#1`: `$v cast as s:T?`, with `T` as its name.
    SchemaConstructor(SchemaTypeRef, urdr_xdm::QName),
}

/// The built-in list type whose items are of type `item`
/// (`xs:NMTOKEN` gives `NMTOKENS`), or `None`.
#[must_use]
pub fn list_type_name(item: AtomicType) -> Option<&'static str> {
    match item {
        AtomicType::NmToken => Some("NMTOKENS"),
        AtomicType::IdRef => Some("IDREFS"),
        AtomicType::Entity => Some("ENTITIES"),
        _ => None,
    }
}

/// The item type of the built-in list type `xs:{local}`, or `None`.
#[must_use]
pub fn list_item_type(local: &str) -> Option<AtomicType> {
    match local {
        "NMTOKENS" => Some(AtomicType::NmToken),
        "IDREFS" => Some(AtomicType::IdRef),
        "ENTITIES" => Some(AtomicType::Entity),
        _ => None,
    }
}

/// A local variable: its name, for messages, and a number unique within
/// the plan, by which the evaluator finds its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalVar {
    /// Unique within one plan.
    pub id: u32,
    /// The variable's name.
    pub name: VarName,
}

/// A clause of a FLWOR expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Clause {
    /// `for $var at $position allowing empty in input`.
    For {
        /// The variable.
        var: LocalVar,
        /// The positional variable.
        position: Option<LocalVar>,
        /// The score variable (`for $x score $s in`, XQuery Full Text).
        score: Option<LocalVar>,
        /// `allowing empty`.
        allowing_empty: bool,
        /// The declared type of each item.
        ty: Option<SeqType>,
        /// The sequence iterated over.
        input: Op,
    },
    /// `let $var := value`.
    Let {
        /// The variable.
        var: LocalVar,
        /// The declared type.
        ty: Option<SeqType>,
        /// The value.
        value: Op,
    },
    /// `where cond`.
    Where(Op),
    /// `count $var`.
    Count(LocalVar),
    /// `order by ...`.
    OrderBy {
        /// `stable order by`. The sort is always stable.
        stable: bool,
        /// The sort keys, most significant first.
        specs: Vec<OrderSpec>,
    },
    /// `for tumbling window` or `for sliding window`.
    Window(Box<Window>),
    /// `group by`: grouping keys are local variables bound just before
    /// (`group by $k := e` is lowered to `let $k := e group by $k`).
    GroupBy {
        /// The grouping variables, each with its collation.
        keys: Vec<(LocalVar, Option<Arc<str>>)>,
        /// The other variables bound by this FLWOR so far: after grouping,
        /// each holds the concatenation of its values in the group.
        others: Vec<LocalVar>,
    },
}

/// A window clause.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// `tumbling` rather than `sliding`.
    pub tumbling: bool,
    /// The window variable.
    pub var: LocalVar,
    /// Its declared type.
    pub ty: Option<SeqType>,
    /// The sequence the windows are taken from.
    pub input: Op,
    /// The start condition.
    pub start: WindowCondition,
    /// The end condition, and whether it is `only end`.
    pub end: Option<(bool, WindowCondition)>,
}

/// The start or end condition of a window clause.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowCondition {
    /// The current-item variable.
    pub current: Option<LocalVar>,
    /// `at $pos`.
    pub position: Option<LocalVar>,
    /// `previous $prev`.
    pub previous: Option<LocalVar>,
    /// `next $next`.
    pub next: Option<LocalVar>,
    /// The `when` expression.
    pub when: Op,
}

/// One `order by` key.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderSpec {
    /// The key expression.
    pub key: Op,
    /// `descending`.
    pub descending: bool,
    /// Whether the empty sequence sorts after every value.
    pub empty_greatest: bool,
    /// The collation URI, if one is given.
    pub collation: Option<Arc<str>>,
}

/// A `typeswitch` case.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeCase {
    /// The case variable.
    pub var: Option<LocalVar>,
    /// The types; the case matches if any does.
    pub types: Vec<SeqType>,
    /// The result.
    pub ret: Op,
}

/// The cases a `typeswitch` begins with that each match exactly one
/// element of one name and nothing else (`case element(p:name)`: no
/// occurrence indicator, no type, no wildcard, one type in the case), by
/// that name. An operand that is one element is looked up here instead
/// of being tried against each case; whatever the table has no case for
/// goes on with the cases after these. The table is a hint: the cases
/// say what the typeswitch means.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NamedCases {
    /// How many cases the table covers: the first `count`.
    pub count: usize,
    /// From a local name to the namespaces (`""` for none) that have a
    /// case, each with the number of its first case.
    by_local: HashMap<Arc<str>, Vec<(Arc<str>, usize)>>,
}

impl NamedCases {
    /// How many leading cases make a table worth having: fewer are
    /// tried in order as fast.
    const MIN: usize = 4;

    /// The table of the cases `cases` begins with, if they are enough.
    #[must_use]
    pub fn of(cases: &[TypeCase]) -> Option<Arc<Self>> {
        let mut table = Self::default();
        for (number, case) in cases.iter().enumerate() {
            let Some((namespace, local)) = case.one_named_element() else {
                break;
            };
            let same_local = table.by_local.entry(Arc::clone(local)).or_default();
            // Of two cases for one name the first is the one that matches.
            if !same_local.iter().any(|(ns, _)| ns == namespace) {
                same_local.push((Arc::clone(namespace), number));
            }
            table.count = number + 1;
        }
        (table.count >= Self::MIN).then(|| Arc::new(table))
    }

    /// The number of the case that matches an element of this name
    /// (`namespace` is `""` for none), if the table has one.
    #[must_use]
    pub fn case(&self, namespace: &str, local: &str) -> Option<usize> {
        let same_local = self.by_local.get(local)?;
        let (_, number) = same_local.iter().find(|(ns, _)| &**ns == namespace)?;
        Some(*number)
    }
}

impl TypeCase {
    /// The namespace and local name of the element this case asks for,
    /// when it matches exactly one element of that name and nothing
    /// else.
    fn one_named_element(&self) -> Option<(&Arc<str>, &Arc<str>)> {
        match self.types.as_slice() {
            [
                SeqType {
                    item:
                        Some(ItemTest::Node(NodeTest::Name {
                            kind: NodeKind::Element,
                            namespace: Some(namespace),
                            local: Some(local),
                        })),
                    occurrence: Occurrence::One,
                },
            ] => Some((namespace, local)),
            _ => None,
        }
    }
}

/// A name test on error codes: `(namespace, local)`, `None` matching any.
pub type ErrorTest = (Option<Arc<str>>, Option<Arc<str>>);

/// A `catch` clause.
#[derive(Debug, Clone, PartialEq)]
pub struct Catch {
    /// The error names it catches: `(namespace, local)`, `None` matching
    /// any.
    pub tests: Vec<ErrorTest>,
    /// The variables `$err:code`, `$err:description`, `$err:value`,
    /// `$err:module`, `$err:line-number`, `$err:column-number` and
    /// `$err:additional`, in that order.
    pub vars: Vec<LocalVar>,
    /// The handler.
    pub body: Op,
}

/// The local names of the variables a `catch` clause binds, in the order
/// of [`Catch::vars`].
pub const CATCH_VARIABLES: [&str; 7] = [
    "code",
    "description",
    "value",
    "module",
    "line-number",
    "column-number",
    "additional",
];

/// A set operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOp {
    /// `union` or `|`.
    Union,
    /// `intersect`.
    Intersect,
    /// `except`.
    Except,
}

/// A node comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeOrder {
    /// `is`.
    Is,
    /// `<<`.
    Precedes,
    /// `>>`.
    Follows,
}

/// The expanded name of a variable.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VarName {
    /// The namespace URI; empty for none.
    pub namespace: Arc<str>,
    /// The local name.
    pub local: Arc<str>,
}

impl fmt::Display for VarName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.namespace.is_empty() {
            write!(f, "${}", self.local)
        } else {
            write!(f, "$Q{{{}}}{}", self.namespace, self.local)
        }
    }
}

/// Where a global variable gets its value.
#[derive(Debug, Clone, PartialEq)]
pub enum VarSource {
    /// An external variable (`declare variable $x external`, or a variable
    /// the host declares for a query without a prolog). Its value is the
    /// one the host supplies; without one, `default` evaluated with the
    /// initial context item; without that, `XPDY0002`.
    External {
        /// The declared type, which a supplied value must match.
        ty: Option<SeqType>,
        /// The default value.
        default: Option<Box<Op>>,
    },
    /// A variable with an initializing expression, evaluated with the
    /// initial context item.
    Declared {
        /// The declared type, which the value must match.
        ty: Option<SeqType>,
        /// The initializing expression.
        value: Box<Op>,
    },
}

/// A sequence type, for checking variable values (`XPTY0004` if a value
/// does not match).
#[derive(Debug, Clone, PartialEq)]
pub struct SeqType {
    /// The item type; `None` for `empty-sequence()`.
    pub item: Option<ItemTest>,
    /// How many items.
    pub occurrence: Occurrence,
}

/// An item type.
#[derive(Debug, Clone, PartialEq)]
pub enum ItemTest {
    /// `item()`
    Any,
    /// An atomic type: matches values of that type or a subtype.
    Atomic(AtomicType),
    /// `xs:numeric`, the union of `xs:double`, `xs:float` and
    /// `xs:decimal`.
    Numeric,
    /// A node kind test.
    Node(NodeTest),
    /// `map(*)`
    AnyMap,
    /// `array(*)`
    AnyArray,
    /// `function(*)`
    AnyFunction,
    /// `xs:error`, the XSD 1.1 union type with no members: no item has
    /// it, so `xs:error?` holds only the empty sequence.
    Error,
    /// A generalized atomic type of the in-scope schema definitions: an
    /// atomic type, or a union of atomic types (SA-06).
    Schema(SchemaTypeRef),
    /// `function(T1, ..., Tn) as R`: a function of that arity whose
    /// parameter types accept `T1` to `Tn` and whose result type is
    /// within `R` (XPath 3.1, section 2.5.6.2).
    Function {
        /// The parameter types.
        params: Vec<SeqType>,
        /// The result type.
        ret: Box<SeqType>,
    },
    /// `map(K, V)`: every key is a `K`, every value a `V`.
    Map(AtomicType, Box<SeqType>),
    /// `array(T)`: every member is a `T`.
    Array(Box<SeqType>),
}

/// An occurrence indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occurrence {
    /// Exactly one item.
    One,
    /// `?`
    Optional,
    /// `*`
    ZeroOrMore,
    /// `+`
    OneOrMore,
}

impl Occurrence {
    /// Whether a sequence of `n` items has this occurrence.
    #[must_use]
    pub fn allows(self, n: usize) -> bool {
        match self {
            Self::One => n == 1,
            Self::Optional => n <= 1,
            Self::ZeroOrMore => true,
            Self::OneOrMore => n >= 1,
        }
    }
}

/// `n` if the predicate `op` is `position() le n` or `position() lt
/// n + 1` (or `<=`, `<`) with `n` an integer literal: it keeps the first
/// `n` items, and every item after them fails it.
#[must_use]
pub fn position_limit(op: &Op) -> Option<usize> {
    let (cmp, lhs, rhs) = match &op.kind {
        OpKind::GeneralComparison { op, lhs, rhs } | OpKind::ValueComparison { op, lhs, rhs } => {
            (*op, lhs, rhs)
        }
        _ => return None,
    };
    if lhs.kind != OpKind::Position {
        return None;
    }
    let OpKind::Literal(v) = &rhs.kind else {
        return None;
    };
    let urdr_xdm::Payload::Integer(i) = v.payload() else {
        return None;
    };
    let k = i.to_i64()?;
    let n = match cmp {
        Comparison::Le => k,
        Comparison::Lt => k.saturating_sub(1),
        _ => return None,
    };
    Some(usize::try_from(n.max(0)).unwrap_or(usize::MAX))
}

impl OpKind {
    /// Whether the operator always returns a single `xs:boolean`, so a
    /// predicate made of it can never be positional.
    #[must_use]
    pub fn is_boolean(&self) -> bool {
        matches!(
            self,
            OpKind::GeneralComparison { .. }
                | OpKind::ValueComparison { .. }
                | OpKind::And(..)
                | OpKind::Or(..)
                | OpKind::Quantified { .. }
                | OpKind::FtContains { .. }
                | OpKind::InstanceOf { .. }
                | OpKind::NodeComparison { .. }
        ) || matches!(
            self,
            OpKind::Call { function, .. }
                if function.namespace == urdr_xq_functions::Namespace::Fn
                    && BOOLEAN_FUNCTIONS.contains(&function.local)
        )
    }
}

/// Built-in functions that always return one `xs:boolean`.
const BOOLEAN_FUNCTIONS: [&str; 15] = [
    "boolean",
    "contains",
    "contains-token",
    "deep-equal",
    "doc-available",
    "empty",
    "ends-with",
    "exists",
    "false",
    "has-children",
    "lang",
    "matches",
    "not",
    "starts-with",
    "true",
];

/// An error found while lowering a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanError {
    /// The error code's namespace: [`ERR_NAMESPACE`] or [`URDR_NAMESPACE`].
    pub namespace: &'static str,
    /// The local part of the error code, such as `XPST0003` or `NIMP0001`.
    pub code: &'static str,
    /// A human-readable message.
    pub message: String,
    /// Where the problem is.
    pub span: Span,
}

impl PlanError {
    /// A W3C error.
    #[must_use]
    pub fn w3c(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            namespace: ERR_NAMESPACE,
            code,
            message: message.into(),
            span,
        }
    }

    /// `urdr:NIMP0001`: the query uses a feature the evaluator does not
    /// support yet.
    #[must_use]
    pub fn not_implemented(what: impl fmt::Display, span: Span) -> Self {
        Self {
            namespace: URDR_NAMESPACE,
            code: "NIMP0001",
            message: format!("{what} is not implemented yet"),
            span,
        }
    }

    /// The code with its conventional prefix, such as `err:XPST0003`.
    #[must_use]
    pub fn prefixed_code(&self) -> String {
        let prefix = if self.namespace == URDR_NAMESPACE {
            "urdr"
        } else {
            "err"
        };
        format!("{prefix}:{}", self.code)
    }
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.prefixed_code(), self.message)
    }
}

impl std::error::Error for PlanError {}
