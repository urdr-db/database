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
//!   `descendant::T` when the child step's predicates cannot be positional,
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
//! exactly as the query does (decision 52). [`range_scans`] lists them.
//!
//! [`explain`] writes a plan as indented text.
//!
//! So far lowering covers what Phase 1 slice 1 needs: literals, the context
//! item, sequences, path expressions on every axis but `namespace`, name
//! and kind tests, predicates and filters, `and`, `or`, and general and
//! value comparisons. Everything else is reported as
//! [`PlanError::not_implemented`] (`urdr:NIMP0001`).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod explain;
mod index;
mod lower;
mod range;

use std::fmt;
use std::sync::Arc;

pub use explain::explain;
pub use index::{IndexPath, IndexStep, index_scans, use_path_index};
pub use lower::lower;
pub use range::{
    KeyKind, RangeBound, RangeField, RangeIndexSpec, RangeScanRef, operand_fits, range_scans,
    same_expression, use_range_indexes,
};
pub use urdr_xq_syntax::Span;
pub use urdr_xsd_types::Comparison;

use urdr_xdm::{AtomicType, AtomicValue, NodeKind};

/// The namespace of W3C error codes (`err:` prefix).
pub const ERR_NAMESPACE: &str = "http://www.w3.org/2005/xqt-errors";
/// The namespace of Urdr's own error codes (`urdr:` prefix).
pub const URDR_NAMESPACE: &str = "urn:urdr:errors";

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
    /// attribute axis, elements elsewhere.
    #[must_use]
    pub fn principal_kind(self) -> NodeKind {
        if self == Axis::Attribute {
            NodeKind::Attribute
        } else {
            NodeKind::Element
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
    /// The nodes a path index finds for `path` in the context node's
    /// document, in document order. When the host has no index result for
    /// this scan, `fallback` (the original path) is evaluated instead.
    IndexScan {
        /// Identifies the scan within the plan, for the host's results.
        id: usize,
        /// The path to look up.
        path: IndexPath,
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
    /// A reference to a global variable (`$name`).
    Variable {
        /// The variable's name.
        name: VarName,
        /// Where its value comes from.
        source: VarSource,
    },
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
    /// A node kind test.
    Node(NodeTest),
    /// `map(*)`
    AnyMap,
    /// `array(*)`
    AnyArray,
    /// `function(*)`
    AnyFunction,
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
        )
    }
}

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
