//! Streamability analysis (XSLT 3.0 section 19).
//!
//! A processor that offers the streaming feature must check that the
//! constructs a stylesheet declares streamable are *guaranteed
//! streamable*: the template rules of a mode with `streamable="yes"`, and
//! the `xsl:source-document`, `xsl:function`, `xsl:attribute-set`,
//! `xsl:merge-source` and `xsl:accumulator` elements that ask for
//! streaming. Each construct gets a *posture* (how the nodes it returns
//! relate to the streamed document) and a *sweep* (how far it moves the
//! input stream), computed bottom-up from its operands with the rules of
//! section 19: the general streamability rules, the rules for each
//! instruction and expression, the rules for built-in and stylesheet
//! functions, and those for patterns. A declared-streamable construct that
//! fails them is the static error `XTSE3430` (section 19.10).
//!
//! The analysis runs only when [`crate::CompileOptions::streamability`]
//! asks for it: a processor that does not offer streaming runs these
//! constructs without streaming and must not reject them.

mod builtins;
mod expr;
mod instr;

use std::rc::Rc;

use urdr_xq_syntax::ast::{ItemType, KindTest, SequenceType};

use crate::compile::Stylesheet;
use crate::error::Result;
use crate::names::XS_NS;

/// Checks every declared-streamable construct of `s` (section 19.10).
///
/// # Errors
/// `XTSE3430` for the first construct that is declared streamable but is
/// not guaranteed streamable, and `XTSE3155` for a function without
/// parameters that names a streamability category.
pub fn check(s: &Stylesheet) -> Result<()> {
    instr::Analyzer::new(s).check()
}

/// What the streaming executor needs to stream `s`: its streamable modes,
/// and the template rules of those modes that it must give their node
/// whole (see [`crate::generate::StreamGen`]).
#[must_use]
pub fn stream_gen(s: &Stylesheet) -> crate::generate::StreamGen {
    instr::Analyzer::new(s).stream_gen()
}

/// Whether an expression in `e`, at any depth, calls `position()` or
/// `last()`.
pub(crate) fn calls_position(e: &crate::compile::XslElement) -> bool {
    instr::content_any(&e.children, false, &|x| {
        expr::calls(x, &[("position", 0), ("last", 0)], false)
    })
}

/// The posture of a construct (section 19.1): how the nodes it returns
/// relate to the streamed input document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Posture {
    /// No streamed nodes.
    Grounded,
    /// Streamed nodes on the ancestor, attribute or namespace axes.
    Climbing,
    /// Streamed nodes that are peers, in document order.
    Striding,
    /// Streamed nodes that may be nested.
    Crawling,
    /// Streamed nodes anywhere: not streamable.
    Roaming,
}

/// The sweep of a construct (section 19.1): how far it moves the input
/// stream. Ordered from narrowest to widest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Sweep {
    /// Does not move the stream.
    Motionless,
    /// Reads the subtree of the context node.
    Consuming,
    /// Needs data outside the subtree: not streamable.
    FreeRanging,
}

/// How a construct uses the nodes an operand supplies (section 19.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Usage {
    /// Reads the subtrees of the nodes (atomization, copying).
    Absorption,
    /// Looks only at properties of the nodes (name, type, attributes).
    Inspection,
    /// Passes the nodes on.
    Transmission,
    /// Navigates freely from the nodes.
    Navigation,
}

/// A set of fundamental item types (a U-type, section 19.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct UType(u32);

