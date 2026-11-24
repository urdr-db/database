//! The abstract syntax tree.
//!
//! The tree is typed and owned. Every expression and name carries the [`Span`]
//! of its source text. Names are kept as written (prefix and local part, or a
//! `Q{uri}` literal); resolving prefixes is the analyzer's job. Parenthesized
//! expressions are not kept as nodes: `(e)` is just `e`, and `()` is an empty
//! [`ExprKind::Sequence`]. Abbreviated steps are expanded (`@a` is
//! `attribute::a`, `..` is `parent::node()`).

use crate::span::Span;

pub use crate::ft::*;

/// A name as written in the query: an NCName, a lexical QName or a URI-qualified name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    /// The prefix, for a lexical QName with one.
    pub prefix: Option<String>,
    /// The namespace URI, for a URI-qualified name (`Q{uri}local`).
    pub uri: Option<String>,
    /// The local part.
    pub local: String,
    /// Where the name is written.
    pub span: Span,
}

/// A whole query or library module.
#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    /// The version declaration, if any.
    pub version: Option<VersionDecl>,
    /// The module declaration of a library module.
    pub module_decl: Option<ModuleDecl>,
    /// The prolog declarations, in order.
    pub prolog: Vec<PrologDecl>,
    /// The query body of a main module; `None` for a library module.
    pub body: Option<Expr>,
    /// The whole module.
    pub span: Span,
}

/// `xquery version "3.1" encoding "UTF-8";`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDecl {
    /// The declared version string.
    pub version: Option<String>,
    /// The declared encoding.
    pub encoding: Option<String>,
    /// Where the declaration is written.
    pub span: Span,
}

/// `module namespace prefix = "uri";`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleDecl {
    /// The module prefix.
    pub prefix: String,
    /// The module namespace URI.
    pub uri: String,
    /// Where the declaration is written.
    pub span: Span,
}

/// An annotation such as `%public` or `%rest:path("/x")`.
#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    /// The annotation name.
    pub name: Name,
    /// The literal arguments.
    pub values: Vec<Literal>,
}

/// One prolog declaration.
#[derive(Debug, Clone, PartialEq)]
pub enum PrologDecl {
    /// `declare default element|function namespace "uri";`
    DefaultNamespace {
        /// `true` for `element`, `false` for `function`.
        element: bool,
        /// The namespace URI.
        uri: String,
        /// The declaration's span.
        span: Span,
    },
    /// `declare boundary-space preserve|strip;`
    BoundarySpace {
        /// `true` for `preserve`.
        preserve: bool,
        /// The declaration's span.
        span: Span,
    },
    /// `declare default collation "uri";`
    DefaultCollation {
        /// The collation URI.
        uri: String,
        /// The declaration's span.
        span: Span,
    },
    /// `declare base-uri "uri";`
    BaseUri {
        /// The base URI.
        uri: String,
        /// The declaration's span.
        span: Span,
    },
    /// `declare construction preserve|strip;`
    Construction {
        /// `true` for `preserve`.
        preserve: bool,
        /// The declaration's span.
        span: Span,
    },
    /// `declare ordering ordered|unordered;`
    OrderingMode {
        /// `true` for `ordered`.
        ordered: bool,
        /// The declaration's span.
        span: Span,
    },
    /// `declare default order empty greatest|least;`
    EmptyOrder {
        /// `true` for `greatest`.
        greatest: bool,
        /// The declaration's span.
        span: Span,
    },
    /// `declare copy-namespaces preserve|no-preserve, inherit|no-inherit;`
    CopyNamespaces {
        /// `true` for `preserve`.
        preserve: bool,
        /// `true` for `inherit`.
        inherit: bool,
        /// The declaration's span.
        span: Span,
    },
    /// `declare (default) decimal-format name? prop = "value" ...;`
    DecimalFormat {
        /// The format name; `None` for the default format.
        name: Option<Name>,
        /// Property names and values, as written.
        properties: Vec<(String, String)>,
        /// The declaration's span.
        span: Span,
    },
    /// `declare namespace prefix = "uri";`
    Namespace {
        /// The prefix.
        prefix: String,
        /// The namespace URI.
        uri: String,
        /// The declaration's span.
        span: Span,
    },
    /// `import schema ...;`
    SchemaImport {
        /// `namespace prefix =`, if given.
        prefix: Option<String>,
        /// `true` for `default element namespace`.
        default_element: bool,
        /// The target namespace.
        uri: String,
        /// Location hints.
        locations: Vec<String>,
        /// The declaration's span.
        span: Span,
    },
    /// `import module ...;`
    ModuleImport {
        /// `namespace prefix =`, if given.
        prefix: Option<String>,
        /// The module namespace.
        uri: String,
        /// Location hints.
        locations: Vec<String>,
        /// The declaration's span.
        span: Span,
    },
    /// `declare context item (as type)? (:= value | external (:= default)?);`
    ContextItem {
        /// The declared type.
        ty: Option<ItemType>,
        /// `true` if declared `external`.
        external: bool,
        /// The value, or the default value of an external declaration.
        value: Option<Expr>,
        /// The declaration's span.
        span: Span,
    },
    /// `declare %ann variable $name (as type)? (:= value | external (:= default)?);`
    Variable {
        /// Annotations.
        annotations: Vec<Annotation>,
        /// The variable name.
        name: Name,
        /// The declared type.
        ty: Option<SequenceType>,
        /// `true` if declared `external`.
        external: bool,
        /// The value, or the default value of an external declaration.
        value: Option<Expr>,
        /// The declaration's span.
        span: Span,
    },
    /// `declare %ann function name($p as t, ...) as t { body };` or `external;`
    Function {
        /// Annotations.
        annotations: Vec<Annotation>,
        /// The function name.
        name: Name,
        /// Parameters.
        params: Vec<Param>,
        /// The declared return type.
        ret: Option<SequenceType>,
        /// `true` for an external function, which has no body.
        external: bool,
        /// The body; `None` for an external function or `{}`.
        body: Option<Expr>,
        /// The declaration's span.
        span: Span,
    },
    /// `declare revalidation strict|lax|skip;` (XQuery Update Facility).
    Revalidation {
        /// The mode.
        mode: Revalidation,
        /// The declaration's span.
        span: Span,
    },
    /// `declare ft-option using …;` (XQuery Full Text): the default
    /// match options.
    FtOption {
        /// The options, in the order written.
        options: Vec<FtMatchOption>,
        /// The declaration's span.
        span: Span,
    },
    /// `declare option name "value";`
    Option {
        /// The option name.
        name: Name,
        /// The option value.
        value: String,
        /// The declaration's span.
        span: Span,
    },
}

/// A function parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// The parameter name.
    pub name: Name,
    /// The declared type.
    pub ty: Option<SequenceType>,
}

/// An expression with its span.
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    /// What kind of expression it is.
    pub kind: ExprKind,
    /// Where it is written.
    pub span: Span,
}

impl Expr {
    /// Creates an expression.
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

/// A literal value, as written (numbers) or with escapes resolved (strings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Literal {
    /// An integer literal's digits.
    Integer(String),
    /// A decimal literal's text.
    Decimal(String),
    /// A double literal's text.
    Double(String),
    /// A string literal's value.
    String(String),
}

/// Binary operators, in no particular order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum BinaryOp {
    Or,
    And,
    // General comparisons.
    GenEq,
    GenNe,
    GenLt,
    GenLe,
    GenGt,
    GenGe,
    // Value comparisons.
    ValEq,
    ValNe,
    ValLt,
    ValLe,
    ValGt,
    ValGe,
    // Node comparisons.
    Is,
    Precedes,
    Follows,
    Concat,
    Range,
    Add,
    Sub,
    Mul,
    Div,
    IDiv,
    Mod,
    Union,
    Intersect,
    Except,
    SimpleMap,
}

impl BinaryOp {
    /// The operator as written (the keyword form for `union`).
    pub fn symbol(self) -> &'static str {
        use BinaryOp::*;
        match self {
            Or => "or",
            And => "and",
            GenEq => "=",
            GenNe => "!=",
            GenLt => "<",
            GenLe => "<=",
            GenGt => ">",
            GenGe => ">=",
            ValEq => "eq",
            ValNe => "ne",
            ValLt => "lt",
            ValLe => "le",
            ValGt => "gt",
            ValGe => "ge",
            Is => "is",
            Precedes => "<<",
            Follows => ">>",
            Concat => "||",
            Range => "to",
            Add => "+",
            Sub => "-",
            Mul => "*",
            Div => "div",
            IDiv => "idiv",
            Mod => "mod",
            Union => "union",
            Intersect => "intersect",
            Except => "except",
            SimpleMap => "!",
        }
    }
}