#[allow(dead_code)]
impl UType {
    pub(crate) const NONE: UType = UType(0);
    pub(crate) const DOCUMENT: UType = UType(1);
    pub(crate) const ELEMENT: UType = UType(1 << 1);
    pub(crate) const ATTRIBUTE: UType = UType(1 << 2);
    pub(crate) const TEXT: UType = UType(1 << 3);
    pub(crate) const COMMENT: UType = UType(1 << 4);
    pub(crate) const PI: UType = UType(1 << 5);
    pub(crate) const NAMESPACE: UType = UType(1 << 6);
    pub(crate) const BOOLEAN: UType = UType(1 << 7);
    pub(crate) const DOUBLE: UType = UType(1 << 8);
    pub(crate) const DECIMAL: UType = UType(1 << 9);
    pub(crate) const FLOAT: UType = UType(1 << 10);
    pub(crate) const STRING: UType = UType(1 << 11);
    pub(crate) const DATE_TIME: UType = UType(1 << 12);
    pub(crate) const DATE: UType = UType(1 << 13);
    pub(crate) const TIME: UType = UType(1 << 14);
    pub(crate) const G_YEAR: UType = UType(1 << 15);
    pub(crate) const G_YEAR_MONTH: UType = UType(1 << 16);
    pub(crate) const G_MONTH: UType = UType(1 << 17);
    pub(crate) const G_MONTH_DAY: UType = UType(1 << 18);
    pub(crate) const G_DAY: UType = UType(1 << 19);
    pub(crate) const ANY_URI: UType = UType(1 << 20);
    pub(crate) const QNAME: UType = UType(1 << 21);
    pub(crate) const NOTATION: UType = UType(1 << 22);
    pub(crate) const BASE64_BINARY: UType = UType(1 << 23);
    pub(crate) const HEX_BINARY: UType = UType(1 << 24);
    pub(crate) const DURATION: UType = UType(1 << 25);
    pub(crate) const FUNCTION: UType = UType(1 << 26);
    pub(crate) const UNTYPED_ATOMIC: UType = UType(1 << 27);
    /// The seven node kinds, `U{N}`.
    pub(crate) const NODES: UType = UType(0x7f);
    /// Every atomic type, `U{A}`.
    pub(crate) const ATOMIC: UType = UType(((1 << 26) - 1) & !0x7f | (1 << 27));
    /// `xs:numeric`.
    pub(crate) const NUMERIC: UType = UType((1 << 8) | (1 << 9) | (1 << 10));
    /// Every item, `U{*}`.
    pub(crate) const ANY: UType = UType((1 << 28) - 1);
    /// Nodes that can have children.
    pub(crate) const PARENTS: UType = UType(0b11);

    pub(crate) fn union(self, o: UType) -> UType {
        UType(self.0 | o.0)
    }