/// An argument of a function call: an expression or a `?` placeholder.
#[derive(Debug, Clone, PartialEq)]
pub enum Argument {
    /// An argument expression.
    Expr(Expr),
    /// `?`, for partial function application.
    Placeholder(Span),
}

/// The key of a lookup (`?key`).
#[derive(Debug, Clone, PartialEq)]
pub enum KeySpecifier {
    /// `?name`
    Name(String),
    /// `?42`
    Integer(String),
    /// `?(expr)`
    Expr(Box<Expr>),
    /// `?*`
    Wildcard,
}

/// What follows `=>`.
#[derive(Debug, Clone, PartialEq)]
pub enum ArrowTarget {
    /// A static function name.
    Name(Name),
    /// A variable reference or parenthesized expression.
    Expr(Box<Expr>),
}

/// The start of a path expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRoot {
    /// A relative path.
    Relative,
    /// `/`
    Root,
    /// `//`
    RootDescendants,
}

/// A step of a path.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// `true` if the step is preceded by `//` rather than `/` (ignored for the first step).
    pub descendants: bool,
    /// The step itself.
    pub kind: StepKind,
    /// Where the step is written.
    pub span: Span,
}

/// An axis step or a postfix expression used as a step.
#[derive(Debug, Clone, PartialEq)]
pub enum StepKind {
    /// `axis::test[predicates]`
    Axis {
        /// The axis.
        axis: Axis,
        /// The node test.
        test: NodeTest,
        /// Predicates.
        predicates: Vec<Expr>,
    },
    /// Any other expression.
    Expr(Box<Expr>),
}

/// The thirteen axes.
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
    Namespace,
    Parent,
    Ancestor,
    PrecedingSibling,
    Preceding,
    AncestorOrSelf,
}

impl Axis {
    /// The axis name.
    pub fn name(self) -> &'static str {
        use Axis::*;
        match self {
            Child => "child",
            Descendant => "descendant",
            Attribute => "attribute",
            SelfAxis => "self",
            DescendantOrSelf => "descendant-or-self",
            FollowingSibling => "following-sibling",
            Following => "following",
            Namespace => "namespace",
            Parent => "parent",
            Ancestor => "ancestor",
            PrecedingSibling => "preceding-sibling",
            Preceding => "preceding",
            AncestorOrSelf => "ancestor-or-self",
        }
    }

    /// Looks an axis up by name.
    pub fn from_name(name: &str) -> Option<Axis> {
        use Axis::*;
        [
            Child,
            Descendant,
            Attribute,
            SelfAxis,
            DescendantOrSelf,
            FollowingSibling,
            Following,
            Namespace,
            Parent,
            Ancestor,
            PrecedingSibling,
            Preceding,
            AncestorOrSelf,
        ]
        .into_iter()
        .find(|a| a.name() == name)
    }
}

/// A node test.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeTest {
    /// A kind test.
    Kind(KindTest),
    /// A name test.
    Name(NameTest),
}

/// A name test.
#[derive(Debug, Clone, PartialEq)]
pub enum NameTest {
    /// A name.
    Name(Name),
    /// `*`
    Any,
    /// `prefix:*`
    Prefix(String),
    /// `*:local`
    Local(String),
    /// `Q{uri}*`
    Uri(String),
}

/// A kind test.
#[derive(Debug, Clone, PartialEq)]
pub enum KindTest {
    /// `node()`
    AnyKind,
    /// `document-node()`, optionally with an element or schema-element test.
    Document(Option<Box<KindTest>>),
    /// `element()`, `element(name)`, `element(name, type)`, `element(name, type?)`.
    Element {
        /// The element name or `*`; `None` for `element()`.
        name: Option<NameTest>,
        /// The type name and whether it is nillable (`?`).
        ty: Option<(Name, bool)>,
    },
    /// `attribute()`, `attribute(name)`, `attribute(name, type)`.
    Attribute {
        /// The attribute name or `*`.
        name: Option<NameTest>,
        /// The type name.
        ty: Option<Name>,
    },
    /// `schema-element(name)`
    SchemaElement(Name),
    /// `schema-attribute(name)`
    SchemaAttribute(Name),
    /// `processing-instruction()` with an optional target.
    Pi(Option<String>),
    /// `comment()`
    Comment,
    /// `text()`
    Text,
    /// `namespace-node()`
    NamespaceNode,
}

/// An occurrence indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occurrence {
    /// Exactly one.
    One,
    /// `?`
    Optional,
    /// `*`
    ZeroOrMore,
    /// `+`
    OneOrMore,
}

/// A sequence type.
#[derive(Debug, Clone, PartialEq)]
pub enum SequenceType {
    /// `empty-sequence()`
    Empty,
    /// An item type with an occurrence indicator.
    Item(ItemType, Occurrence),
}

/// An item type.
#[derive(Debug, Clone, PartialEq)]
pub enum ItemType {
    /// A kind test.
    Kind(KindTest),
    /// `item()`
    AnyItem,
    /// An atomic or union type name.
    Atomic(Name),
    /// `function(*)`
    AnyFunction(Vec<Annotation>),
    /// `function(T, ...) as R`
    Function {
        /// Annotations.
        annotations: Vec<Annotation>,
        /// Parameter types.
        params: Vec<SequenceType>,
        /// Return type.
        ret: Box<SequenceType>,
    },
    /// `map(*)`
    AnyMap,
    /// `map(K, V)`
    Map(Name, Box<SequenceType>),
    /// `array(*)`
    AnyArray,
    /// `array(T)`
    Array(Box<SequenceType>),
}

/// A single type in `cast as` and `castable as`: an atomic type name and whether `?` follows.
#[derive(Debug, Clone, PartialEq)]
pub struct SingleType {
    /// The type name.
    pub name: Name,
    /// `true` if followed by `?`.
    pub optional: bool,
}

/// A FLWOR clause.
#[derive(Debug, Clone, PartialEq)]
pub enum Clause {
    /// `for $x (as T)? (allowing empty)? (at $i)? in e, ...`
    For(Vec<ForBinding>),
    /// `let $x (as T)? := e, ...`
    Let(Vec<LetBinding>),
    /// `for tumbling|sliding window ...`
    Window(Box<WindowClause>),
    /// `where e`
    Where(Expr),
    /// `group by ...`
    GroupBy(Vec<GroupingSpec>),
    /// `(stable)? order by ...`
    OrderBy {
        /// `true` for `stable order by`.
        stable: bool,
        /// The order specifications.
        specs: Vec<OrderSpec>,
    },
    /// `count $x`
    Count(Name),
    /// `for $x … score $s in e` (XQuery Full Text): a `for` binding with a
    /// score variable. A `for` clause with several bindings is a series of
    /// clauses, so each binding with a score variable is a clause of its
    /// own.
    ForScore {
        /// The binding.
        binding: Box<ForBinding>,
        /// The score variable.
        score: Name,
    },
    /// `let score $s := e` (XQuery Full Text): binds the score of `e`.
    LetScore {
        /// The score variable.
        score: Name,
        /// The expression scored.
        expr: Expr,
    },
}

/// One binding of a `for` clause.
#[derive(Debug, Clone, PartialEq)]
pub struct ForBinding {
    /// The variable.
    pub var: Name,
    /// The declared type.
    pub ty: Option<SequenceType>,
    /// `allowing empty`.
    pub allowing_empty: bool,
    /// The positional variable (`at $i`).
    pub position: Option<Name>,
    /// The binding sequence.
    pub expr: Expr,
}

/// One binding of a `let` clause.
#[derive(Debug, Clone, PartialEq)]
pub struct LetBinding {
    /// The variable.
    pub var: Name,
    /// The declared type.
    pub ty: Option<SequenceType>,
    /// The bound expression.
    pub expr: Expr,
}