    pub(crate) fn intersect(self, o: UType) -> UType {
        UType(self.0 & o.0)
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether every type of `self` is in `o`.
    pub(crate) fn within(self, o: UType) -> bool {
        self.0 & !o.0 == 0
    }

    pub(crate) fn meets(self, o: UType) -> bool {
        self.0 & o.0 != 0
    }

    /// The U-type of an atomic type `xs:local` (or of a type of the
    /// imported schema, which may be any atomic type).
    pub(crate) fn atomic(uri: &str, local: &str) -> UType {
        if uri != XS_NS {
            return UType::ATOMIC;
        }
        match local {
            "boolean" => UType::BOOLEAN,
            "double" => UType::DOUBLE,
            "float" => UType::FLOAT,
            "decimal" | "integer" | "nonPositiveInteger" | "negativeInteger" | "long" | "int"
            | "short" | "byte" | "nonNegativeInteger" | "unsignedLong" | "unsignedInt"
            | "unsignedShort" | "unsignedByte" | "positiveInteger" => UType::DECIMAL,
            "string" | "normalizedString" | "token" | "language" | "NMTOKEN" | "Name"
            | "NCName" | "ID" | "IDREF" | "ENTITY" => UType::STRING,
            "dateTime" | "dateTimeStamp" => UType::DATE_TIME,
            "date" => UType::DATE,
            "time" => UType::TIME,
            "gYear" => UType::G_YEAR,
            "gYearMonth" => UType::G_YEAR_MONTH,
            "gMonth" => UType::G_MONTH,
            "gMonthDay" => UType::G_MONTH_DAY,
            "gDay" => UType::G_DAY,
            "anyURI" => UType::ANY_URI,
            "QName" => UType::QNAME,
            "NOTATION" => UType::NOTATION,
            "base64Binary" => UType::BASE64_BINARY,
            "hexBinary" => UType::HEX_BINARY,
            "duration" | "dayTimeDuration" | "yearMonthDuration" => UType::DURATION,
            "untypedAtomic" => UType::UNTYPED_ATOMIC,
            "numeric" => UType::NUMERIC,
            "error" => UType::NONE,
            _ => UType::ATOMIC,
        }
    }

    /// The U-type of a kind test.
    pub(crate) fn kind(k: &KindTest) -> UType {
        match k {
            KindTest::AnyKind => UType::NODES,
            KindTest::Document(_) => UType::DOCUMENT,
            KindTest::Element { .. } | KindTest::SchemaElement(_) => UType::ELEMENT,
            KindTest::Attribute { .. } | KindTest::SchemaAttribute(_) => UType::ATTRIBUTE,
            KindTest::Pi(_) => UType::PI,
            KindTest::Comment => UType::COMMENT,
            KindTest::Text => UType::TEXT,
            KindTest::NamespaceNode => UType::NAMESPACE,
        }
    }

    /// The U-type of a sequence type, ignoring its occurrence indicator.
    pub(crate) fn of(t: &SequenceType) -> UType {
        match t {
            SequenceType::Empty => UType::NONE,
            SequenceType::Item(i, _) => UType::item(i),
        }
    }

    pub(crate) fn item(i: &ItemType) -> UType {
        match i {
            ItemType::Kind(k) => UType::kind(k),
            ItemType::AnyItem => UType::ANY,
            ItemType::Atomic(n) => UType::atomic(n.uri.as_deref().unwrap_or(""), &n.local),
            ItemType::AnyFunction(_)
            | ItemType::Function { .. }
            | ItemType::AnyMap
            | ItemType::Map(..)
            | ItemType::AnyArray
            | ItemType::Array(_) => UType::FUNCTION,
        }
    }
}

/// A built-in function: the usages of its arguments, whether it returns at
/// most one item, and the U-type of its result.
pub(crate) struct BuiltIn {
    pub(crate) ns: &'static str,
    pub(crate) local: &'static str,
    pub(crate) usages: &'static [Usage],
    pub(crate) max_one: bool,
    pub(crate) result: UType,
}

/// The built-in function `{ns}local` with `arity` arguments.
pub(crate) fn built_in(ns: &str, local: &str, arity: usize) -> Option<&'static BuiltIn> {
    builtins::BUILT_INS
        .iter()
        .find(|b| b.ns == ns && b.local == local && b.usages.len() == arity)
        .or_else(|| {
            // `concat` takes any number of arguments.
            (ns == crate::names::FN_NS && local == "concat" && arity >= 2)
                .then(|| builtins::BUILT_INS.iter().find(|b| b.local == "concat"))
                .flatten()
        })
}

/// The posture, sweep and static type of a construct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ps {
    pub(crate) posture: Posture,
    pub(crate) sweep: Sweep,
    pub(crate) ty: UType,
}

impl Ps {
    pub(crate) fn new(posture: Posture, sweep: Sweep, ty: UType) -> Ps {
        Ps { posture, sweep, ty }
    }

    /// Grounded and motionless.
    pub(crate) fn grounded(ty: UType) -> Ps {
        Ps::new(Posture::Grounded, Sweep::Motionless, ty)
    }

    /// Roaming and free-ranging: not streamable.
    pub(crate) fn roaming(ty: UType) -> Ps {
        Ps::new(Posture::Roaming, Sweep::FreeRanging, ty)
    }

    /// Whether the construct cannot be streamed.
    pub(crate) fn is_free(self) -> bool {
        self.posture == Posture::Roaming || self.sweep == Sweep::FreeRanging
    }

    pub(crate) fn is_grounded(self) -> bool {
        self.posture == Posture::Grounded
    }

    pub(crate) fn is_motionless(self) -> bool {
        self.sweep == Sweep::Motionless
    }

    /// Grounded and motionless.
    pub(crate) fn is_still(self) -> bool {
        self.is_grounded() && self.is_motionless()
    }

    pub(crate) fn with_ty(self, ty: UType) -> Ps {
        Ps { ty, ..self }
    }
}

/// An operand of a construct, for the general streamability rules.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Operand {
    pub(crate) ps: Ps,
    pub(crate) usage: Usage,
    /// Evaluated more than once per evaluation of the construct.
    pub(crate) higher_order: bool,
    /// Member of a choice operand group (operands that exclude each
    /// other, such as the branches of a conditional).
    pub(crate) choice: bool,
}