/// A window clause.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowClause {
    /// `true` for `tumbling`, `false` for `sliding`.
    pub tumbling: bool,
    /// The window variable.
    pub var: Name,
    /// Its declared type.
    pub ty: Option<SequenceType>,
    /// The binding sequence.
    pub expr: Expr,
    /// The start condition.
    pub start: WindowCondition,
    /// The end condition, and whether it is `only end`.
    pub end: Option<(bool, WindowCondition)>,
}

/// A window start or end condition.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowCondition {
    /// The current-item variable.
    pub current: Option<Name>,
    /// `at $pos`.
    pub position: Option<Name>,
    /// `previous $prev`.
    pub previous: Option<Name>,
    /// `next $next`.
    pub next: Option<Name>,
    /// The `when` expression.
    pub when: Expr,
}

/// One grouping specification.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupingSpec {
    /// The grouping variable.
    pub var: Name,
    /// Its declared type.
    pub ty: Option<SequenceType>,
    /// `:= e`, if given.
    pub expr: Option<Expr>,
    /// `collation "uri"`.
    pub collation: Option<String>,
}

/// One order specification.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderSpec {
    /// The ordering key.
    pub expr: Expr,
    /// `Some(true)` for `descending`, `Some(false)` for `ascending`.
    pub descending: Option<bool>,
    /// `Some(true)` for `empty greatest`, `Some(false)` for `empty least`.
    pub empty_greatest: Option<bool>,
    /// `collation "uri"`.
    pub collation: Option<String>,
}

/// A `case` of a typeswitch.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeswitchCase {
    /// `case $v as`.
    pub var: Option<Name>,
    /// The sequence types, separated by `|`.
    pub types: Vec<SequenceType>,
    /// The result expression.
    pub ret: Expr,
}

/// A `case` of a switch.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchCase {
    /// The case operands.
    pub operands: Vec<Expr>,
    /// The result expression.
    pub ret: Expr,
}

/// A `catch` clause.
#[derive(Debug, Clone, PartialEq)]
pub struct CatchClause {
    /// The error name tests, separated by `|`.
    pub tests: Vec<NameTest>,
    /// The handler.
    pub body: Expr,
}

/// A pragma: `(# name contents #)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Pragma {
    /// The pragma name.
    pub name: Name,
    /// The contents, without the leading whitespace.
    pub contents: String,
}

/// Validation mode of a `validate` expression.
#[derive(Debug, Clone, PartialEq)]
pub enum ValidationMode {
    /// `validate { }`
    Default,
    /// `validate lax { }`
    Lax,
    /// `validate strict { }`
    Strict,
    /// `validate type T { }`
    Type(Name),
}

/// A part of a string constructor.
#[derive(Debug, Clone, PartialEq)]
pub enum StringPart {
    /// Literal text.
    Text(String),
    /// `` `{ e }` ``, possibly empty.
    Interpolation(Option<Box<Expr>>),
}

/// A direct attribute.
#[derive(Debug, Clone, PartialEq)]
pub struct DirAttribute {
    /// The attribute name.
    pub name: Name,
    /// The value parts.
    pub value: Vec<DirAttrPart>,
}

/// A part of a direct attribute value.
#[derive(Debug, Clone, PartialEq)]
pub enum DirAttrPart {
    /// Literal characters (escaped quotes and braces resolved).
    Text(String),
    /// A character or predefined entity reference, as its value.
    Ref(String),
    /// An enclosed expression (possibly empty).
    Enclosed(Option<Box<Expr>>),
}

/// A part of direct element content.
#[derive(Debug, Clone, PartialEq)]
pub enum DirContent {
    /// Literal characters (escaped braces resolved).
    Text(String),
    /// A character or predefined entity reference, as its value.
    Ref(String),
    /// A CDATA section's contents.
    CData(String),
    /// An enclosed expression (possibly empty).
    Enclosed(Option<Box<Expr>>),
    /// A nested direct constructor.
    Constructor(Box<Expr>),
}

/// The name part of a computed constructor.
#[derive(Debug, Clone, PartialEq)]
pub enum CompName {
    /// A static name.
    Name(Name),
    /// `{ e }`
    Expr(Box<Expr>),
}