impl Operand {
    pub(crate) fn new(ps: Ps, usage: Usage) -> Operand {
        Operand {
            ps,
            usage,
            higher_order: false,
            choice: false,
        }
    }

    pub(crate) fn higher(mut self) -> Operand {
        self.higher_order = true;
        self
    }

    pub(crate) fn choice(mut self) -> Operand {
        self.choice = true;
        self
    }
}

/// The combined posture of the operands of a choice operand group.
pub(crate) fn combined_posture(postures: impl IntoIterator<Item = Posture>) -> Posture {
    use Posture::*;
    let (mut climbing, mut striding, mut crawling) = (false, false, false);
    for p in postures {
        match p {
            Roaming => return Roaming,
            Grounded => {}
            Climbing => climbing = true,
            Striding => striding = true,
            Crawling => crawling = true,
        }
    }
    match (climbing, striding, crawling) {
        (false, false, false) => Grounded,
        (true, false, false) => Climbing,
        (false, true, false) => Striding,
        (false, _, true) => Crawling,
        _ => Roaming,
    }
}

/// The general streamability rules (section 19.8.1). `max_one` says the
/// construct is a call on a built-in function that returns at most one
/// item.
pub(crate) fn general(ops: &[Operand], max_one: bool) -> (Posture, Sweep) {
    use Posture::*;
    use Sweep::*;
    use Usage::*;
    if ops.is_empty() {
        return (Grounded, Motionless);
    }
    let mut adjusted = Vec::with_capacity(ops.len());
    for o in ops {
        let Ps { posture, sweep, ty } = o.ps;
        let s = if sweep == FreeRanging || posture == Roaming {
            return (Roaming, FreeRanging);
        } else if posture == Grounded {
            sweep
        } else {
            let u = if o.usage == Absorption && !ty.meets(UType::PARENTS) {
                Inspection
            } else {
                o.usage
            };
            match (posture, u) {
                (Climbing, Absorption) | (_, Navigation) => return (Roaming, FreeRanging),
                (_, Absorption) => Consuming,
                _ => sweep,
            }
        };
        adjusted.push(s);
    }
    let consuming: Vec<usize> = (0..ops.len())
        .filter(|&i| {
            adjusted[i] == Consuming
                || (ops[i].usage == Transmission && ops[i].ps.posture != Grounded)
        })
        .collect();
    match consuming.as_slice() {
        [] => (Grounded, Motionless),
        [i] => {
            let o = &ops[*i];
            if o.higher_order {
                (Roaming, FreeRanging)
            } else if matches!(o.usage, Absorption | Inspection) {
                (Grounded, Consuming)
            } else if o.ps.posture == Crawling && max_one {
                (Striding, adjusted[*i])
            } else {
                (o.ps.posture, adjusted[*i])
            }
        }
        many => {
            if many.iter().all(|&i| ops[i].choice && !ops[i].higher_order) {
                let posture = combined_posture(many.iter().map(|&i| ops[i].ps.posture));
                let sweep = many
                    .iter()
                    .map(|&i| adjusted[i])
                    .max()
                    .unwrap_or(Motionless);
                if posture == Roaming {
                    return (Roaming, FreeRanging);
                }
                return (posture, sweep);
            }
            let p0 = ops[many[0]].ps.posture;
            if many
                .iter()
                .all(|&i| adjusted[i] == Motionless && ops[i].ps.posture == p0)
            {
                (p0, Motionless)
            } else {
                (Roaming, FreeRanging)
            }
        }
    }
}

/// The general rules, with `ty` as the static type of the result.
pub(crate) fn general_ps(ops: &[Operand], max_one: bool, ty: UType) -> Ps {
    let (p, s) = general(ops, max_one);
    Ps::new(p, s, ty)
}