/// Kinds of expression.
#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    /// `e1, e2, ...`; `()` is an empty sequence.
    Sequence(Vec<Expr>),
    /// A literal.
    Literal(Literal),
    /// `$name`
    VarRef(Name),
    /// `.`
    ContextItem,
    /// `name(args)`
    FunctionCall {
        /// The function name.
        name: Name,
        /// The arguments.
        args: Vec<Argument>,
    },
    /// `name#arity`
    NamedFunctionRef {
        /// The function name.
        name: Name,
        /// The arity digits.
        arity: String,
    },
    /// `%ann function($p as T) as R { body }`
    InlineFunction {
        /// Annotations.
        annotations: Vec<Annotation>,
        /// Parameters.
        params: Vec<Param>,
        /// The return type.
        ret: Option<Box<SequenceType>>,
        /// The body; `None` for `{}`.
        body: Option<Box<Expr>>,
    },
    /// `map { k: v, ... }`
    Map(Vec<(Expr, Expr)>),
    /// `[a, b]`
    SquareArray(Vec<Expr>),
    /// `array { e }`
    CurlyArray(Option<Box<Expr>>),
    /// `?key` with the context item as base.
    UnaryLookup(KeySpecifier),
    /// `base?key`
    Lookup {
        /// The base expression.
        base: Box<Expr>,
        /// The key.
        key: KeySpecifier,
    },
    /// `base[predicate]`
    Filter {
        /// The base expression.
        base: Box<Expr>,
        /// The predicate.
        predicate: Box<Expr>,
    },
    /// `base(args)`
    DynamicCall {
        /// The function expression.
        base: Box<Expr>,
        /// The arguments.
        args: Vec<Argument>,
    },
    /// A path expression.
    Path {
        /// How the path starts.
        root: PathRoot,
        /// The steps (empty for a lone `/`).
        steps: Vec<Step>,
    },
    /// A binary operator.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// Left operand.
        lhs: Box<Expr>,
        /// Right operand.
        rhs: Box<Expr>,
    },
    /// Unary `-` (`negate: true`) or `+`.
    Unary {
        /// `true` for `-`.
        negate: bool,
        /// The operand.
        expr: Box<Expr>,
    },
    /// `base => f(args)`
    Arrow {
        /// The base expression.
        base: Box<Expr>,
        /// The function.
        target: ArrowTarget,
        /// The remaining arguments.
        args: Vec<Argument>,
    },
    /// `e instance of T`
    InstanceOf(Box<Expr>, Box<SequenceType>),
    /// `e treat as T`
    TreatAs(Box<Expr>, Box<SequenceType>),
    /// `e castable as T`
    CastableAs(Box<Expr>, SingleType),
    /// `e cast as T`
    CastAs(Box<Expr>, SingleType),
    /// `if (c) then a else b`
    If {
        /// The condition.
        cond: Box<Expr>,
        /// The `then` branch.
        then: Box<Expr>,
        /// The `else` branch.
        otherwise: Box<Expr>,
    },
    /// `switch (e) case ... default return ...`
    Switch {
        /// The operand.
        operand: Box<Expr>,
        /// Cases.
        cases: Vec<SwitchCase>,
        /// The default result.
        default: Box<Expr>,
    },
    /// `typeswitch (e) case ... default ...`
    Typeswitch {
        /// The operand.
        operand: Box<Expr>,
        /// Cases.
        cases: Vec<TypeswitchCase>,
        /// The default variable.
        default_var: Option<Name>,
        /// The default result.
        default: Box<Expr>,
    },
    /// `some|every $x in e satisfies c`
    Quantified {
        /// `true` for `every`.
        every: bool,
        /// Bindings.
        bindings: Vec<(Name, Option<SequenceType>, Expr)>,
        /// The condition.
        satisfies: Box<Expr>,
    },
    /// A FLWOR expression.
    Flwor {
        /// Clauses, starting with `for`, `let` or a window clause.
        clauses: Vec<Clause>,
        /// The `return` expression.
        ret: Box<Expr>,
    },
    /// `try { e } catch ... { h }`
    TryCatch {
        /// The guarded expression (possibly empty).
        body: Option<Box<Expr>>,
        /// Catch clauses.
        catches: Vec<CatchClause>,
    },
    /// `ordered { e }`
    Ordered(Option<Box<Expr>>),
    /// `unordered { e }`
    Unordered(Option<Box<Expr>>),
    /// `(# pragma #) { e }`
    Extension {
        /// The pragmas.
        pragmas: Vec<Pragma>,
        /// The body (possibly empty).
        body: Option<Box<Expr>>,
    },
    /// `validate mode { e }`
    Validate {
        /// The validation mode.
        mode: ValidationMode,
        /// The expression to validate.
        body: Box<Expr>,
    },
    /// ``` ``[ ... ]`` ```
    StringConstructor(Vec<StringPart>),
    /// `<name attrs>content</name>`
    DirElement {
        /// The element name.
        name: Name,
        /// The attributes, including namespace declarations.
        attributes: Vec<DirAttribute>,
        /// The content.
        content: Vec<DirContent>,
    },
    /// `<!-- text -->`
    DirComment(String),
    /// `<?target content?>`
    DirPi {
        /// The target.
        target: String,
        /// The content, without leading whitespace.
        content: String,
    },
    /// `document { e }`
    CompDocument(Option<Box<Expr>>),
    /// `element name { e }`
    CompElement(CompName, Option<Box<Expr>>),
    /// `attribute name { e }`
    CompAttribute(CompName, Option<Box<Expr>>),
    /// `namespace prefix { uri }`
    CompNamespace(CompName, Option<Box<Expr>>),
    /// `text { e }`
    CompText(Option<Box<Expr>>),
    /// `comment { e }`
    CompComment(Option<Box<Expr>>),
    /// `processing-instruction name { e }`
    CompPi(CompName, Option<Box<Expr>>),
    /// `insert node(s) source (as first|as last)? into|after|before target`
    /// (XQuery Update Facility).
    Insert {
        /// The nodes to insert.
        source: Box<Expr>,
        /// Where they go, relative to the target.
        position: InsertPosition,
        /// The target node.
        target: Box<Expr>,
        /// `true` if written `nodes`.
        plural: bool,
    },
    /// `delete node(s) target` (XQuery Update Facility).
    Delete {
        /// The nodes to delete.
        target: Box<Expr>,
        /// `true` if written `nodes`.
        plural: bool,
    },
    /// `replace (value of)? node target with replacement` (XQuery Update
    /// Facility).
    Replace {
        /// `true` for `replace value of node`.
        value_of: bool,
        /// The node to replace, or whose value to replace.
        target: Box<Expr>,
        /// The replacement.
        replacement: Box<Expr>,
    },
    /// `rename node target as name` (XQuery Update Facility).
    Rename {
        /// The node to rename.
        target: Box<Expr>,
        /// The new name.
        name: Box<Expr>,
    },
    /// `copy $v := e, ... modify m return r` (XQuery Update Facility).
    CopyModify {
        /// The copied variables and the expressions they copy.
        bindings: Vec<(Name, Expr)>,
        /// The updating expression applied to the copies.
        modify: Box<Expr>,
        /// The result.
        ret: Box<Expr>,
    },
    /// `base transform with { modify }` (XQuery Update Facility 3.0).
    TransformWith {
        /// The nodes to copy.
        base: Box<Expr>,
        /// The updating expression applied to each copy; `None` for `{}`.
        modify: Option<Box<Expr>>,
    },
    /// `invoke updating f(args)` (XQuery Update Facility 3.0).
    InvokeUpdating {
        /// The function expression.
        function: Box<Expr>,
        /// The arguments.
        args: Vec<Expr>,
    },
    /// `expr contains text selection (without content ignore)?` (XQuery
    /// and XPath Full Text).
    FtContains {
        /// The nodes or strings searched.
        expr: Box<Expr>,
        /// The full-text query.
        selection: Box<FtSelection>,
        /// `without content e`: nodes whose text is left out.
        ignore: Option<Box<Expr>>,
    },
}

/// Where `insert` puts its nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertPosition {
    /// `into`: among the target's children, at a place the processor
    /// chooses (Urdr appends them, like `as last into`).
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

/// The revalidation mode of `declare revalidation` (XQuery Update
/// Facility).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revalidation {
    /// `strict`
    Strict,
    /// `lax`
    Lax,
    /// `skip`
    Skip,
}