/// The type-determined usage of an operand whose required type is `t`
/// (section 19.1).
pub(crate) fn type_usage(t: Option<&SequenceType>) -> Usage {
    match t {
        Some(SequenceType::Item(i, _)) => match i {
            ItemType::AnyFunction(_)
            | ItemType::Function { .. }
            | ItemType::AnyMap
            | ItemType::Map(..)
            | ItemType::AnyArray
            | ItemType::Array(_) => Usage::Inspection,
            ItemType::Atomic(_) => Usage::Absorption,
            ItemType::Kind(_) | ItemType::AnyItem => Usage::Navigation,
        },
        // `empty-sequence()` accepts no nodes.
        Some(SequenceType::Empty) => Usage::Inspection,
        None => Usage::Navigation,
    }
}

/// The type-adjusted posture and sweep of `ps` with respect to the
/// required type `t` (section 19.1): the implicit conversion to `t`. An
/// atomic type atomizes, a function type inspects, and a node or item type
/// passes the value on unchanged.
pub(crate) fn type_adjusted(ps: Ps, t: Option<&SequenceType>) -> Ps {
    let usage = match type_usage(t) {
        Usage::Navigation => Usage::Transmission,
        u => u,
    };
    let ty = t.map_or(ps.ty, |t| ps.ty.intersect(UType::of(t)));
    general_ps(&[Operand::new(ps, usage)], false, ty)
}

/// Whether a sequence type allows more than one node (no `as` allows any
/// number).
pub(crate) fn many_nodes(t: Option<&SequenceType>) -> bool {
    use urdr_xq_syntax::ast::Occurrence;
    match t {
        None => true,
        Some(SequenceType::Empty) => false,
        Some(SequenceType::Item(i, occ)) => {
            matches!(occ, Occurrence::ZeroOrMore | Occurrence::OneOrMore)
                && UType::item(i).meets(UType::NODES)
        }
    }
}

/// What a variable reference stands for.
#[derive(Debug, Clone)]
pub(crate) enum Binding {
    /// An ordinary variable: grounded and motionless, of this type.
    Plain(UType, Option<SequenceType>),
    /// The streaming parameter of a declared-streamable function.
    Streaming(Posture, Sweep, UType),
}

/// The variables in scope, innermost last.
#[derive(Debug, Clone, Default)]
pub(crate) struct Vars(Option<Rc<(String, String, Binding, Vars)>>);

impl Vars {
    pub(crate) fn bind(&self, uri: &str, local: &str, b: Binding) -> Vars {
        Vars(Some(Rc::new((
            uri.to_owned(),
            local.to_owned(),
            b,
            self.clone(),
        ))))
    }

    pub(crate) fn get(&self, uri: &str, local: &str) -> Option<&Binding> {
        let mut v = self;
        while let Some(n) = &v.0 {
            if n.0 == uri && n.1 == local {
                return Some(&n.2);
            }
            v = &n.3;
        }
        None
    }
}

/// Where a call on `accumulator-after()` stands, for its rules (section
/// 19.8.9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccPlace {
    /// Not within a sequence constructor (`xsl:key`, `xsl:param`...).
    Outside,
    /// In an instruction of a sequence constructor; `after` says an
    /// earlier sibling (of it or of an ancestor) is consuming.
    Sequence { after: bool },
    /// Within an operand evaluated with another focus than its
    /// instruction.
    OtherFocus,
    /// In the `select` or content of an `xsl:accumulator-rule`, with
    /// `phase="end"` when `true`.
    Rule { end: bool },
}

/// The static context of a construct.
#[derive(Debug, Clone)]
pub(crate) struct Ctx {
    /// The context posture.
    pub(crate) posture: Posture,
    /// The context item type.
    pub(crate) ty: UType,
    pub(crate) vars: Vars,
    /// The context posture and item type of the outermost expression, for
    /// `current()`.
    pub(crate) outer: (Posture, UType),
    /// Whether a higher-order operand lies between here and the outermost
    /// expression.
    pub(crate) higher: bool,
    /// The match type of the pattern being analyzed, if any.
    pub(crate) pattern: Option<UType>,
    /// What `current-group()` is here, if it belongs to the innermost
    /// `xsl:for-each-group` with the same focus.
    pub(crate) group: Option<Ps>,
    /// Whether some `xsl:for-each-group` encloses this construct.
    pub(crate) in_group: bool,
    /// Whether some `xsl:merge` encloses this construct.
    pub(crate) in_merge: bool,
    pub(crate) acc: AccPlace,
}

impl Ctx {
    pub(crate) fn new(posture: Posture, ty: UType) -> Ctx {
        Ctx {
            posture,
            ty,
            vars: Vars::default(),
            outer: (posture, ty),
            higher: false,
            pattern: None,
            group: None,
            in_group: false,
            in_merge: false,
            acc: AccPlace::Outside,
        }
    }

    /// The context for an operand evaluated with the focus `posture` and
    /// `ty` (the right-hand side of `/`, a predicate...).
    pub(crate) fn focus(&self, posture: Posture, ty: UType) -> Ctx {
        Ctx {
            posture,
            ty,
            higher: true,
            group: self.group.filter(|g| g.is_grounded()),
            acc: match self.acc {
                AccPlace::Sequence { .. } => AccPlace::OtherFocus,
                a => a,
            },
            ..self.clone()
        }
    }

    /// The context for a higher-order operand with the same focus.
    pub(crate) fn repeated(&self) -> Ctx {
        Ctx {
            higher: true,
            group: self.group.filter(|g| g.is_grounded()),
            ..self.clone()
        }
    }

    /// The context for an outermost expression.
    pub(crate) fn top(&self) -> Ctx {
        Ctx {
            outer: (self.posture, self.ty),
            higher: false,
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Posture::*;
    use super::Sweep::*;
    use super::Usage::*;
    use super::*;

    fn op(p: Posture, s: Sweep, ty: UType, u: Usage) -> Operand {
        Operand::new(Ps::new(p, s, ty), u)
    }

    #[test]
    fn general_rules_follow_the_examples() {
        let e = UType::ELEMENT;
        let a = UType::ATTRIBUTE;
        // price * 2
        assert_eq!(
            general(
                &[
                    op(Striding, Consuming, e, Absorption),
                    op(Grounded, Motionless, UType::DECIMAL, Absorption)
                ],
                false
            ),
            (Grounded, Consuming)
        );
        // price - discount
        assert_eq!(
            general(
                &[
                    op(Striding, Consuming, e, Absorption),
                    op(Striding, Consuming, e, Absorption)
                ],
                false
            ),
            (Roaming, FreeRanging)
        );
        // price * @discount
        assert_eq!(
            general(
                &[
                    op(Striding, Consuming, e, Absorption),
                    op(Striding, Motionless, a, Absorption)
                ],
                false
            ),
            (Grounded, Consuming)
        );
        // (@a, @b)
        assert_eq!(
            general(
                &[
                    op(Striding, Motionless, a, Transmission),
                    op(Striding, Motionless, a, Transmission)
                ],
                false
            ),
            (Striding, Motionless)
        );
        // zero-or-one(descendant::c)
        assert_eq!(
            general(&[op(Crawling, Consuming, e, Transmission)], true),
            (Striding, Consuming)
        );
        // if ($d) then price else discounted-price
        assert_eq!(
            general(
                &[
                    op(Grounded, Motionless, UType::ANY, Inspection),
                    op(Striding, Consuming, e, Transmission).choice(),
                    op(Striding, Consuming, e, Transmission).choice()
                ],
                false
            ),
            (Striding, Consuming)
        );
        // data(.) on an element
        assert_eq!(
            general(&[op(Striding, Motionless, e, Absorption)], false),
            (Grounded, Consuming)
        );
    }

    #[test]
    fn combined_postures() {
        assert_eq!(combined_posture([Grounded, Striding]), Striding);
        assert_eq!(combined_posture([Crawling, Striding]), Crawling);
        assert_eq!(combined_posture([Climbing, Crawling]), Roaming);
        assert_eq!(combined_posture([Grounded, Grounded]), Grounded);
    }

    #[test]
    fn built_ins_are_found() {
        let fns = crate::names::FN_NS;
        assert_eq!(
            built_in(fns, "count", 1).map(|b| b.usages),
            Some(&[Inspection][..])
        );
        assert!(built_in(fns, "concat", 5).is_some());
        assert!(built_in(fns, "head", 1).is_some_and(|b| b.max_one));
        assert!(built_in(fns, "no-such-function", 1).is_none());
    }
}
