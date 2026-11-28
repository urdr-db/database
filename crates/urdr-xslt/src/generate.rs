//! Turns a read stylesheet into an XQuery main module's syntax tree, which
//! the shared analyzer, planner and evaluator run (decision
//! `xslt-shared-engine`, work package X-02).
//!
//! - Each template becomes a function in a private namespace that takes
//!   the node it runs on, the position and size of the focus, a map of
//!   parameters and a map of tunnel parameters. Its body runs with that
//!   node as the context item; `position()` and `last()` at the
//!   template's own focus read the passed position and size.
//! - Each mode becomes a dispatcher function that tries the template
//!   rules' patterns best first and falls back to the mode's built-in
//!   rule.
//! - `xsl:function`, global variables and parameters become prolog
//!   declarations; sequence constructors become sequences, FLWOR `let`
//!   clauses for local variables, and constructors.
//! - A template runs once per rule it is in: the alternatives of a union
//!   pattern are separate rules, each with its own next rule for
//!   `xsl:next-match`. Named templates get the caller's current mode and
//!   rule as functions in hidden entries of the tunnel map.
//! - `xsl:key`, `xsl:attribute-set`, `xsl:for-each-group`,
//!   `xsl:iterate`, `xsl:number` and `xsl:analyze-string` are generated
//!   from XQuery text with holes for the stylesheet's own expressions
//!   (`parse_template`).
//! - `xsl:result-document` leaves a marker map in the result that rises
//!   past element constructors; [`crate::transform`] takes the markers
//!   out as secondary results.

use std::collections::HashMap;

use urdr_xq_syntax::Span;
use urdr_xq_syntax::ast::{
    Argument, BinaryOp, Clause, CompName, Expr, ExprKind, ForBinding, KindTest, LetBinding,
    Literal, Module, Name, NameTest, NodeTest, OrderSpec, Param, PathRoot, PrologDecl,
    SequenceType, Step, StepKind,
};

use crate::compile::{Instr, LiteralElement, Stylesheet, Value, XslElement};
use crate::error::{Result, XsltError};
use crate::names::{ERR_NS, FN_NS, XS_NS, XSLT_NS};
use crate::package::ComponentKind;
use crate::tree::Pos;
use crate::xpath::{AvtPart, for_each_operand, resolve_qname, walk_exprs};

/// The namespace of the functions and variables the generated module
/// adds.
pub const GEN_NS: &str = "urn:urdr:xslt";

/// The namespace of EXSLT's common module (`exsl:node-set`).
pub(crate) const EXSLT_COMMON_NS: &str = "http://exslt.org/common";
/// The namespace of maps (`map:merge`, `map:get`...).
const MAP_NS: &str = "http://www.w3.org/2005/xpath-functions/map";
/// The namespace of `xpath:evaluate`, which `xsl:evaluate` runs on.
const XPATH_NS: &str = "urn:urdr:xpath";

/// An expanded name.
pub type QName = (String, String);

/// Where a transformation starts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Entry {
    /// Apply templates in a mode (`None`: the default mode;
    /// `Q{http://www.w3.org/1999/XSL/Transform}unnamed`: the unnamed mode)
    /// to the value of the external variable `Q{urn:urdr:xslt}select`.
    Mode(Option<QName>),
    /// Call a named template with the global context item as its context.
    Template(QName),
    /// Call a public stylesheet function with this many arguments, the
    /// values of the external variables `Q{urn:urdr:xslt}arg1` to
    /// `argN`.
    Function(QName, usize),
}

/// What [`generate`] made: the module and what the host must supply.
#[derive(Debug, Clone)]
pub struct Generated {
    /// The main module.
    pub module: Module,
    /// The stylesheet's global parameters, and the static variables,
    /// which take their compile-time values the same way: name, and
    /// whether it is required.
    pub params: Vec<(QName, bool)>,
    /// The namespaces of each `xsl:result-document`, by the index its
    /// marker carries, for the names in its `format` and settings.
    pub result_document_names: Vec<crate::xpath::NameContext>,
    /// A used package for each document set the module's code names with
    /// the `urdr:documents` pragma, set 1 first: the documents of the
    /// set are read with that package's whitespace rules
    /// ([`crate::SpaceRules::of_package`]), which differ from the
    /// top-level package's (section 4.3). Empty for nearly every
    /// stylesheet.
    pub document_packages: Vec<u32>,
    /// Where the instructions are whose generated code carries a span
    /// past the expression texts ([`XPathText::past`]): the span that
    /// starts `i` past them belongs to the instruction at `places[i]`.
    ///
    /// [`XPathText::past`]: crate::xpath::XPathText::past
    pub places: Vec<Pos>,
    /// The name of each mode, by the index a streaming marker carries.
    pub mode_names: Vec<Option<QName>>,
    /// The `on-no-match` of each mode, by the same index.
    pub mode_on_no_match: Vec<String>,
}

/// The namespace of the markers that a module generated for the
/// streaming executor ([`StreamGen`]) puts in its results.
pub const STREAM_NS: &str = "http://urdr.dev/ns/xslt-stream";

/// What the streaming executor (`crate::stream`) needs the generated
/// module to do differently. The executor runs the template rules of a
/// streamed mode on a *spine*: the node being streamed, without its
/// children, below its ancestors. On that node (the external variable
/// `$gen:spine`), the module returns markers instead of reading the
/// missing children:
///
/// - `xsl:apply-templates` to the children ([`holeable`]), and the
///   built-in rules that recurse, return a `hole` element with the index
///   of the mode (`m`) and which children (`f`, `all` or `elements`): the
///   executor streams the children there;
/// - a rule in [`StreamGen::bursts`], and the `deep-copy` built-in rule,
///   return a `burst` element: the executor reads the node whole and runs
///   the mode on it as usual.
#[derive(Debug, Clone, Default)]
pub struct StreamGen {
    /// The streamed modes, by name (`None`: the unnamed mode).
    pub modes: Vec<Option<QName>>,
    /// The template rules that need their node whole, by the position of
    /// their `xsl:template` element.
    pub bursts: Vec<Pos>,
    /// The match patterns of the rules of the streamed modes, with their
    /// mode (`None`: `#all`).
    pub patterns: Vec<(Option<Option<QName>>, Expr)>,
}

/// Which children an `xsl:apply-templates` that the streaming executor
/// can stream selects: `all` without `select` or with `node()`,
/// `elements` with `*`. `None` for any other, and for one with
/// `xsl:sort` or `xsl:with-param`.
#[must_use]
pub fn holeable(x: &XslElement) -> Option<&'static str> {
    if x.children
        .iter()
        .any(|c| matches!(c, Instr::Xsl(e) if e.name == "sort" || e.name == "with-param"))
    {
        return None;
    }
    let select = match x.attr("select").map(|a| &a.value) {
        None => return Some("all"),
        Some(crate::compile::Value::Expr(e)) => e,
        Some(_) => return None,
    };
    // One step on the child axis, without predicates.
    let ExprKind::Path {
        root: PathRoot::Relative,
        steps,
    } = &select.kind
    else {
        return None;
    };
    match steps.as_slice() {
        [
            Step {
                descendants: false,
                kind:
                    StepKind::Axis {
                        axis: urdr_xq_syntax::ast::Axis::Child,
                        test,
                        predicates,
                    },
                ..
            },
        ] if predicates.is_empty() => match test {
            NodeTest::Kind(KindTest::AnyKind) => Some("all"),
            NodeTest::Name(NameTest::Any) => Some("elements"),
            _ => None,
        },
        _ => None,
    }
}

fn sp() -> Span {
    Span::default()
}

/// The span of generated code that belongs to no instruction: an error
/// it raises again in a `catch` keeps the place it was first raised in
/// ([`urdr_xq_exec::DynamicContext::error_places`]).
const NO_PLACE: Span = Span {
    start: u32::MAX,
    end: u32::MAX,
};

/// Gives the generated expressions of `e` the span `at`. An expression
/// written in the stylesheet has its own span, as have the expressions of
/// an instruction inside this one, so those and what is below them stay
/// as they are.
fn stamp(e: &mut Expr, at: Span) {
    if e.span != sp() {
        return;
    }
    e.span = at;
    for_each_operand(e, &mut |x| stamp(x, at));
}

fn ex(kind: ExprKind) -> Expr {
    Expr::new(kind, sp())
}

fn name(uri: &str, local: &str) -> Name {
    Name {
        prefix: None,
        uri: Some(uri.to_owned()),
        local: local.to_owned(),
        span: sp(),
    }
}

fn gname(local: &str) -> Name {
    name(GEN_NS, local)
}

fn var(n: Name) -> Expr {
    ex(ExprKind::VarRef(n))
}

fn gvar(local: &str) -> Expr {
    var(gname(local))
}

fn string(s: &str) -> Expr {
    ex(ExprKind::Literal(Literal::String(s.to_owned())))
}

fn integer(i: usize) -> Expr {
    ex(ExprKind::Literal(Literal::Integer(i.to_string())))
}

fn empty() -> Expr {
    ex(ExprKind::Sequence(Vec::new()))
}

fn call(uri: &str, local: &str, args: Vec<Expr>) -> Expr {
    ex(ExprKind::FunctionCall {
        name: name(uri, local),
        args: args.into_iter().map(Argument::Expr).collect(),
    })
}

fn fn_(local: &str, args: Vec<Expr>) -> Expr {
    call(FN_NS, local, args)
}

fn seq(items: Vec<Expr>) -> Expr {
    let mut flat = Vec::new();
    for i in items {
        match i.kind {
            ExprKind::Sequence(inner) => flat.extend(inner),
            _ => flat.push(i),
        }
    }
    if flat.len() == 1 {
        flat.pop().unwrap_or_else(empty)
    } else {
        ex(ExprKind::Sequence(flat))
    }
}

fn binary(op: BinaryOp, lhs: Expr, rhs: Expr) -> Expr {
    ex(ExprKind::Binary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    })
}

fn if_(cond: Expr, then: Expr, otherwise: Expr) -> Expr {
    ex(ExprKind::If {
        cond: Box::new(cond),
        then: Box::new(then),
        otherwise: Box::new(otherwise),
    })
}

fn let_(v: Name, value: Expr, ret: Expr) -> Expr {
    ex(ExprKind::Flwor {
        clauses: vec![Clause::Let(vec![LetBinding {
            var: v,
            ty: None,
            expr: value,
        }])],
        ret: Box::new(ret),
    })
}

/// `e` lowered with the copy-namespaces mode `mode`, such as
/// `"preserve, no-inherit"` (the engine's `urdr:copy-namespaces` pragma).
fn copy_mode(mode: &str, e: Expr) -> Expr {
    ex(ExprKind::Extension {
        pragmas: vec![urdr_xq_syntax::ast::Pragma {
            name: name(urdr_xq_functions::URDR_NAMESPACE, "copy-namespaces"),
            contents: mode.to_owned(),
        }],
        body: Some(Box::new(e)),
    })
}

/// The element or document constructor `e` as a shallow copy of the
/// node `source` (the engine's `urdr:copy-base-uri` pragma): made as the
/// root of a new tree, the node has the base URI of the original
/// (section 11.9.1).
fn copy_base(source: Expr, e: Expr) -> Expr {
    ex(ExprKind::Extension {
        pragmas: vec![urdr_xq_syntax::ast::Pragma {
            name: name(urdr_xq_functions::URDR_NAMESPACE, "copy-base-uri"),
            contents: String::new(),
        }],
        body: Some(Box::new(ex(ExprKind::Sequence(vec![source, e])))),
    })
}

/// Whether `pragmas` are those of [`copy_base`].
fn is_copy_base(pragmas: &[urdr_xq_syntax::ast::Pragma]) -> bool {
    matches!(pragmas, [p] if p.name.local == "copy-base-uri"
        && p.name.uri.as_deref() == Some(urdr_xq_functions::URDR_NAMESPACE))
}

/// `e` evaluated with the construction mode `strip` or `preserve` (the
/// engine's `urdr:construction` pragma): whether the nodes its
/// constructors copy keep their type annotations.
fn construction(strip: bool, e: Expr) -> Expr {
    ex(ExprKind::Extension {
        pragmas: vec![urdr_xq_syntax::ast::Pragma {
            name: name(urdr_xq_functions::URDR_NAMESPACE, "construction"),
            contents: if strip { "strip" } else { "preserve" }.to_owned(),
        }],
        body: Some(Box::new(e)),
    })
}

/// How an instruction annotates the nodes it constructs or copies: its
/// `validation` or `type` attribute, or the `default-validation` in
/// force (XSLT 3.0, section 25.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Validation {
    /// Untyped (`strip`, the default).
    Strip,
    /// Copied nodes keep their types; new elements are `xs:anyType`.
    Preserve,
    /// Validated against the top-level declaration of the node's name.
    Strict,
    /// Validated where a declaration is found.
    Lax,
    /// Validated against the type `Q{uri}local`.
    Type(String),
    /// `type="xs:untypedAtomic"`: untyped, and an element must have no
    /// element children.
    UntypedAtomic,
}

impl Validation {
    /// The effective validation from the attribute values `validation`
    /// and `type` (resolved with `names`) and the `default-validation`
    /// `default`.
    pub(crate) fn of(
        validation: Option<&str>,
        ty: Option<&str>,
        default: Option<&str>,
        names: &crate::xpath::NameContext,
        schema: Option<&std::sync::Arc<urdr_xml_validate::xsd::Schema>>,
    ) -> Result<Self> {
        if let Some(t) = ty {
            // An unprefixed type name is in the xpath-default-namespace.
            let q = crate::xpath::resolve_qname(t, names, Some(&names.default_element_namespace))
                .map_err(|e| XsltError::new("XTSE1520", e.message().to_owned()))?;
            // `xs:untyped` and `xs:untypedAtomic` are not schema types,
            // but name the annotations of untyped nodes.
            if q.uri == crate::schema::XS {
                match q.local.as_str() {
                    "untyped" => return Ok(Self::Strip),
                    "untypedAtomic" => return Ok(Self::UntypedAtomic),
                    _ => {}
                }
            }
            // The type must be built in or imported (XTSE1520).
            if urdr_xq_plan::type_named(
                schema.map_or(&[][..], std::slice::from_ref),
                &q.uri,
                &q.local,
            )
            .is_none()
            {
                return Err(XsltError::new(
                    "XTSE1520",
                    format!("{t} is not a type of the imported schema"),
                ));
            }
            return Ok(Self::Type(format!("Q{{{}}}{}", q.uri, q.local)));
        }
        Ok(match validation.or(default).map(str::trim) {
            Some("preserve") => Self::Preserve,
            Some("strict") => Self::Strict,
            Some("lax") => Self::Lax,
            _ => Self::Strip,
        })
    }

    /// Whether this is a `type` that names a complex type.
    fn is_complex_type(
        &self,
        schema: Option<&std::sync::Arc<urdr_xml_validate::xsd::Schema>>,
    ) -> bool {
        use urdr_xml_validate::xsd::{TypeKind, TypeRef};
        let Self::Type(t) = self else { return false };
        let Some((uri, local)) = t.strip_prefix("Q{").and_then(|r| r.split_once('}')) else {
            return false;
        };
        urdr_xq_plan::type_named(schema.map_or(&[][..], std::slice::from_ref), uri, local)
            .is_some_and(|r| match r.ty {
                TypeRef::AnyType => true,
                TypeRef::Defined(id) => matches!(r.schema.type_def(id).kind, TypeKind::Complex(_)),
                TypeRef::AnySimpleType | TypeRef::Builtin(_) => false,
            })
    }

    /// The content of a constructor with this validation: its own
    /// constructors and copies strip types unless they say otherwise.
    fn content(&self, c: Expr) -> Expr {
        match self {
            Self::Strip => c,
            _ => construction(true, c),
        }
    }

    /// `e`, the nodes an instruction made, annotated as this validation
    /// says. Validation errors become the XSLT ones: `XTTE1510` (strict),
    /// `XTTE1512` (no declaration), `XTTE1515` (lax), `XTTE1540` (a
    /// type), `XTTE1550` (a document without exactly one element),
    /// `XTTE1545` (an attribute validated against a QName or NOTATION
    /// type), `XTTE1535` (an attribute given a complex type).
    fn apply(&self, e: Expr) -> Result<Expr> {
        let (mode, invalid) = match self {
            Self::Strip => return Ok(e),
            Self::Preserve => {
                // A copy that would lose the namespaces its QName or
                // NOTATION content needs is XTTE0950: an element copied
                // with `copy-namespaces="no"`, or an attribute on its own.
                let text = format!(
                    "try {{ $Q{{{GEN_NS}}}_nodes ! (if (. instance of attribute() \
                       and (some $v in data(.) satisfies ($v instance of Q{{http://www.w3.org/2001/XMLSchema}}QName \
                         or $v instance of Q{{http://www.w3.org/2001/XMLSchema}}NOTATION))) \
                       then error(QName('{err}', 'err:XTTE0950'), \
                         'a copied attribute with QName or NOTATION content loses its namespaces') \
                       else .) }} catch err:XQTY0086 {{ \
                       error(QName('{err}', 'err:XTTE0950'), $err:description) }}",
                    err = crate::names::ERR_NS
                );
                return parse_template(&text, vec![("_nodes", construction(false, e))]);
            }
            Self::UntypedAtomic => {
                // An attribute is `xs:untypedAtomic` as it is built; an
                // element is annotated with it (section 25.4.2).
                let text = format!(
                    "$Q{{{GEN_NS}}}_nodes ! (if (. instance of element() and exists(*)) \
                       then error(QName('{err}', 'err:XTTE1540'), \
                         'an element of type xs:untypedAtomic has element children') \
                       else if (. instance of element()) \
                       then try {{ Q{{{urdr}}}validate(., 'Q{{{xs}}}untypedAtomic') }} \
                         catch err:XQDY0027 {{ \
                           error(QName('{err}', 'err:XTTE1540'), $err:description) }} \
                       else .)",
                    err = crate::names::ERR_NS,
                    urdr = urdr_xq_functions::URDR_NAMESPACE,
                    xs = crate::schema::XS,
                );
                return parse_template(&text, vec![("_nodes", e)]);
            }
            Self::Strict => ("strict", "XTTE1510"),
            Self::Lax => ("lax", "XTTE1515"),
            Self::Type(t) => (t.as_str(), "XTTE1540"),
        };
        let err = |code: &str| {
            format!(
                "error(QName('{}', 'err:{code}'), $err:description)",
                crate::names::ERR_NS
            )
        };
        // A document whose IDs or IDREFs fail is XTTE1555; identity
        // constraints belong to their element. An element with an
        // `xsi:type` is assessed strictly even under lax validation (XSD
        // 1.1 Part 1, section 3.3.4.1), so a bad `xsi:type` is XTTE1510.
        let xsi_type = if *self == Self::Lax {
            "XTTE1510"
        } else {
            invalid
        };
        let text = format!(
            "$Q{{{GEN_NS}}}_nodes ! (if (. instance of element() or . instance of document-node() \
                 or . instance of attribute()) \
               then try {{ Q{{{}}}validate(., '{mode}') }} \
                 catch err:XQDY0027 {{ if (. instance of document-node() \
                     and matches($err:description, '^cvc-id\\.')) then {} \
                   else if (matches($err:description, '^lone-attribute-qname')) then {} \
                   else if (. instance of attribute() \
                     and matches($err:description, '^cvc-type\\.3\\.1\\.1')) then {} \
                   else if (matches($err:description, '^cvc-elt\\.4\\.')) then {} \
                   else {} }} \
                 catch err:XQDY0084 {{ {} }} \
                 catch err:XQDY0061 {{ {} }} \
               else .)",
            urdr_xq_functions::URDR_NAMESPACE,
            err("XTTE1555"),
            err("XTTE1545"),
            err("XTTE1535"),
            err(xsi_type),
            err(invalid),
            err("XTTE1512"),
            err("XTTE1550"),
        );
        parse_template(&text, vec![("_nodes", e)])
    }
}

/// Deep copies of the nodes in `e`, with all their namespaces, or with
/// `preserve` false only those their names use (`copy-namespaces="no"`,
/// section 11.9.1); other items stay as they are.
fn copy_nodes(e: Expr, preserve: bool) -> Result<Expr> {
    let copy = copy_mode(
        if preserve {
            "preserve, inherit"
        } else {
            "no-preserve, inherit"
        },
        ex(ExprKind::TransformWith {
            base: Box::new(ex(ExprKind::ContextItem)),
            modify: None,
        }),
    );
    let text =
        "$Q{urn:urdr:xslt}_items ! (if (. instance of node()) then $Q{urn:urdr:xslt}_copy else .)";
    parse_template(text, vec![("_items", e), ("_copy", copy)])
}

/// The element `build` makes from `content`, with `inherit-namespaces`
/// `inherit`: when it is no, the content is made first and copied in
/// without the new element's namespaces (sections 11.1.2 and 11.9.1),
/// bound to the fresh variable `v`.
fn inheriting(v: Name, inherit: bool, content: Expr, build: impl FnOnce(Expr) -> Expr) -> Expr {
    if inherit {
        return build(content);
    }
    let made = var(v.clone());
    let_(v, content, copy_mode("preserve, no-inherit", build(made)))
}

/// `try { e } catch * { fallback }`.
fn try_(e: Expr, fallback: Expr) -> Expr {
    ex(ExprKind::TryCatch {
        body: Some(Box::new(e)),
        catches: vec![urdr_xq_syntax::ast::CatchClause {
            tests: vec![NameTest::Any],
            body: fallback,
        }],
    })
}

/// The local name, in the namespace of generated names, of the error
/// that says an `xsl:try` with `rollback-output="no"` cannot take back
/// what it has written: its `xsl:try` raises `XTDE3530` for it.
const NO_ROLLBACK: &str = "no-rollback";

/// Gives `e`, code made from a template text, the span of generated
/// code that belongs to no instruction ([`NO_PLACE`]).
fn no_place(e: &mut Expr) {
    let _ = walk_exprs(e, &mut |x| {
        x.span = NO_PLACE;
        Ok(())
    });
}

/// `e` as an instruction of an `xsl:try` with `rollback-output="no"`:
/// when the instructions before it have written something (`$written`),
/// an error in `e` that an `xsl:catch` would catch (`caught`) is raised
/// as [`NO_ROLLBACK`] instead, which none of them catches. Without
/// `written`, `e` is the first instruction and stays as it is.
fn uncaught_after(written: Option<&Name>, e: Expr, caught: &[NameTest]) -> Result<Expr> {
    let Some(written) = written else {
        return Ok(e);
    };
    let mut raise = parse_template(
        &format!(
            "if ($Q{{{GEN_NS}}}_w) \
             then error(QName('{GEN_NS}', 'gen:{NO_ROLLBACK}'), \
               concat('xsl:try with rollback-output=\"no\" cannot take back what it wrote before the error ', \
                 local-name-from-QName($err:code), ': ', $err:description), \
               $err:value) \
             else error($err:code, $err:description, $err:value)"
        ),
        vec![("_w", var(written.clone()))],
    )?;
    // The error raised again is one of the place it came from.
    no_place(&mut raise);
    Ok(ex(ExprKind::TryCatch {
        body: Some(Box::new(xslt_error_codes(e))),
        catches: vec![urdr_xq_syntax::ast::CatchClause {
            tests: caught.to_vec(),
            body: raise,
        }],
    }))
}

/// `e`, or `false()` where evaluating it raises an error, as an error in
/// a pattern means no match (section 5.5.4); but a circularity
/// (`XTDE0640`, `XTDE3400`, raised through [`guarded`]) is passed on.
fn pattern_try(e: Expr) -> Expr {
    parse_template(
        &format!(
            "try {{ $Q{{{GEN_NS}}}_e }} catch err:XTDE0640 | err:XTDE3400 {{ error($err:code, $err:description, $err:value) }} catch * {{ false() }}"
        ),
        vec![("_e", e)],
    )
    .unwrap_or_else(|_| false_())
}

/// `e`, with the engine's errors of node construction, sorting and
/// circularity raised under the codes XSLT gives them, as
/// [`crate::transform::xslt_error_code`] names them for an error that
/// ends the transformation: so that `xsl:catch` can name `XTDE0450` and
/// `$err:code` is that code.
fn xslt_error_codes(e: Expr) -> Expr {
    let code = |c: &str| format!("QName('{}', 'err:{c}')", crate::names::ERR_NS);
    let starts = |m: &str| format!("starts-with($err:description, {})", quote(m));
    let text = format!(
        "try {{ $Q{{{GEN_NS}}}_e }} \
         catch err:XQTY0105 | err:XQDY0054 | err:XQDY0102 | err:XPTY0004 {{ \
           error( \
             if ($err:code eq {xqty0105}) then {xtde0450} \
             else if ($err:code eq {xqdy0054}) then {xtde0640} \
             else if ($err:code eq {xqdy0102}) then \
               (if ({no_default}) then {xtde0440} else {xtde0430}) \
             else if ({document}) then {xtde0420} \
             else if ({order}) then {xtde1030} \
             else if ({result}) then {xtte0780} \
             else $err:code, \
             $err:description, $err:value) }}",
        xqty0105 = code("XQTY0105"),
        xtde0450 = code("XTDE0450"),
        xqdy0054 = code("XQDY0054"),
        xtde0640 = code("XTDE0640"),
        xqdy0102 = code("XQDY0102"),
        no_default = starts(urdr_xq_exec::NO_NAMESPACE_DEFAULT),
        xtde0440 = code("XTDE0440"),
        xtde0430 = code("XTDE0430"),
        document = starts(urdr_xq_exec::DOCUMENT_CONTENT),
        xtde0420 = code("XTDE0420"),
        order = starts(urdr_xq_exec::ORDER_KEYS),
        xtde1030 = code("XTDE1030"),
        result = starts(crate::transform::FUNCTION_RESULT),
        xtte0780 = code("XTTE0780"),
    );
    match parse_template(&text, vec![("_e", e.clone())]) {
        Ok(mut t) => {
            // The error raised again is one of the place it came from,
            // not of the `xsl:try`.
            if let ExprKind::TryCatch { catches, .. } = &mut t.kind {
                for c in catches {
                    let _ = walk_exprs(&mut c.body, &mut |x| {
                        x.span = NO_PLACE;
                        Ok(())
                    });
                }
            }
            t
        }
        Err(_) => e,
    }
}

/// `e1 ! e2`.
fn map_op(lhs: Expr, rhs: Expr) -> Expr {
    binary(BinaryOp::SimpleMap, lhs, rhs)
}

fn path(first: Expr, axis: urdr_xq_syntax::ast::Axis, test: NodeTest) -> Expr {
    ex(ExprKind::Path {
        root: PathRoot::Relative,
        steps: vec![
            Step {
                descendants: false,
                kind: StepKind::Expr(Box::new(first)),
                span: sp(),
            },
            Step {
                descendants: false,
                kind: StepKind::Axis {
                    axis,
                    test,
                    predicates: Vec::new(),
                },
                span: sp(),
            },
        ],
    })
}

fn kind(k: KindTest) -> NodeTest {
    NodeTest::Kind(k)
}

/// `$e instance of T`.
fn instance_of(e: Expr, k: KindTest) -> Expr {
    ex(ExprKind::InstanceOf(
        Box::new(e),
        Box::new(SequenceType::Item(
            urdr_xq_syntax::ast::ItemType::Kind(k),
            urdr_xq_syntax::ast::Occurrence::One,
        )),
    ))
}

/// A key of the parameter maps: `Q{uri}local`.
pub(crate) fn param_key(n: &QName) -> String {
    format!("Q{{{}}}{}", n.0, n.1)
}

fn map_of(entries: Vec<(String, Expr)>) -> Expr {
    ex(ExprKind::Map(
        entries.into_iter().map(|(k, v)| (string(&k), v)).collect(),
    ))
}

/// Converts `value` to `ty` with the function conversion rules, by
/// passing it to an inline function whose parameter has that type. A
/// value that does not convert raises `code` (an XSLT type error such as
/// `XTTE0570`) rather than XQuery's `XPTY0004`; errors raised while
/// computing the value itself pass through unchanged.
/// The local name, in the generated namespace, of the external variable
/// that holds the value supplied for the `i`th stylesheet parameter
/// ([`Generated::params`]).
#[must_use]
pub fn param_var(i: usize) -> String {
    format!("p{i}")
}

fn coerce(value: Expr, ty: Option<&SequenceType>, code: &str) -> Expr {
    let Some(ty) = ty else { return value };
    let v = gname("v");
    let f = ex(ExprKind::InlineFunction {
        annotations: Vec::new(),
        params: vec![Param {
            name: v.clone(),
            ty: Some(ty.clone()),
        }],
        ret: None,
        body: Some(Box::new(var(v))),
    });
    let c = gname("coerced");
    let converted = ex(ExprKind::DynamicCall {
        base: Box::new(f),
        args: vec![Argument::Expr(var(c.clone()))],
    });
    let guarded = ex(ExprKind::TryCatch {
        body: Some(Box::new(converted)),
        catches: vec![urdr_xq_syntax::ast::CatchClause {
            // A value that is not of the type, or untyped and not
            // castable to it.
            tests: vec![
                NameTest::Name(name(crate::names::ERR_NS, "XPTY0004")),
                NameTest::Name(name(crate::names::ERR_NS, "FORG0001")),
            ],
            body: error_call(code, "the value does not match the required type"),
        }],
    });
    let_(c, value, guarded)
}

/// A copy of each node of `items` (`fn:copy-of`), other items as they
/// are. As `xsl:copy-of validation="preserve"` (section 20.6.1), copies
/// keep their types, and an attribute whose typed value holds a QName or
/// NOTATION cannot be copied on its own (`XTTE0950`).
fn copy_of(items: Expr) -> Result<Expr> {
    // Each copy keeps the accumulator values of its original (XSLT 3.0,
    // "Copying Accumulator Values").
    let text = "$Q{urn:urdr:xslt}_items ! Q{urn:urdr}copy-accumulators((typeswitch (.) \
        case document-node() | element() return $Q{urn:urdr:xslt}_copy \
        case attribute() return \
          if (some $v in data(.) satisfies ($v instance of Q{http://www.w3.org/2001/XMLSchema}QName \
            or $v instance of Q{http://www.w3.org/2001/XMLSchema}NOTATION)) \
          then error(QName('http://www.w3.org/2005/xqt-errors', 'err:XTTE0950'), \
            'a copied attribute with QName or NOTATION content loses its namespaces') \
          else $Q{urn:urdr:xslt}_copy \
        case text() return text { . } \
        case comment() return comment { . } \
        case processing-instruction() return processing-instruction { name(.) } { string(.) } \
        default return .), .)";
    let copied = parse_template(
        text,
        vec![
            ("_items", items),
            // A deep copy keeps all in-scope namespaces, and a document
            // its unparsed entities.
            (
                "_copy",
                copy_mode(
                    "preserve, inherit",
                    ex(ExprKind::TransformWith {
                        base: Box::new(ex(ExprKind::ContextItem)),
                        modify: None,
                    }),
                ),
            ),
        ],
    )?;
    Ok(construction(false, copied))
}

thread_local! {
    /// The generated texts the generation running on this thread has
    /// parsed, each as [`parse_text`] gives it. `None` outside a
    /// generation.
    static PARSED: std::cell::RefCell<Option<HashMap<String, Expr>>> =
        const { std::cell::RefCell::new(None) };
}

/// Keeps the generated texts of one generation parsed
/// ([`parse_template`]): a stylesheet asks for the same text once for each
/// instruction that needs it, several hundred times for some four dozen
/// to two hundred texts. They are dropped with this, so nothing of one
/// stylesheet is kept for another.
pub(crate) struct ParsedTexts {
    /// Whether this opened the table; a generation inside another uses
    /// the outer one's.
    opened: bool,
}

impl ParsedTexts {
    pub(crate) fn open() -> Self {
        PARSED.with(|p| {
            let mut p = p.borrow_mut();
            let opened = p.is_none();
            if opened {
                *p = Some(HashMap::new());
            }
            ParsedTexts { opened }
        })
    }
}

impl Drop for ParsedTexts {
    fn drop(&mut self) {
        if self.opened {
            PARSED.with(|p| *p.borrow_mut() = None);
        }
    }
}

/// Parses generated XPath `text`, with the spans of the stylesheet's
/// start: the spans of a generated text are offsets into itself.
fn parse_text(text: &str) -> Result<Expr> {
    let options = urdr_xq_syntax::ParseOptions {
        language: urdr_xq_syntax::Language::XQuery,
        version: urdr_xq_syntax::Version::V3_1,
        xml11: false,
        update: false,
    };
    let mut e = urdr_xq_syntax::parse_expr_in(text, 0..text.len(), options).map_err(|e| {
        err(
            "XTSE9999",
            format!(
                "internal: generated code does not parse: {} in {text}",
                e.message()
            ),
        )
    })?;
    let _ = walk_exprs(&mut e, &mut |x| {
        x.span = sp();
        Ok(())
    });
    Ok(e)
}

/// Parses generated XPath `text`. Each variable `$Q{urn:urdr:xslt}_name`
/// is replaced by the expression `holes` gives for `_name`. Inside a
/// generation ([`ParsedTexts`]) a text is parsed once.
pub(crate) fn parse_template(text: &str, holes: Vec<(&str, Expr)>) -> Result<Expr> {
    let kept = PARSED.with(|p| p.borrow().as_ref().and_then(|p| p.get(text).cloned()));
    let mut e = match kept {
        Some(e) => e,
        None => {
            let e = parse_text(text)?;
            PARSED.with(|p| {
                if let Some(p) = p.borrow_mut().as_mut() {
                    p.insert(text.to_string(), e.clone());
                }
            });
            e
        }
    };
    let holes: HashMap<&str, Expr> = holes.into_iter().collect();
    // What goes into the holes keeps its spans, which say where in the
    // stylesheet it is from.
    let _ = walk_exprs(&mut e, &mut |x| {
        if let ExprKind::VarRef(n) = &x.kind
            && n.uri.as_deref() == Some(GEN_NS)
            && let Some(h) = holes.get(n.local.as_str())
        {
            *x = h.clone();
        }
        Ok(())
    });
    Ok(e)
}

/// Whether `instrs` may produce attributes of the element they are the
/// content of, other than by literal attributes.
fn makes_attributes(instrs: &[&Instr]) -> bool {
    instrs.iter().any(|i| matches!(i, Instr::Xsl(x) if !matches!(x.name, "text" | "value-of" | "comment" | "processing-instruction" | "variable" | "fallback" | "message")))
}

/// Element content `c` with XSLT's rules for attributes (section 11.1.3):
/// an attribute replaces an earlier one of the same name, and an
/// attribute after other content is `XTDE0410`. The rules are
/// `urdr:attributes-first`, one call instead of loops over the content
/// for each element made.
fn attributes_first(c: Expr) -> Expr {
    call(
        urdr_xq_functions::URDR_NAMESPACE,
        "attributes-first",
        vec![c],
    )
}

/// The map that xsl:map makes of its content `c`: an item that is not a
/// map is `XTTE3375`, and two maps with a key in common are `XTDE3365`.
fn map_constructor(c: Expr) -> Result<Expr> {
    let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
    let (mv, x) = (g("maps"), g("mx"));
    let text = format!(
        "let {mv} := $Q{{{GEN_NS}}}_content \
         return if (every {x} in {mv} satisfies {x} instance of map(*)) \
           then try {{ Q{{{MAP_NS}}}merge({mv}, map {{ 'duplicates': 'reject' }}) }} \
             catch Q{{{err_ns}}}FOJS0003 {{ error(QName('{err_ns}', 'err:XTDE3365'), 'two entries of an xsl:map have the same key') }} \
           else error(QName('{err_ns}', 'err:XTTE3375'), 'the content of xsl:map is not a sequence of maps')",
        err_ns = crate::names::ERR_NS
    );
    parse_template(&text, vec![("_content", c)])
}

/// Whether pattern `p` starts with a function call or a variable
/// reference rather than a step, so its value does not depend on the
/// context node within a tree.
fn rooted_pattern(p: &Expr) -> bool {
    match &p.kind {
        ExprKind::FunctionCall { .. } | ExprKind::VarRef(_) => true,
        ExprKind::Filter { base, .. } => rooted_pattern(base),
        ExprKind::Path {
            root: PathRoot::Relative,
            steps,
        } => match steps.first().map(|s| &s.kind) {
            Some(StepKind::Expr(first)) => rooted_pattern(first),
            _ => false,
        },
        _ => false,
    }
}

/// Whether pattern `p` may match a namespace node: its last step is on
/// the namespace axis or tests `namespace-node()`, or it is `.`, a
/// variable or a function call, which can select any node.
fn may_match_namespaces(p: &Expr) -> bool {
    match &p.kind {
        ExprKind::Binary { lhs, rhs, .. } => may_match_namespaces(lhs) || may_match_namespaces(rhs),
        ExprKind::Filter { base, .. } => may_match_namespaces(base),
        ExprKind::Path { steps, .. } => match steps.last().map(|s| &s.kind) {
            Some(StepKind::Axis { axis, test, .. }) => {
                *axis == urdr_xq_syntax::ast::Axis::Namespace
                    || matches!(test, NodeTest::Kind(KindTest::NamespaceNode))
            }
            Some(StepKind::Expr(e)) => may_match_namespaces(e),
            None => false,
        },
        ExprKind::ContextItem | ExprKind::FunctionCall { .. } | ExprKind::VarRef(_) => true,
        _ => false,
    }
}

/// The pattern in attribute `attr` of `e`.
fn pattern_attr<'e>(e: &'e XslElement, attr: &str) -> Option<&'e Expr> {
    match e.attr(attr).map(|a| &a.value) {
        Some(Value::Pattern(p)) => Some(p),
        _ => None,
    }
}

/// `$Q{urn:urdr:xslt}name` when `holes` has `name`, else `()`.
fn hole_or_empty(holes: &[(&str, Expr)], name: &str) -> String {
    if holes.iter().any(|(n, _)| *n == name) {
        format!("$Q{{{GEN_NS}}}{name}")
    } else {
        "()".to_owned()
    }
}

/// An XQuery string literal.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Replaces calls to `system-property`, `element-available`,
/// `type-available` and `function-available` whose name argument is not a
/// string literal (those were replaced by their values already) by code
/// that resolves the name when the call runs, with the namespaces in
/// scope where the call is.
fn dynamic_xslt_functions(
    e: &mut Expr,
    names: &crate::xpath::NameContext,
    schema: Option<&urdr_xml_validate::xsd::Schema>,
) {
    // A cast to a type of the imported schema (a constructor function
    // call, `cast as` or `castable as`) runs with the namespaces of the
    // stylesheet element, for types derived from xs:QName or
    // xs:NOTATION. The cast just wrapped is not wrapped again.
    let mut wrapped = false;
    let _ = walk_exprs(e, &mut |x| {
        if std::mem::take(&mut wrapped) {
            return Ok(());
        }
        let sensitive = |uri: Option<&str>, local: &str| {
            schema.is_some_and(|s| {
                s.type_named(uri.unwrap_or_default(), local)
                    .is_some_and(|t| s.is_namespace_sensitive(t))
            })
        };
        let schema_cast = match &x.kind {
            ExprKind::CastAs(_, t) | ExprKind::CastableAs(_, t) => {
                t.name.uri.as_deref() != Some(XS_NS)
                    && sensitive(t.name.uri.as_deref(), &t.name.local)
            }
            ExprKind::FunctionCall { name, args } => {
                args.len() == 1
                    && name.uri.as_deref() != Some(XS_NS)
                    && sensitive(name.uri.as_deref(), &name.local)
            }
            _ => false,
        };
        if schema_cast {
            let contents = names
                .namespaces
                .iter()
                .filter(|(p, u)| !p.is_empty() && !u.is_empty())
                .map(|(p, u)| format!("{p}={u}"))
                .chain(
                    (!names.default_element_namespace.is_empty())
                        .then(|| format!("={}", names.default_element_namespace)),
                )
                .collect::<Vec<_>>()
                .join(" ");
            if !contents.is_empty() {
                let cast = std::mem::replace(x, ex(ExprKind::ContextItem));
                *x = ex(ExprKind::Extension {
                    pragmas: vec![urdr_xq_syntax::ast::Pragma {
                        name: name(urdr_xq_functions::URDR_NAMESPACE, "namespaces"),
                        contents,
                    }],
                    body: Some(Box::new(cast)),
                });
                wrapped = true;
            }
            return Ok(());
        }
        // A cast to xs:QName resolves a prefix with the namespaces of the
        // stylesheet element, which the engine does not know.
        let cast_to_qname = match &x.kind {
            ExprKind::FunctionCall { name, args }
                if name.uri.as_deref() == Some(crate::names::XS_NS)
                    && name.local == "QName"
                    && args.len() == 1 =>
            {
                match &args[0] {
                    Argument::Expr(a) => Some(a.clone()),
                    Argument::Placeholder(_) => None,
                }
            }
            ExprKind::CastAs(a, t)
                if t.name.uri.as_deref() == Some(crate::names::XS_NS)
                    && t.name.local == "QName" =>
            {
                Some((**a).clone())
            }
            _ => None,
        };
        if let Some(arg) = cast_to_qname {
            if let Ok(t) = parse_template(&qname_cast(names), vec![("_value", arg)]) {
                *x = t;
            }
            return Ok(());
        }
        let ExprKind::FunctionCall { name, args } = &x.kind else {
            return Ok(());
        };
        if !(name.uri.as_deref() == Some(FN_NS) || name.uri.is_none() && name.prefix.is_none()) {
            return Ok(());
        }
        let local = name.local.as_str();
        // A decimal format named with a prefix: the prefix is resolved
        // here, where the stylesheet declares it.
        if local == "format-number" && args.len() == 3 {
            let ExprKind::FunctionCall { args, .. } = &mut x.kind else {
                return Ok(());
            };
            if let Some(Argument::Expr(Expr {
                kind: ExprKind::Literal(urdr_xq_syntax::ast::Literal::String(f)),
                ..
            })) = args.get_mut(2)
            {
                let t = f.trim();
                if let Some((prefix, local)) = t.split_once(':') {
                    if !t.starts_with("Q{") {
                        if let Some(uri) = names.lookup(prefix) {
                            *f = format!("Q{{{uri}}}{local}");
                        }
                    }
                }
            }
            return Ok(());
        }
        if !matches!(
            local,
            "system-property" | "element-available" | "type-available" | "function-available"
        ) || !crate::static_eval::xslt_function(local, args.len())
        {
            return Ok(());
        }
        let mut holes = Vec::new();
        for (a, hole) in args.iter().zip(["_name", "_arity"]) {
            let Argument::Expr(a) = a else { return Ok(()) };
            holes.push((hole, a.clone()));
        }
        let text = dynamic_call(local, args.len() == 2, names);
        if let Ok(t) = parse_template(&text, holes) {
            *x = t;
        }
        Ok(())
    });
}

/// The code of a cast of `$_value` to `xs:QName`, with the prefixes of
/// `names`: an unprefixed name is in the default element namespace.
fn qname_cast(names: &crate::xpath::NameContext) -> String {
    let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
    let mut bound: Vec<(&str, &str)> = vec![("xml", crate::names::XML_NS)];
    for (p, u) in names.namespaces.iter() {
        bound.retain(|(q, _)| q != p);
        if !p.is_empty() && !u.is_empty() {
            bound.push((p, u));
        }
    }
    let map = bound
        .iter()
        .map(|(p, u)| format!("{}: {}", quote(p), quote(u)))
        .collect::<Vec<_>>()
        .join(", ");
    let (v, s, p, u) = (g("v"), g("s"), g("p"), g("u"));
    let xs = crate::names::XS_NS;
    format!(
        "for {v} in data({value}) return \
         if ({v} instance of Q{{{xs}}}QName) then {v} else \
         let {s} := normalize-space(string({v})) \
         let {p} := if (contains({s}, ':')) then substring-before({s}, ':') else '' \
         let {u} := if ({p} eq '') then {default} else map {{ {map} }}({p}) \
         return if (empty({u})) \
           then error(QName('http://www.w3.org/2005/xqt-errors', 'err:FONS0004'), \
                      'the prefix ''' || {p} || ''' is not declared') \
           else QName({u}, {s})",
        value = g("_value"),
        default = quote(&names.default_element_namespace),
    )
}

/// The code for a call of [`dynamic_xslt_functions`]: `$_name` is the
/// name argument and, when `arity`, `$_arity` the arity argument of
/// `function-available`.
fn dynamic_call(local: &str, arity: bool, names: &crate::xpath::NameContext) -> String {
    let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
    // The in-scope namespaces, as `NameContext::lookup` sees them.
    let mut bound: Vec<(&str, &str)> = vec![("xml", crate::names::XML_NS)];
    for (p, u) in names.namespaces.iter() {
        bound.retain(|(q, _)| q != p);
        if !p.is_empty() && !u.is_empty() {
            bound.push((p, u));
        }
    }
    let map = bound
        .iter()
        .map(|(p, u)| format!("{}: {}", quote(p), quote(u)))
        .collect::<Vec<_>>()
        .join(", ");
    let (default, code) = match local {
        "function-available" => (FN_NS, "XTDE1400"),
        // An unprefixed instruction name is in the default namespace
        // declared where the expression is (section 3.13.3).
        "element-available" => (names.lookup("").unwrap_or(""), "XTDE1440"),
        "type-available" => (names.default_element_namespace.as_str(), "XTDE1428"),
        _ => ("", "XTDE1390"),
    };
    let list = |items: &mut dyn Iterator<Item = &str>| {
        let items: Vec<String> = items.map(quote).collect();
        format!("({})", items.join(", "))
    };
    let (s, p, l, u) = (g("s"), g("p"), g("l"), g("u"));
    let xslt = quote(XSLT_NS);
    let value = match local {
        "system-property" => {
            let cases: String = crate::static_eval::PROPERTIES
                .iter()
                .map(|n| {
                    format!(
                        "case {} return {} ",
                        quote(n),
                        quote(crate::static_eval::system_property(n))
                    )
                })
                .collect();
            format!("if ({u} eq {xslt}) then switch ({l}) {cases}default return '' else ''")
        }
        // The XSLT instructions, and EXSLT's `exsl:document` (decision
        // `exsl-document`).
        "element-available" => format!(
            "({u} eq '{EXSLT_COMMON_NS}' and {l} eq 'document') or {u} eq {xslt} and {l} = {}",
            list(
                &mut crate::names::ELEMENTS
                    .iter()
                    .map(|e| e.name)
                    .filter(|n| crate::static_eval::element_available(n))
            )
        ),
        "type-available" => format!(
            "{u} eq {} and {l} = {}",
            quote(crate::names::XS_NS),
            list(
                &mut urdr_xdm::AtomicType::ALL
                    .iter()
                    .map(|t| t.local_name())
                    .chain(crate::static_eval::NON_ATOMIC_BUILTIN_TYPES.iter().copied())
            )
        ),
        _ => {
            // The XSLT functions the engine does not have, then the
            // engine's own and the stylesheet's.
            let (n, a) = (g("n"), g("a"));
            let arities = if arity {
                format!("Q{{{}}}integer({})", crate::names::XS_NS, g("_arity"))
            } else {
                "0 to 20".to_owned()
            };
            // One comparison with a list, which stays shallow however
            // many functions it holds.
            let xslt_functions = format!(
                "(for {n} in {a} return {l} || '#' || {n}) = ({})",
                xslt_only_functions()
                    .map(|(f, k)| quote(&format!("{f}#{k}")))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            format!(
                "let {a} := {arities} return \
                 ({u} = ({xslt}, {}) and ({xslt_functions})) or \
                 ({u} eq '{EXSLT_COMMON_NS}' and {l} eq 'node-set' and {a} = 1) or \
                 (some {n} in {a} satisfies exists(function-lookup(QName({u}, {l}), {n})))",
                quote(FN_NS)
            )
        }
    };
    let xs = crate::names::XS_NS;
    let name = g("_name");
    let error = format!(
        "error(QName('http://www.w3.org/2005/xqt-errors', '{code}'), \
         '''' || {s} || ''' is not a valid QName with a declared prefix')"
    );
    format!(
        "let {s} := string({name}) \
         let {p} := if (starts-with({s}, 'Q{{')) then () \
                    else if (contains({s}, ':')) then substring-before({s}, ':') else '' \
         let {l} := if (starts-with({s}, 'Q{{')) then substring-after({s}, '}}') \
                    else if (contains({s}, ':')) then substring-after({s}, ':') else {s} \
         let {u} := if (starts-with({s}, 'Q{{')) then substring-before(substring-after({s}, 'Q{{'), '}}') \
                    else if ({p} eq '') then {} else map {{ {map} }}({p}) \
         return if (not({l} castable as Q{{{xs}}}NCName) \
                    or not(empty({p}) or {p} eq '' or {p} castable as Q{{{xs}}}NCName) \
                    or (exists({p}) and starts-with({s}, ':')) \
                    or empty({u}) or (starts-with({s}, 'Q{{') and not(contains({s}, '}}')))) \
                then {error} else ({value})",
        quote(default)
    )
}

/// The functions XSLT adds to those of XPath, by name and arity: the
/// ones the engine does not have.
fn xslt_only_functions() -> impl Iterator<Item = (&'static str, u8)> {
    XSLT_FUNCTION_REFS.iter().copied()
}

/// Whether `local` is one of the functions XSLT adds, in the standard
/// function namespace, with `arity` arguments or, with `None`, any.
pub(crate) fn is_xslt_function(local: &str, arity: Option<usize>) -> bool {
    xslt_only_functions().any(|(f, a)| f == local && arity.is_none_or(|n| n == usize::from(a)))
}

/// The XSLT functions, by name and arity, that the engine does not have
/// and that references (`name#arity`) reach through
/// [`xslt_function_refs`] and [`xslt_functions`].
const XSLT_FUNCTION_REFS: &[(&str, u8)] = &[
    ("system-property", 1),
    ("element-available", 1),
    ("function-available", 1),
    ("function-available", 2),
    ("type-available", 1),
    ("available-system-properties", 0),
    ("copy-of", 0),
    ("copy-of", 1),
    ("snapshot", 0),
    ("snapshot", 1),
    ("accumulator-before", 1),
    ("accumulator-after", 1),
    ("regex-group", 1),
    ("stream-available", 1),
    ("document", 1),
    ("document", 2),
    ("current", 0),
    ("current-group", 0),
    ("current-grouping-key", 0),
    ("current-merge-group", 0),
    ("current-merge-group", 1),
    ("current-merge-key", 0),
    ("unparsed-entity-uri", 1),
    ("unparsed-entity-uri", 2),
    ("unparsed-entity-public-id", 1),
    ("unparsed-entity-public-id", 2),
    ("key", 2),
    ("key", 3),
    ("current-output-uri", 0),
];

/// Replaces references such as `copy-of#1` to the XSLT functions that are
/// rewritten where they are called by inline functions that call them,
/// so the rewriting reaches them too. A function that reads the context
/// item takes the one at the time of the reference (section 3.1 of
/// XPath 3.1, on focus-dependent function references).
fn xslt_function_refs(e: &mut Expr) {
    let _ = walk_exprs(e, &mut |x| {
        // `function-lookup` finds them too: by a reference made here,
        // which this walk then reaches.
        if let ExprKind::FunctionCall { name, args } = &x.kind
            && is_fn(name, "function-lookup")
            && let [Argument::Expr(n), Argument::Expr(a)] = args.as_slice()
        {
            let g = |v: &str| format!("$Q{{{GEN_NS}}}{v}");
            // A flat `switch` on the name and arity, which stays shallow
            // however many functions it lists.
            let cases: String = XSLT_FUNCTION_REFS
                .iter()
                .map(|(f, arity)| format!("case 'Q{{{FN_NS}}}{f}#{arity}' return {f}#{arity} "))
                .collect();
            let text = format!(
                "let {n} := $Q{{{GEN_NS}}}_name, {a} := $Q{{{GEN_NS}}}_arity \
                 return switch (if ({n} instance of Q{{{xs}}}QName) \
                     then 'Q{{' || namespace-uri-from-QName({n}) || '}}' || local-name-from-QName({n}) || '#' || {a} \
                     else '') \
                   {cases} default return Q{{{FN_NS}}}function-lookup#2({n}, {a})",
                n = g("n"),
                a = g("a"),
                xs = crate::names::XS_NS,
            );
            if let Ok(t) = parse_template(&text, vec![("_name", n.clone()), ("_arity", a.clone())])
            {
                *x = t;
            }
            return Ok(());
        }
        let ExprKind::NamedFunctionRef { name, arity } = &x.kind else {
            return Ok(());
        };
        if !(name.uri.as_deref() == Some(FN_NS) || name.uri.is_none() && name.prefix.is_none()) {
            return Ok(());
        }
        let local = name.local.as_str();
        let with_context = match (local, arity.as_str()) {
            ("copy-of" | "snapshot", "0")
            | ("accumulator-before" | "accumulator-after", "1")
            | ("key", "2") => true,
            // A dynamic call runs without captured substrings
            // (section 15.3).
            ("regex-group", "1") => {
                if let Ok(t) = parse_template(
                    "function($Q{urn:urdr:xslt}n as Q{http://www.w3.org/2001/XMLSchema}integer) { '' }",
                    Vec::new(),
                ) {
                    *x = t;
                }
                return Ok(());
            }
            ("copy-of" | "snapshot" | "stream-available", "1")
            | ("document" | "function-available", "1" | "2")
            | ("system-property" | "element-available" | "type-available", "1")
            | ("available-system-properties" | "current-output-uri", "0")
            | ("key", "3") => false,
            _ => return Ok(()),
        };
        let n: usize = arity.parse().unwrap_or(0);
        let params: Vec<String> = (0..n).map(|i| format!("$Q{{{GEN_NS}}}a{i}")).collect();
        let call = format!("Q{{{FN_NS}}}{local}({})", params.join(", "));
        let text = if with_context {
            format!(
                "let $Q{{{GEN_NS}}}c := try {{ . }} catch Q{{{ERR_NS}}}XPDY0002 {{ () }} \
                 return function({}) {{ if (empty($Q{{{GEN_NS}}}c)) then {call} \
                   else $Q{{{GEN_NS}}}c ! {call} }}",
                params.join(", ")
            )
        } else {
            format!("function({}) {{ {call} }}", params.join(", "))
        };
        if let Ok(t) = parse_template(&text, Vec::new()) {
            *x = t;
        }
        Ok(())
    });
}

/// In a static expression, replaces a reference to
/// `available-system-properties#0`, written as such or looked up with
/// `function-lookup`, by an inline function that calls it; the call is
/// then replaced by its value as any other is
/// ([`crate::static_eval::substitute_xslt_functions`]). The other XSLT
/// functions take a name that must be a string literal there, so a
/// reference to them stays unknown.
pub(crate) fn static_function_refs(e: &mut Expr) {
    let _ = walk_exprs(e, &mut |x| {
        let text = match &x.kind {
            ExprKind::FunctionCall { name, args }
                if is_fn(name, "function-lookup")
                    && matches!(args.as_slice(), [Argument::Expr(_), Argument::Expr(_)]) =>
            {
                let (n, a) = (format!("$Q{{{GEN_NS}}}n"), format!("$Q{{{GEN_NS}}}a"));
                format!(
                    "let {n} := $Q{{{GEN_NS}}}_name, {a} := $Q{{{GEN_NS}}}_arity \
                     return if ({n} instance of Q{{{XS_NS}}}QName \
                         and namespace-uri-from-QName({n}) eq '{FN_NS}' \
                         and local-name-from-QName({n}) eq 'available-system-properties' \
                         and {a} eq 0) \
                       then function() {{ Q{{{FN_NS}}}available-system-properties() }} \
                       else Q{{{FN_NS}}}function-lookup#2({n}, {a})"
                )
            }
            ExprKind::NamedFunctionRef { name, arity }
                if name.local == "available-system-properties"
                    && (name.uri.as_deref() == Some(FN_NS)
                        || name.uri.is_none() && name.prefix.is_none())
                    && arity == "0" =>
            {
                format!("function() {{ Q{{{FN_NS}}}available-system-properties() }}")
            }
            _ => return Ok(()),
        };
        let holes = match &x.kind {
            ExprKind::FunctionCall { args, .. } => match args.as_slice() {
                [Argument::Expr(n), Argument::Expr(a)] => {
                    vec![("_name", n.clone()), ("_arity", a.clone())]
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        if let Ok(t) = parse_template(&text, holes) {
            *x = t;
        }
        Ok(())
    });
}

/// `fn:doc` with the address a call of `document()` names, when the
/// compiler can tell it: its first argument is a string literal without a
/// fragment identifier, and it resolves against the base URI of the
/// module, `base_uri`, because there is no second argument or the second
/// is `document('')`, the module itself (`document('')` alone is the
/// module too). `None` otherwise, and when the address does not resolve.
fn literal_document(uris: &Expr, base: Option<&Expr>, base_uri: &str) -> Option<Expr> {
    let ExprKind::Literal(Literal::String(href)) = &uris.kind else {
        return None;
    };
    if href.contains('#') || base_uri.is_empty() {
        return None;
    }
    if let Some(b) = base {
        let ExprKind::FunctionCall { name, args } = &b.kind else {
            return None;
        };
        let is_fn =
            name.uri.as_deref() == Some(FN_NS) || name.uri.is_none() && name.prefix.is_none();
        let module = matches!(
            args.as_slice(),
            [Argument::Expr(Expr { kind: ExprKind::Literal(Literal::String(s)), .. })] if s.is_empty()
        );
        if !(is_fn && name.local == "document" && module) {
            return None;
        }
    }
    // As the call would at run time: spaces, which a URI cannot hold,
    // are escaped.
    let href = href.replace(' ', "%20");
    let uri = urdr_xml_parse::uri::resolve_reference(&href, base_uri)?;
    Some(call(FN_NS, "doc", vec![string(&uri)]))
}

/// Replaces calls to the XSLT functions the engine does not have by
/// their definitions.
fn xslt_functions(e: &mut Expr, base_uri: &str) {
    let _ = walk_exprs(e, &mut |x| {
        // A reference to `unparsed-entity-uri#1` or `#2` (or the
        // public-id one) becomes an inline function that calls it with
        // two arguments, the first form with the context node at the
        // time of the reference.
        if let ExprKind::NamedFunctionRef { name, arity } = &x.kind
            && (name.uri.as_deref() == Some(FN_NS) || name.uri.is_none() && name.prefix.is_none())
            && matches!(
                name.local.as_str(),
                "unparsed-entity-uri" | "unparsed-entity-public-id"
            )
            && matches!(arity.as_str(), "1" | "2")
        {
            let f = &name.local;
            let text = if arity == "1" {
                format!(
                    "let $Q{{{GEN_NS}}}c := try {{ . }} catch Q{{{ERR_NS}}}XPDY0002 {{ () }} \
                     return function($Q{{{GEN_NS}}}e as Q{{{XS_NS}}}string) {{ \
                       Q{{{FN_NS}}}{f}($Q{{{GEN_NS}}}e, $Q{{{GEN_NS}}}c) }}"
                )
            } else {
                format!(
                    "function($Q{{{GEN_NS}}}e as Q{{{XS_NS}}}string, $Q{{{GEN_NS}}}c as node()) {{ \
                       Q{{{FN_NS}}}{f}($Q{{{GEN_NS}}}e, $Q{{{GEN_NS}}}c) }}"
                )
            };
            if let Ok(t) = parse_template(&text, Vec::new()) {
                *x = t;
            }
            return Ok(());
        }
        // A dynamic call to a function that reads the focus of the
        // instruction around it is an error (sections 14.2, 15.5.2, 20.4.1).
        if let ExprKind::NamedFunctionRef { name, arity } = &x.kind
            && (name.uri.as_deref() == Some(FN_NS) || name.uri.is_none() && name.prefix.is_none())
            && let Some((code, params)) = match (name.local.as_str(), arity.as_str()) {
                ("current", "0") => Some(("XTDE1360", 0)),
                ("current-group", "0") => Some(("XTDE1061", 0)),
                ("current-grouping-key", "0") => Some(("XTDE1071", 0)),
                ("current-merge-group", "0") => Some(("XTDE3480", 0)),
                ("current-merge-group", "1") => Some(("XTDE3480", 1)),
                ("current-merge-key", "0") => Some(("XTDE3510", 0)),
                _ => None,
            }
        {
            let message = format!("{}#{arity} is called dynamically", name.local);
            let params = (0..params).map(|i| gname(&format!("a{i}"))).collect();
            *x = inline_fn(params, error_call(code, &message));
            return Ok(());
        }
        let ExprKind::FunctionCall { name, args } = &x.kind else {
            return Ok(());
        };
        // EXSLT's `exsl:node-set`, which XSLT 1.0 stylesheets call to
        // use a result tree fragment as nodes: in XSLT 2.0 and later a
        // temporary tree already is one, so nodes pass through and other
        // items become text nodes.
        if name.uri.as_deref() == Some(EXSLT_COMMON_NS)
            && name.local == "node-set"
            && let [Argument::Expr(a)] = args.as_slice()
        {
            if let Ok(t) = parse_template(
                "$Q{urn:urdr:xslt}_v ! (if (. instance of node()) then . else text { string(.) })",
                vec![("_v", a.clone())],
            ) {
                *x = t;
            }
            return Ok(());
        }
        if !(name.uri.as_deref() == Some(FN_NS) || name.uri.is_none() && name.prefix.is_none()) {
            return Ok(());
        }
        let arg = |i: usize| match args.get(i) {
            Some(Argument::Expr(a)) => Some(a.clone()),
            _ => None,
        };
        let replacement = match (name.local.as_str(), args.len()) {
            ("document", 1 | 2) => {
                let Some(uris) = arg(0) else { return Ok(()) };
                // A literal address, against the module's own base URI
                // (no second argument, or `document('')`, the module
                // itself), is resolved now: the call becomes `fn:doc`
                // with a literal, which a host can read before the
                // transformation starts (decision `late-reads`).
                if let Some(t) = literal_document(&uris, arg(1).as_ref(), base_uri) {
                    *x = t;
                    return Ok(());
                }
                // The second argument's base URI, else each node's own;
                // a string uses the stylesheet's. A fragment identifier names the
                // element of the document with that ID (the documents
                // are XML): `XTDE1160` when it is not a name, and no
                // node when the document has no such element.
                // A relative reference with no base URI to resolve it
                // against is XTDE1162 (section 20.1): the second
                // argument has none, or without one the node that holds
                // the reference has none, as a parentless text node and
                // the nodes of a source given without an address. An
                // atomic value resolves against the stylesheet's.
                // Spaces, which a URI cannot hold, are escaped.
                let has_base = arg(1).is_some();
                let base = arg(1).unwrap_or_else(empty);
                let fallback = format!("'{}'", base_uri.replace('\'', "''"));
                let text = format!(
                    "let $Q{{{GEN_NS}}}b := $Q{{{GEN_NS}}}_base ! base-uri(.) \
                     for $Q{{{GEN_NS}}}u in $Q{{{GEN_NS}}}_uris \
                     for $Q{{{GEN_NS}}}s in data($Q{{{GEN_NS}}}u) \
                     let $Q{{{GEN_NS}}}r := if ({has}) then $Q{{{GEN_NS}}}b \
                       else if ($Q{{{GEN_NS}}}u instance of node()) then base-uri($Q{{{GEN_NS}}}u) else {fallback} \
                     let $Q{{{GEN_NS}}}h := string($Q{{{GEN_NS}}}s) \
                     let $Q{{{GEN_NS}}}f := substring-after($Q{{{GEN_NS}}}h, '#') \
                     let $Q{{{GEN_NS}}}h := replace(if (contains($Q{{{GEN_NS}}}h, '#')) then substring-before($Q{{{GEN_NS}}}h, '#') else $Q{{{GEN_NS}}}h, ' ', '%20') \
                     return if (empty($Q{{{GEN_NS}}}r) and not(matches($Q{{{GEN_NS}}}h, '^[a-zA-Z][a-zA-Z0-9+.\\-]*:'))) \
                       then error(QName('{err}', 'err:XTDE1162'), 'there is no base URI to resolve ''' || $Q{{{GEN_NS}}}h || ''' against') \
                       else if ($Q{{{GEN_NS}}}f eq '') then doc(resolve-uri($Q{{{GEN_NS}}}h, $Q{{{GEN_NS}}}r)) \
                       else if (not($Q{{{GEN_NS}}}f castable as Q{{{xs}}}NCName)) \
                       then error(QName('{err}', 'err:XTDE1160'), 'the fragment identifier ''' || $Q{{{GEN_NS}}}f || ''' is not an ID') \
                       else id($Q{{{GEN_NS}}}f, doc(resolve-uri($Q{{{GEN_NS}}}h, $Q{{{GEN_NS}}}r)))",
                    xs = crate::names::XS_NS,
                    has = if has_base { "true()" } else { "false()" },
                    err = crate::names::ERR_NS,
                );
                match parse_template(&text, vec![("_uris", uris), ("_base", base)]) {
                    // `/self::node()` puts the documents in document order
                    // without duplicates.
                    Ok(t) => ex(ExprKind::Path {
                        root: PathRoot::Relative,
                        steps: vec![
                            expr_step(t),
                            axis_step(
                                urdr_xq_syntax::ast::Axis::SelfAxis,
                                kind(KindTest::AnyKind),
                                Vec::new(),
                            ),
                        ],
                    }),
                    Err(_) => return Ok(()),
                }
            }
            // The engine functions `urdr:unparsed-entity-uri` and
            // `urdr:unparsed-entity-public-id` (decision
            // `unparsed-entity-functions`), with the checks of sections 20.1.1
            // and 20.1.2: no context node, or a tree whose root is not a
            // document node, is XTDE1370 or XTDE1380.
            (f @ ("unparsed-entity-uri" | "unparsed-entity-public-id"), 1 | 2) => {
                let Some(entity) = arg(0) else { return Ok(()) };
                let (code, what) = if f == "unparsed-entity-uri" {
                    ("XTDE1370", "unparsed-entity-uri()")
                } else {
                    ("XTDE1380", "unparsed-entity-public-id()")
                };
                // Without a second argument, the context node: absent in
                // a function body.
                let node = arg(1).unwrap_or_else(|| {
                    parse_template(
                        "try { . } catch Q{http://www.w3.org/2005/xqt-errors}XPDY0002 { () }",
                        Vec::new(),
                    )
                    .unwrap_or_else(|_| empty())
                });
                let n = format!("$Q{{{GEN_NS}}}n");
                let text = format!(
                    "let {n} := $Q{{{GEN_NS}}}_node return \
                     if ({n} instance of node() and root({n}) instance of document-node()) \
                     then Q{{{URDR}}}{f}($Q{{{GEN_NS}}}_entity, {n}) \
                     else if (empty({n}) or {n} instance of node()) then $Q{{{GEN_NS}}}_error \
                     else root({n})",
                    URDR = urdr_xq_functions::URDR_NAMESPACE,
                );
                let error = error_call(
                    code,
                    &format!("{what} needs a context node or a node whose root is a document node"),
                );
                match parse_template(
                    &text,
                    vec![("_node", node), ("_entity", entity), ("_error", error)],
                ) {
                    Ok(t) => t,
                    Err(_) => return Ok(()),
                }
            }
            // A stream is available when the document is, or when the
            // resource is XML as far as the start tag of its outermost
            // element: the function looks no further (section 18.1.3).
            ("stream-available", 1) => {
                let Some(uri) = arg(0) else { return Ok(()) };
                let urdr = urdr_xq_functions::URDR_NAMESPACE;
                let text = format!(
                    "let $Q{{{GEN_NS}}}u := $Q{{{GEN_NS}}}_uri treat as Q{{{XS_NS}}}string? \
                     return exists($Q{{{GEN_NS}}}u) and ( \
                       let $Q{{{GEN_NS}}}a := resolve-uri($Q{{{GEN_NS}}}u, '{}') \
                       return doc-available($Q{{{GEN_NS}}}a) \
                         or (try {{ Q{{{urdr}}}xml-starts(unparsed-text($Q{{{GEN_NS}}}a)) }} \
                             catch * {{ false() }}))",
                    base_uri.replace('\'', "''")
                );
                match parse_template(&text, vec![("_uri", uri)]) {
                    Ok(t) => t,
                    Err(_) => return Ok(()),
                }
            }
            // The base URI of the stylesheet element the expression is
            // in, which differs between modules (section 5.1.1).
            ("static-base-uri", 0) if !base_uri.is_empty() => {
                let text = format!(
                    "Q{{http://www.w3.org/2001/XMLSchema}}anyURI('{}')",
                    base_uri.replace('\'', "''")
                );
                match parse_template(&text, Vec::new()) {
                    Ok(t) => t,
                    Err(_) => return Ok(()),
                }
            }
            // A parentless deep copy of each node (`fn:snapshot` copies the
            // ancestors too; here it is the same as `fn:copy-of`).
            // A copy of the node with its ancestors, each with its
            // attributes and namespaces but no other children (section
            // 20.6.2); the result is the node's copy in that tree.
            ("snapshot", 0 | 1) => {
                // A copy of each node with copies of its ancestors, their
                // attributes and namespaces (section 20.4.2): the
                // ancestors are rebuilt outermost first, the innermost
                // holding a copy of the node, and the copy is found again
                // in the rebuilt tree. The copies keep their types, as
                // those of `fn:copy-of` do; the pragma is inside the
                // function, whose body runs in its own scope.
                let items = arg(0).unwrap_or_else(|| ex(ExprKind::ContextItem));
                let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
                let (o, anc, build, slf, i, a, root, parent, n) = (
                    g("o"),
                    g("anc"),
                    g("build"),
                    g("self"),
                    g("i"),
                    g("a"),
                    g("root"),
                    g("parent"),
                    g("n"),
                );
                let text = format!(
                    "{items} ! (let {o} := . let {anc} := if ({o} instance of node()) then {o}/ancestor::node() else () return \
                     if (empty({anc})) then {copy} else \
                     let {build} := function({slf}, {i}) {{ (# Q{{urn:urdr}}construction preserve #) {{ \
                       if ({i} gt count({anc})) then \
                         (if ({o} instance of attribute() or {o} instance of namespace-node()) \
                          then () else {o}) \
                       else let {a} := {anc}[{i}] return \
                         if ({a} instance of document-node()) \
                         then (# Q{{urn:urdr}}copy-base-uri #) {{ ({a}, document {{ {slf}({slf}, {i} + 1) }}) }} \
                         else (# Q{{urn:urdr}}copy-base-uri #) {{ ({a}, \
                           element {{ node-name({a}) }} {{ {ns}, {a}/@*, {slf}({slf}, {i} + 1) }}) }} }} }} \
                     let {root} := {build}({build}, 1) \
                     let {parent} := fold-left(2 to count({anc}), {root}, function({n}, {i}) {{ {n}/node() }}) \
                     return Q{{urn:urdr}}copy-accumulators(typeswitch ({o}) \
                       case attribute() return {parent}/@*[node-name(.) eq node-name({o})] \
                       case namespace-node() return {namespaces} \
                       default return {parent}/node(), {o}))",
                    items = g("_items"),
                    copy = g("_copy"),
                    ns = g("_ns"),
                    namespaces = g("_namespaces"),
                );
                // XQuery has no namespace axis, so that step is parsed as
                // XPath.
                let namespaces = {
                    let options = urdr_xq_syntax::ParseOptions {
                        language: urdr_xq_syntax::Language::XPath,
                        version: urdr_xq_syntax::Version::V3_1,
                        xml11: false,
                        update: false,
                    };
                    let t = format!("{parent}/namespace::*[local-name(.) eq local-name({o})]");
                    match urdr_xq_syntax::parse_expr_in(&t, 0..t.len(), options) {
                        Ok(mut e) => {
                            let _ = walk_exprs(&mut e, &mut |x| {
                                x.span = sp();
                                Ok(())
                            });
                            e
                        }
                        Err(_) => return Ok(()),
                    }
                };
                let Ok(copy) = copy_of(var(gname("o"))) else {
                    return Ok(());
                };
                match parse_template(
                    &text,
                    vec![
                        ("_items", items),
                        ("_copy", copy),
                        ("_ns", copy_namespaces(var(gname("a")))),
                        ("_namespaces", namespaces),
                    ],
                ) {
                    Ok(t) => t,
                    Err(_) => return Ok(()),
                }
            }
            ("copy-of", 0 | 1) => {
                let items = arg(0).unwrap_or_else(|| ex(ExprKind::ContextItem));
                match copy_of(items) {
                    Ok(t) => t,
                    Err(_) => return Ok(()),
                }
            }
            _ => return Ok(()),
        };
        *x = replacement;
        Ok(())
    });
}

/// Whether any template or function of the stylesheet has an
/// `xsl:result-document`.
fn uses_result_documents(s: &Stylesheet) -> bool {
    fn any(instrs: &[Instr]) -> bool {
        instrs.iter().any(|i| match i {
            Instr::Xsl(x) => x.name == "result-document" || any(&x.children),
            Instr::Literal(l) => any(&l.children),
            _ => false,
        })
    }
    s.declarations.iter().any(|d| any(&d.element.children))
}

/// Whether `e` may read a document by its URI: it calls or names
/// `fn:doc`, `fn:doc-available`, `fn:collection` or `fn:uri-collection`
/// (`document()` is a call of `fn:doc` by now), or finds a function by
/// name at run time.
fn reads_documents(e: &Expr) -> bool {
    let mut e = e.clone();
    let mut found = false;
    let _ = walk_exprs(&mut e, &mut |x| {
        let name = match &x.kind {
            ExprKind::FunctionCall { name, .. } | ExprKind::NamedFunctionRef { name, .. } => name,
            _ => return Ok(()),
        };
        let builtin =
            name.uri.as_deref() == Some(FN_NS) || name.uri.is_none() && name.prefix.is_none();
        found |= builtin
            && matches!(
                name.local.as_str(),
                "doc" | "doc-available" | "collection" | "uri-collection" | "function-lookup"
            );
        Ok(())
    });
    found
}

/// The used packages whose whitespace rules differ from the top-level
/// package's, each with the number of its document set, and for each
/// set, from 1, a package that has its rules. Packages with the same
/// rules share a set.
fn document_sets(s: &Stylesheet) -> (Vec<(u32, u32)>, Vec<u32>) {
    let top = crate::space::SpaceRules::of(s);
    let mut packages: Vec<u32> = s
        .declarations
        .iter()
        .map(|d| d.package)
        .filter(|p| *p != 0)
        .collect();
    packages.sort_unstable();
    packages.dedup();
    let mut sets: Vec<(u32, crate::space::SpaceRules)> = Vec::new();
    let mut of = Vec::new();
    for p in packages {
        let rules = crate::space::SpaceRules::of_package(s, p);
        if rules.same_as(&top) {
            continue;
        }
        let set = match sets.iter().position(|(_, r)| r.same_as(&rules)) {
            Some(i) => i,
            None => {
                sets.push((p, rules));
                sets.len() - 1
            }
        };
        of.push((p, u32::try_from(set + 1).unwrap_or(u32::MAX)));
    }
    (of, sets.into_iter().map(|(p, _)| p).collect())
}

/// Whether any template or function of the stylesheet has an `xsl:try`.
fn uses_try(s: &Stylesheet) -> bool {
    fn any(instrs: &[Instr]) -> bool {
        instrs.iter().any(|i| match i {
            Instr::Xsl(x) => x.name == "try" || any(&x.children),
            Instr::Literal(l) => any(&l.children),
            _ => false,
        })
    }
    s.declarations.iter().any(|d| any(&d.element.children))
}

/// Whether the items `e` gives may include an `xsl:result-document`
/// marker. It is `false` only where the shape of `e` shows that it gives
/// nodes and strings made on the spot: text, attribute, comment,
/// processing-instruction, namespace and document constructors, an
/// element whose content cannot hold a marker either (one that can is
/// followed by the markers that rose out of it), literals, the strings
/// of `urdr:simple-content` and `urdr:format-numbers`, and sequences,
/// conditions and loops over those. Anything else may: the results of
/// templates and functions, and whatever an expression selects.
fn may_hold_markers(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Literal(_)
        | ExprKind::CompText(_)
        | ExprKind::CompAttribute(..)
        | ExprKind::CompNamespace(..)
        | ExprKind::CompComment(_)
        | ExprKind::CompPi(..)
        | ExprKind::CompDocument(_) => false,
        ExprKind::CompElement(_, content) => content.as_deref().is_some_and(may_hold_markers),
        ExprKind::Sequence(items) => items.iter().any(may_hold_markers),
        ExprKind::If {
            then, otherwise, ..
        } => may_hold_markers(then) || may_hold_markers(otherwise),
        ExprKind::Flwor { ret, .. } => may_hold_markers(ret),
        ExprKind::Binary {
            op: BinaryOp::SimpleMap,
            rhs,
            ..
        } => may_hold_markers(rhs),
        // A shallow copy gives what its constructor makes.
        ExprKind::Extension {
            pragmas,
            body: Some(body),
        } if is_copy_base(pragmas) => match &body.kind {
            ExprKind::Sequence(items) => items.last().is_some_and(may_hold_markers),
            _ => true,
        },
        ExprKind::Extension { body, .. } => body.as_deref().is_some_and(may_hold_markers),
        ExprKind::FunctionCall { name, args }
            if name.uri.as_deref() == Some(urdr_xq_functions::URDR_NAMESPACE) =>
        {
            match name.local.as_str() {
                "simple-content" | "format-numbers" => false,
                "attributes-first" => args.iter().any(|a| match a {
                    Argument::Expr(content) => may_hold_markers(content),
                    Argument::Placeholder(_) => true,
                }),
                _ => true,
            }
        }
        _ => true,
    }
}

/// Replaces `regex-group(n)` in `e` by group `n` of the match `seg` (an
/// expression for an `fn:match` element, or for none), or by `""` where
/// there is no match.
fn bind_regex_group(e: &mut Expr, seg: Option<&str>) {
    let _ = walk_exprs(e, &mut |x| {
        let ExprKind::FunctionCall { name, args } = &x.kind else {
            return Ok(());
        };
        if !is_fn(name, "regex-group") || args.len() != 1 {
            return Ok(());
        }
        let Some(Argument::Expr(n)) = args.first() else {
            return Ok(());
        };
        let replacement = match seg {
            None => string(""),
            Some(s) => {
                let text = format!(
                    "let $Q{{{GEN_NS}}}gn := $Q{{{GEN_NS}}}_n return if ($Q{{{GEN_NS}}}gn eq 0) then string({s}) \
                     else string(({s}//fn:group[@nr = $Q{{{GEN_NS}}}gn])[1])"
                );
                match parse_template(&text, vec![("_n", n.clone())]) {
                    Ok(t) => t,
                    Err(_) => return Ok(()),
                }
            }
        };
        *x = replacement;
        Ok(())
    });
}

/// Replaces `current-output-uri()` in `e` by `out`. Inside an inline
/// function, and through a function reference, it is empty: a function
/// body runs in temporary output state (XSLT 3.0, section 25.2).
fn bind_output_uri(e: &mut Expr, out: &Expr) {
    match &e.kind {
        ExprKind::FunctionCall { name, args }
            if args.is_empty() && is_fn(name, "current-output-uri") =>
        {
            *e = out.clone();
            return;
        }
        ExprKind::NamedFunctionRef { name, arity }
            if arity == "0" && is_fn(name, "current-output-uri") =>
        {
            *e = inline_fn(Vec::new(), empty());
            return;
        }
        ExprKind::InlineFunction { .. } => {
            let none = empty();
            for_each_operand(e, &mut |x| bind_output_uri(x, &none));
            return;
        }
        _ => {}
    }
    for_each_operand(e, &mut |x| bind_output_uri(x, out));
}

/// Replaces `current-group()` and `current-grouping-key()` by the errors
/// they raise where no group is being processed.
fn unbound_group_functions(e: &mut Expr) {
    let _ = walk_exprs(e, &mut |x| {
        if let ExprKind::FunctionCall { name, args } = &x.kind
            && args.is_empty()
        {
            if is_fn(name, "current-merge-group") {
                *x = error_call(
                    "XTDE3480",
                    "current-merge-group() is used outside xsl:merge-action",
                );
            } else if is_fn(name, "current-merge-key") {
                *x = error_call(
                    "XTDE3510",
                    "current-merge-key() is used outside xsl:merge-action",
                );
            } else if is_fn(name, "current-group") {
                *x = error_call("XTDE1061", "current-group() is used outside any group");
            } else if is_fn(name, "current-grouping-key") {
                *x = error_call(
                    "XTDE1071",
                    "current-grouping-key() is used where there is no grouping key",
                );
            }
        }
        Ok(())
    });
}

/// Replaces `current-group()` and `current-grouping-key()` in `e` by the
/// variables `group` and `key`. Without a key (`group-starting-with` and
/// `group-ending-with`), `current-grouping-key()` raises `XTDE1071`.
fn bind_group(e: &mut Expr, group: &Name, key: Option<&Name>) {
    let _ = walk_exprs(e, &mut |x| {
        if let ExprKind::FunctionCall { name, args } = &x.kind
            && args.is_empty()
        {
            if is_fn(name, "current-group") {
                *x = var(group.clone());
            } else if is_fn(name, "current-grouping-key") {
                *x = match key {
                    Some(key) => var(key.clone()),
                    None => error_call(
                        "XTDE1071",
                        "current-grouping-key() is used in a group that has no grouping key",
                    ),
                };
            }
        }
        Ok(())
    });
}

/// Replaces `current-merge-group()`, `current-merge-group($source)` and
/// `current-merge-key()` in `e` by lookups in the group map `g`
/// (section 15.5).
fn bind_merge(e: &mut Expr, g: &Name) {
    let get = |k: &str| call(MAP_NS, "get", vec![var(g.clone()), string(k)]);
    let _ = walk_exprs(e, &mut |x| {
        if let ExprKind::FunctionCall { name, args } = &x.kind {
            if is_fn(name, "current-merge-group") && args.is_empty() {
                *x = get("all");
            } else if is_fn(name, "current-merge-key") && args.is_empty() {
                *x = get("key");
            } else if is_fn(name, "current-merge-group") && args.len() == 1 {
                let Argument::Expr(a) = &args[0] else {
                    return Ok(());
                };
                let a = a.clone();
                let by = get("by");
                if let Ok(lookup) = parse_template(
                    "let $n := string($Q{urn:urdr:xslt}_a) return \
                     if (map:contains($Q{urn:urdr:xslt}_by, $n)) then $Q{urn:urdr:xslt}_by($n) \
                     else error(QName('http://www.w3.org/2005/xqt-errors', 'err:XTDE3490'), \
                       'xsl:merge has no merge source named ' || $n)",
                    vec![("_a", a), ("_by", by)],
                ) {
                    *x = lookup;
                }
            }
        }
        Ok(())
    });
}

/// The checks of `xsl:global-context-item` (section 5.3.3): the
/// declarations of the stylesheet's modules must agree (`XTSE3087`, and
/// `XTSE3089` for `as` with `use="absent"`), and the global context item
/// must be there when required (`XTDE3086`) and of the declared type
/// (`XTTE0590`). An expression that raises the dynamic errors, if any is
/// needed.
fn global_context_item(s: &Stylesheet) -> Result<Option<Expr>> {
    let mut own: Vec<&XslElement> = Vec::new();
    let mut checks = Vec::new();
    for d in &s.declarations {
        let e = &d.element;
        if e.name != "global-context-item" {
            continue;
        }
        let used = e.text("use").map_or("optional", str::trim);
        if used == "absent" && e.attr("as").is_some() {
            return Err(err(
                "XTSE3089",
                "xsl:global-context-item with use=\"absent\" cannot have an as attribute",
            ));
        }
        if d.package != 0 {
            // A used package's declaration is ignored, unless it
            // requires a context item, which the package cannot have.
            if used == "required" {
                checks.push(error_call(
                    "XTTE0590",
                    "a used package requires a global context item",
                ));
            }
            continue;
        }
        for o in &own {
            let same_module = o.pos.file == e.pos.file;
            let o_use = o.text("use").map_or("optional", str::trim);
            let as_text = |x: &XslElement| crate::package::type_text(type_attr(x).as_ref());
            if same_module || o_use != used || as_text(o) != as_text(e) {
                return Err(err(
                    "XTSE3087",
                    if same_module {
                        "a stylesheet module has more than one xsl:global-context-item"
                    } else {
                        "the xsl:global-context-item declarations do not agree"
                    },
                ));
            }
        }
        own.push(e);
    }
    if let Some(e) = own.first() {
        let item = try_(ex(ExprKind::ContextItem), empty());
        if e.text("use").map(str::trim) == Some("required") {
            checks.push(if_(
                fn_("empty", vec![item.clone()]),
                error_call("XTDE3086", "the stylesheet requires a global context item"),
                empty(),
            ));
        }
        if let Some(ty) = type_attr(e) {
            let fits = ex(ExprKind::InstanceOf(Box::new(item.clone()), Box::new(ty)));
            checks.push(if_(
                and(fn_("exists", vec![item]), fn_("not", vec![fits])),
                error_call(
                    "XTTE0590",
                    "the global context item does not match the type xsl:global-context-item declares",
                ),
                empty(),
            ));
        }
    }
    Ok((!checks.is_empty()).then(|| seq(checks)))
}

/// Whether `l` is empty or a valid `xs:language`.
fn is_language(l: &str) -> bool {
    l.is_empty()
        || l.split('-').enumerate().all(|(i, part)| {
            (1..=8).contains(&part.len())
                && part.chars().all(|c| {
                    if i == 0 {
                        c.is_ascii_alphabetic()
                    } else {
                        c.is_ascii_alphanumeric()
                    }
                })
        })
}

/// Variables and their values, bound in order.
type Bindings = Vec<(Name, Expr)>;

/// `e` with the variables `bindings` bound around it.
fn lets(bindings: Bindings, e: Expr) -> Expr {
    bindings
        .into_iter()
        .rev()
        .fold(e, |e, (n, v)| let_(n, v, e))
}

/// `function($a, $b, ...) { body }`.
fn inline_fn(params: Vec<Name>, body: Expr) -> Expr {
    ex(ExprKind::InlineFunction {
        annotations: Vec::new(),
        params: params
            .into_iter()
            .map(|name| Param { name, ty: None })
            .collect(),
        ret: None,
        body: Some(Box::new(body)),
    })
}

fn err(code: &str, message: impl Into<String>) -> XsltError {
    XsltError::new(code, message)
}

fn qname_of(e: &XslElement, attr: &str) -> Option<QName> {
    let t = e.text(attr)?;
    resolve_qname(t, &e.settings.names, None)
        .ok()
        .map(|n| (n.uri, n.local))
}

fn yes(e: &XslElement, attr: &str) -> bool {
    matches!(e.text(attr), Some("yes" | "true" | "1"))
}

/// Whether the yes-or-no attribute `attr` of `e` is no (absent: false).
fn no(e: &XslElement, attr: &str) -> bool {
    matches!(e.text(attr).map(str::trim), Some("no" | "false" | "0"))
}

fn children<'a>(e: &'a XslElement, local: &'a str) -> impl Iterator<Item = &'a XslElement> {
    e.children.iter().filter_map(move |c| match c {
        Instr::Xsl(x) if x.name == local => Some(x),
        _ => None,
    })
}

/// The content of `e` that is its sequence constructor: everything but
/// the leading `xsl:param`, `xsl:sort`, `xsl:with-param` and
/// `xsl:context-item` children.
fn body(e: &XslElement) -> Vec<&Instr> {
    e.children
        .iter()
        .filter(|c| {
            !matches!(c, Instr::Xsl(x) if matches!(x.name, "param" | "sort" | "with-param" | "context-item" | "fallback" | "on-completion"))
        })
        .collect()
}

fn expr_attr(e: &XslElement, attr: &str) -> Result<Option<Expr>> {
    match e.attr(attr).map(|a| &a.value) {
        Some(Value::Expr(x)) => Ok(Some(x.clone())),
        Some(Value::Deferred(error)) => Err(error.clone()),
        _ => Ok(None),
    }
}

fn type_attr(e: &XslElement) -> Option<SequenceType> {
    match e.attr("as").map(|a| &a.value) {
        Some(Value::Type(t)) => Some(t.clone()),
        _ => None,
    }
}

/// Whether a parameter is implicitly mandatory: it has neither `select`
/// nor content, and an `as` type the empty sequence does not match, so
/// it has no default value (section 9.3).
pub(crate) fn implicitly_mandatory(p: &XslElement) -> bool {
    p.attr("select").is_none()
        && body(p).is_empty()
        && matches!(
            type_attr(p),
            Some(SequenceType::Item(
                _,
                urdr_xq_syntax::ast::Occurrence::One | urdr_xq_syntax::ast::Occurrence::OneOrMore
            ))
        )
}

/// The stylesheet functions with public or final visibility, which the
/// target expression of `xsl:evaluate` may call (section 10.4.1).
fn public_functions(s: &Stylesheet) -> Vec<(QName, usize)> {
    let mut out = Vec::new();
    for d in &s.declarations {
        if d.element.name != "function" {
            continue;
        }
        let Some(n) = qname_of(&d.element, "name") else {
            continue;
        };
        let arity = children(&d.element, "param").count();
        let public = match s.visibility(ComponentKind::Function, &n, arity) {
            Some(v) => v.is_exposed(),
            None => matches!(
                d.element.text("visibility").map(str::trim),
                Some("public" | "final")
            ),
        };
        if public && !out.contains(&(n.clone(), arity)) {
            out.push((n, arity));
        }
    }
    out
}

/// The namespaces of the stylesheet's functions, or `None` when it uses
/// packages, whose functions it does not list.
fn function_namespaces(s: &Stylesheet) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for d in &s.declarations {
        match d.element.name {
            "use-package" => return None,
            "function" => {
                if let Some(n) = qname_of(&d.element, "name")
                    && !out.contains(&n.0)
                {
                    out.push(n.0);
                }
            }
            _ => {}
        }
    }
    Some(out)
}

/// In backwards- or forwards-compatible mode, a call to a function in a
/// namespace neither the engine nor the stylesheet has functions in is
/// an extension function this processor does not have: an error only
/// when it is evaluated (`XTDE1425`, sections 3.9 and 24.1.2), so a call
/// guarded by `function-available` is fine. Elsewhere it stays the
/// static error `XPST0017`.
fn unknown_extension_functions(e: &mut Expr, stylesheet_namespaces: &[String]) {
    let _ = walk_exprs(e, &mut |x| {
        let ExprKind::FunctionCall { name, args } = &x.kind else {
            return Ok(());
        };
        let Some(uri) = name.uri.as_deref() else {
            return Ok(());
        };
        let known = uri.is_empty()
            || crate::analyze::RESERVED.contains(&uri)
            || uri == crate::names::ERR_NS
            || uri == GEN_NS
            || stylesheet_namespaces.iter().any(|n| n == uri)
            || urdr_xq_functions::Namespace::from_uri(uri).is_some();
        if known {
            return Ok(());
        }
        *x = error_call(
            "XTDE1425",
            &format!(
                "Q{{{uri}}}{}#{} is an extension function this processor does not have",
                name.local,
                args.len()
            ),
        );
        Ok(())
    });
}

/// Raises `XTDE0700` for the parameter `local` that has no value.
fn missing_param(local: &str) -> Expr {
    fn_(
        "error",
        vec![
            fn_(
                "QName",
                vec![string(crate::names::ERR_NS), string("err:XTDE0700")],
            ),
            string(&format!("the required parameter ${local} is not given")),
        ],
    )
}

/// A template rule of a mode.
struct Rule {
    pattern: Expr,
    template: usize,
    priority: f64,
    precedence: u32,
    /// The lowest precedence `xsl:apply-imports` in this rule looks at
    /// ([`crate::compile::Declaration::imports_from`]).
    imports_from: u32,
    order: usize,
}

/// A mode and its rules, best first.
#[derive(Default)]
struct Mode {
    rules: Vec<Rule>,
    on_no_match: String,
    /// `on-multiple-match="fail"`: two best rules are `XTDE0540`.
    fail_on_multiple: bool,
    /// `warning-on-multiple-match` and `warning-on-no-match`.
    warn_on_multiple: bool,
    warn_on_no_match: bool,
    /// `typed`: `Some(true)` for `yes`, `strict` and `lax`, which accept
    /// only typed elements and attributes (`XTTE3100`); `Some(false)` for
    /// `no`, which accepts only untyped ones (`XTTE3110`).
    typed: Option<bool>,
    /// `typed="strict"` (`Some(true)`) or `"lax"` (`Some(false)`): an
    /// element name that begins a pattern of the mode means
    /// `schema-element(name)` when the schema declares it (section 6.7.4).
    implicit_schema_elements: Option<bool>,
    /// The `xsl:mode` declaration whose `use-accumulators` says which
    /// accumulators apply to the initial match selection when the mode
    /// is the initial mode (section 18.2.2), by its place among the
    /// stylesheet's declarations: none apply without one.
    declaration: Option<usize>,
}

/// Rewrites `p`, a pattern of a mode with `typed="strict"` (`strict`) or
/// `"lax"`: the first step of each path that tests an element name on the
/// child axis becomes `schema-element(name)` if `schema` declares the
/// element (section 6.7.4). Under `strict` an undeclared name is
/// `XTSE3105`.
fn implicit_schema_elements(
    p: &mut Expr,
    schema: Option<&urdr_xml_validate::xsd::Schema>,
    strict: bool,
) -> Result<()> {
    use urdr_xq_syntax::ast::Axis;
    match &mut p.kind {
        ExprKind::Binary {
            op: BinaryOp::Union | BinaryOp::Intersect | BinaryOp::Except,
            lhs,
            rhs,
        } => {
            implicit_schema_elements(lhs, schema, strict)?;
            implicit_schema_elements(rhs, schema, strict)
        }
        ExprKind::Path { steps, .. } => {
            if let Some(Step {
                kind:
                    StepKind::Axis {
                        axis: Axis::Child,
                        test,
                        ..
                    },
                ..
            }) = steps.first_mut()
                && let NodeTest::Name(NameTest::Name(n)) = test
            {
                let uri = n.uri.as_deref().unwrap_or_default();
                if schema.is_some_and(|s| s.element(uri, &n.local).is_some()) {
                    *test = NodeTest::Kind(KindTest::SchemaElement(n.clone()));
                } else if strict {
                    return Err(err(
                        "XTSE3105",
                        format!(
                            "a pattern of a mode with typed=\"strict\" names the element Q{{{uri}}}{}, which the schema does not declare",
                            n.local
                        ),
                    ));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

struct Gen<'s> {
    s: &'s Stylesheet,
    /// `xsl:accumulator` declarations, the one with the highest
    /// precedence for each name, by `Q{uri}local`; the index is the
    /// accumulator's function `acc{i}`.
    accumulators: Vec<(String, &'s XslElement)>,
    /// `xsl:key` declarations by key name, in declaration order; the
    /// index is the key's function `k{i}`.
    keys: Vec<(QName, Vec<&'s XslElement>)>,
    /// `xsl:attribute-set` declarations by name, lowest precedence first;
    /// the index is the set's function `as{i}`.
    attribute_sets: Vec<(QName, Vec<&'s XslElement>)>,
    /// The map keys that mark `xsl:next-iteration` and `xsl:break` of the
    /// `xsl:iterate` instructions being generated, innermost last.
    iterations: Vec<String>,
    /// See [`Generated::result_document_names`].
    result_document_names: Vec<crate::xpath::NameContext>,
    /// See [`Generated::places`].
    places: Vec<Pos>,
    /// The functions that index the nodes `xsl:number level="any"`
    /// counts, one per instruction that can use one (`nx{i}`), and the
    /// search over them; see [`Gen::number`].
    number_indexes: Vec<PrologDecl>,
    /// Whether `nbefore`, the search the `xsl:number` indexes share, is
    /// among them.
    nbefore_declared: bool,
    /// Named templates by name: index into `templates`.
    named: HashMap<QName, usize>,
    /// For each template, whether its body, or a template it calls by
    /// name, reads the caller's current mode or template rule; computed
    /// on first use by [`Gen::reads_caller_state`].
    reads_state: Option<Vec<bool>>,
    /// For each attribute set, whether it reads the caller's current
    /// mode or rule (see `set_reads_caller_state`).
    set_reads_state: Option<Vec<bool>>,
    /// Generating the body of an attribute set.
    in_attribute_set: bool,
    /// All templates.
    templates: Vec<&'s XslElement>,
    /// Modes by name (`None`: the unnamed mode).
    modes: Vec<(Option<QName>, Mode)>,
    /// Whether a template body is being generated (`$tunnel` and the
    /// current mode exist).
    in_template: bool,
    /// Whether the stylesheet has `xsl:result-document`, whose markers
    /// must rise out of the content of nodes.
    lift: bool,
    /// Whether the stylesheet has both `xsl:result-document` and
    /// `xsl:try`. A caught error drops the value of its `xsl:try`, and
    /// the markers of the result documents in it; a result document that
    /// was finished stays all the same (decision
    /// `result-documents-in-try`). So each marker is also noted with the
    /// evaluator (`urdr:result-document`), which refuses a URI that is
    /// taken where the instruction stands, and the module ends by handing
    /// over what was noted ([`FINISHED_KEY`]).
    keep_finished: bool,
    /// The package of the element whose code is being generated
    /// (`Settings::package`), which goes with [`Gen::names`].
    package: u32,
    /// The packages whose whitespace rules differ from the top-level
    /// package's, each with the number of the document set its code
    /// reads ([`Generated::document_packages`]). Empty in nearly every
    /// stylesheet, and then nothing is generated for it.
    document_sets: HashMap<u32, u32>,
    /// The content of the instruction being generated, bound to a
    /// variable whose `xsl:result-document` markers [`Gen::xsl`] puts
    /// beside the node it makes.
    pending_lift: Option<(Name, Expr)>,
    /// Whether the expressions being generated run in temporary output
    /// state (XSLT 3.0, section 25.2): inside the content of a variable
    /// or parameter, where `current-output-uri()` is empty.
    temporary: bool,
    /// The variables that hold `position()` and `last()` for the sort
    /// keys being generated by [`Gen::sorted`].
    sort_focus: Option<(Name, Name)>,
    /// Whether the sequence constructor being generated may deliver its
    /// nodes as they are, outside any node it makes: the content of a
    /// variable or parameter with `as`, of a function, or of a template
    /// with `as`. There `xsl:copy-of` copies its nodes itself; elsewhere
    /// the node constructor around it makes the copy.
    raw_result: bool,
    /// The mode `#current` names while generating a template body.
    current_mode: Option<usize>,
    /// The index of the rule being generated in its mode, for
    /// `xsl:next-match` and `xsl:apply-imports`.
    current_rule: Option<usize>,
    /// Whether the current template rule is absent here although a
    /// template is being generated (inside `xsl:for-each`).
    rule_absent: bool,
    /// The namespaces of the element being generated, for the QName
    /// arguments of `system-property` and its relatives.
    names: crate::xpath::NameContext,
    /// The `[xsl:]default-collation` in effect where expressions are
    /// generated, set with `names`.
    collation: Option<String>,
    /// The static base URI of the element being generated.
    base_uri: String,
    /// The static base URI the generated code runs with: the
    /// stylesheet's, or that of an enclosing `urdr:static-base-uri`
    /// pragma.
    running_base: String,
    /// Rule chains `m{mode}-r{k}` that `xsl:next-match` or
    /// `xsl:apply-imports` call: the mode, the first rule, and the rule
    /// the chain ends before (`None`: after the last).
    chains: Vec<(usize, usize, Option<usize>)>,
    /// Rules of templates with `mode="#all"`, added to every mode.
    all_modes: Vec<Rule>,
    /// Counter for fresh variable names.
    fresh: usize,
    /// `xsl:namespace-alias`, for each package
    /// ([`crate::compile::Settings::package`]): stylesheet URI, result
    /// URI, result prefix.
    aliases: HashMap<u32, Vec<Alias>>,
    /// The stylesheet functions an `xsl:evaluate` expression may call:
    /// those with public or final visibility, by name and arity.
    public_functions: Vec<(QName, usize)>,
    /// Namespaces of extension functions this processor does not have:
    /// any but the engine's and those of stylesheet functions. `None`
    /// when a used package may bring functions of its own.
    function_namespaces: Option<Vec<String>>,
    /// Whether the element being generated is in backwards- or
    /// forwards-compatible mode, where a call to an unknown extension
    /// function is an error only when evaluated.
    compat: bool,
    /// What the streaming executor needs, when generating for it.
    stream: Option<&'s StreamGen>,
}

/// Generates the module for a stylesheet.
///
/// # Errors
/// What the stylesheet uses that is not supported yet
/// (`urdr:NIMP0001`), and static errors found while generating.
pub fn generate(s: &Stylesheet, entry: &Entry) -> Result<Generated> {
    generate_with(s, entry, None)
}

/// [`generate`], for the streaming executor when `stream` is given (see
/// [`StreamGen`]).
///
/// # Errors
/// As [`generate`].
pub fn generate_with(
    s: &Stylesheet,
    entry: &Entry,
    stream: Option<&StreamGen>,
) -> Result<Generated> {
    let _parsed = ParsedTexts::open();
    let (document_sets, document_packages) = document_sets(s);
    let mut g = Gen {
        s,
        accumulators: Vec::new(),
        named: HashMap::new(),
        templates: Vec::new(),
        modes: Vec::new(),
        all_modes: Vec::new(),
        in_template: false,
        lift: uses_result_documents(s),
        keep_finished: uses_result_documents(s) && uses_try(s),
        package: 0,
        document_sets: document_sets.iter().copied().collect(),
        pending_lift: None,
        temporary: false,
        raw_result: false,
        sort_focus: None,
        current_mode: None,
        current_rule: None,
        rule_absent: false,
        keys: Vec::new(),
        attribute_sets: Vec::new(),
        iterations: Vec::new(),
        result_document_names: Vec::new(),
        places: Vec::new(),
        number_indexes: Vec::new(),
        nbefore_declared: false,
        reads_state: None,
        set_reads_state: None,
        in_attribute_set: false,
        names: crate::xpath::NameContext::default(),
        collation: None,
        base_uri: s.settings.base_uri.clone(),
        running_base: s.settings.base_uri.clone(),
        chains: Vec::new(),
        fresh: 0,
        aliases: namespace_aliases(s)?,
        public_functions: public_functions(s),
        function_namespaces: function_namespaces(s),
        compat: false,
        stream,
    };
    g.collect()?;
    for d in &s.declarations {
        if d.element.name == "accumulator" {
            let Some(n) = qname_of(&d.element, "name") else {
                continue;
            };
            let key = format!("Q{{{}}}{}", n.0, n.1);
            // Declarations come lowest precedence first: a later one
            // with the same name replaces an earlier one.
            g.accumulators.retain(|(k, _)| *k != key);
            g.accumulators.push((key, &d.element));
        }
    }
    let mut prolog = Vec::new();
    let mut params = Vec::new();
    // XSLT builds untyped result trees: copies lose their types unless a
    // `validation` attribute asks otherwise (XSLT 3.0, section 25.4.1).
    prolog.push(PrologDecl::Construction {
        preserve: false,
        span: sp(),
    });
    prolog.push(PrologDecl::ContextItem {
        ty: None,
        external: true,
        value: None,
        span: sp(),
    });
    prolog.push(PrologDecl::Variable {
        annotations: Vec::new(),
        name: gname(BASE_OUTPUT_VAR),
        ty: None,
        external: true,
        value: Some(empty()),
        span: sp(),
    });
    prolog.push(PrologDecl::Variable {
        annotations: Vec::new(),
        name: gname(ASSERTIONS_VAR),
        ty: None,
        external: true,
        value: Some(false_()),
        span: sp(),
    });
    // Decimal formats, each merged over its declarations: the highest
    // precedence wins for each property.
    type Declarations<'a> = Vec<(u32, &'a XslElement)>;
    let mut formats: Vec<(Option<QName>, Declarations)> = Vec::new();
    for d in s
        .declarations
        .iter()
        // A used package's decimal formats belong to that package alone:
        // they have hidden names, which only its own `format-number`
        // calls use (`package::unnamed_format`).
        .filter(|d| d.element.name == "decimal-format")
    {
        let n = qname_of(&d.element, "name");
        match formats.iter_mut().find(|(m, _)| *m == n) {
            Some((_, decls)) => decls.push((d.precedence, &d.element)),
            None => formats.push((n, vec![(d.precedence, &d.element)])),
        }
    }
    // A used package that declares no unnamed decimal format has the
    // default one, whatever the top-level package declares.
    let mut used: Vec<u32> = s.declarations.iter().map(|d| d.package).collect();
    used.sort_unstable();
    used.dedup();
    for k in used.into_iter().filter(|k| *k != 0) {
        let n = Some(crate::package::unnamed_format(k));
        if !formats.iter().any(|(m, _)| *m == n) {
            formats.push((n, Vec::new()));
        }
    }
    for (n, decls) in formats {
        let properties = [
            "decimal-separator",
            "grouping-separator",
            "infinity",
            "minus-sign",
            "NaN",
            "percent",
            "per-mille",
            "zero-digit",
            "digit",
            "pattern-separator",
            "exponent-separator",
        ]
        .iter()
        .filter_map(|p| {
            decls
                .iter()
                .filter_map(|(k, e)| match e.attr(p).map(|a| &a.value) {
                    // The value was trimmed: it was a space.
                    Some(Value::Text(t)) if t.is_empty() => Some((*k, " ".to_owned())),
                    Some(Value::Text(t)) => Some((*k, t.clone())),
                    _ => None,
                })
                .max_by_key(|(k, _)| *k)
                .map(|(_, t)| ((*p).to_owned(), t))
        })
        .collect();
        prolog.push(PrologDecl::DecimalFormat {
            name: n.map(|n| name(&n.0, &n.1)),
            properties,
            span: sp(),
        });
    }
    // Global variables and parameters, ordered so that each comes after
    // the ones it refers to. With `xsl:global-context-item use="absent"`
    // their focus is absent: the value is the body of a function item.
    let absent_focus = s.declarations.iter().any(|d| {
        d.package == 0
            && d.element.name == "global-context-item"
            && d.element.text("use").map(str::trim) == Some("absent")
    });
    // The global variables of a used package have no focus either: the
    // global context item is absent in a library package (section 5.3.3).
    let from_used: Vec<&XslElement> = s
        .declarations
        .iter()
        .filter(|d| d.package != 0)
        .map(|d| &d.element)
        .collect();
    for d in g.globals_in_order()? {
        let n = qname_of(d, "name").unwrap_or_default();
        let is_param = d.name == "param";
        // Its expressions use the namespaces and settings of its element.
        g.names = d.settings.names.clone();
        g.compat = d.settings.backwards_compatible() || d.settings.forwards_compatible();
        g.collation = d.settings.default_collation.clone();
        let mut value = g.variable_value(d)?;
        if absent_focus || from_used.iter().any(|e| std::ptr::eq(*e, d)) {
            value = ex(ExprKind::DynamicCall {
                base: Box::new(inline_fn(Vec::new(), value)),
                args: Vec::new(),
            });
        }
        let ty = type_attr(d);
        // A static variable keeps the value it was given when the
        // stylesheet was compiled, as a static parameter does: its
        // expression saw the static variables then in scope, and a
        // variable of higher import precedence that is not static may
        // have the same name as one of them now.
        let static_variable = !is_param
            && yes(d, "static")
            && s.statics.values.contains_key(&n)
            && !from_used.iter().any(|e| std::ptr::eq(*e, d));
        if static_variable {
            let external = gname(&param_var(params.len()));
            params.push((n.clone(), false));
            prolog.push(PrologDecl::Variable {
                annotations: Vec::new(),
                name: external.clone(),
                ty: None,
                external: true,
                value: Some(value),
                span: sp(),
            });
            prolog.push(PrologDecl::Variable {
                annotations: Vec::new(),
                name: name(&n.0, &n.1),
                ty: None,
                external: false,
                value: Some(g.placed_at(coerce(var(external), ty.as_ref(), "XTTE0570"), d.pos)),
                span: sp(),
            });
        } else if is_param {
            let required = yes(d, "required");
            // The value the host supplies is the external variable
            // `p{i}`, with the default as its value when the host
            // supplies none; the parameter is that value converted to its
            // type.
            let external = gname(&param_var(params.len()));
            params.push((n.clone(), required));
            let default = if required {
                None
            } else if implicitly_mandatory(d) {
                Some(missing_param(&n.1))
            } else {
                Some(value)
            };
            prolog.push(PrologDecl::Variable {
                annotations: Vec::new(),
                name: external.clone(),
                ty: None,
                external: true,
                value: default,
                span: sp(),
            });
            prolog.push(PrologDecl::Variable {
                annotations: Vec::new(),
                name: name(&n.0, &n.1),
                ty: None,
                external: false,
                value: Some(g.placed_at(coerce(var(external), ty.as_ref(), "XTTE0590"), d.pos)),
                span: sp(),
            });
        } else {
            prolog.push(PrologDecl::Variable {
                annotations: Vec::new(),
                name: name(&n.0, &n.1),
                ty: None,
                external: false,
                value: Some(g.placed_at(coerce(value, ty.as_ref(), "XTTE0570"), d.pos)),
                span: sp(),
            });
        }
    }
    // A function declared again with higher import precedence (later
    // here) replaces the earlier one.
    let mut functions: Vec<(Option<QName>, usize, &XslElement)> = Vec::new();
    for d in &s.declarations {
        if d.element.name == "function" {
            let key = (
                qname_of(&d.element, "name"),
                children(&d.element, "param").count(),
            );
            functions.retain(|(n, a, _)| (n, a) != (&key.0, &key.1));
            functions.push((key.0, key.1, &d.element));
        }
    }
    if let Entry::Function(n, arity) = entry {
        let public = match s.visibility(ComponentKind::Function, n, *arity) {
            Some(v) => v.is_exposed(),
            None => functions.iter().any(|(fname, a, f)| {
                fname.as_ref() == Some(n)
                    && a == arity
                    && matches!(
                        f.text("visibility").map(str::trim),
                        Some("public" | "final")
                    )
            }),
        };
        if !public {
            return Err(err(
                "XTDE0041",
                format!(
                    "there is no public stylesheet function Q{{{}}}{}#{arity}",
                    n.0, n.1
                ),
            ));
        }
    }
    for (_, _, f) in functions {
        prolog.push(g.function(f)?);
    }
    for i in 0..g.keys.len() {
        prolog.extend(g.key_function(i)?);
    }
    for i in 0..g.accumulators.len() {
        prolog.extend(g.accumulator_functions(i)?);
    }
    // Also without accumulators, so a call names none (XTDE3340).
    prolog.push(g.accumulator_dispatcher()?);
    for i in 0..g.attribute_sets.len() {
        prolog.push(g.attribute_set_function(i)?);
    }
    for i in 0..g.templates.len() {
        if qname_of(g.templates[i], "name").is_some() {
            prolog.push(g.template_function(i, None)?);
        }
    }
    for m in 0..g.modes.len() {
        // One function per rule: the alternatives of a union pattern are
        // separate rules, and each has its own next rule.
        for k in 0..g.modes[m].1.rules.len() {
            let t = g.modes[m].1.rules[k].template;
            prolog.push(g.template_function(t, Some((m, k)))?);
        }
    }
    for i in 0..g.modes.len() {
        prolog.extend(g.mode_functions(i));
    }
    prolog.push(PrologDecl::Variable {
        annotations: Vec::new(),
        name: gname("select"),
        ty: None,
        external: true,
        value: Some(empty()),
        span: sp(),
    });
    if stream.is_some() {
        prolog.push(PrologDecl::Variable {
            annotations: Vec::new(),
            name: gname("spine"),
            ty: None,
            external: true,
            value: Some(empty()),
            span: sp(),
        });
    }
    // The parameters `template-params` and `tunnel-params` give the
    // initial template or mode.
    for v in ["entry-params", "entry-tunnel"] {
        prolog.push(PrologDecl::Variable {
            annotations: Vec::new(),
            name: gname(v),
            ty: None,
            external: true,
            value: Some(map_of(Vec::new())),
            span: sp(),
        });
    }
    if let Entry::Function(_, arity) = entry {
        for i in 1..=*arity {
            prolog.push(PrologDecl::Variable {
                annotations: Vec::new(),
                name: gname(&format!("arg{i}")),
                ty: None,
                external: true,
                value: None,
                span: sp(),
            });
        }
    }
    let body = match entry {
        Entry::Function(n, arity) => call(
            &n.0,
            &n.1,
            (1..=*arity).map(|i| gvar(&format!("arg{i}"))).collect(),
        ),
        Entry::Mode(m) => {
            let default = s
                .settings
                .default_mode
                .as_ref()
                .map(|n| (n.uri.clone(), n.local.clone()));
            // `None` is the default mode; `xsl:unnamed` the unnamed mode.
            let m = match m {
                None => default.clone(),
                Some((uri, local)) if uri == crate::names::XSLT_NS && local == "unnamed" => None,
                Some(n) => Some(n.clone()),
            };
            // The default mode can always start a transformation;
            // another must be public (section 2.3.3).
            if let Some(name) = m.as_ref().filter(|_| m != default) {
                let private = match s.visibility(ComponentKind::Mode, name, 0) {
                    Some(v) => !v.is_exposed(),
                    None => s.is_package,
                };
                if private {
                    return Err(err(
                        "XTDE0045",
                        format!("the mode Q{{{}}}{} is not public", name.0, name.1),
                    ));
                }
            }
            let i = g
                .modes
                .iter()
                .position(|(n, _)| *n == m)
                .ok_or_else(|| err("XTDE0045", "the initial mode is not declared"))?;
            call(
                GEN_NS,
                &format!("m{i}"),
                vec![
                    g.initial_selection(i),
                    gvar("entry-params"),
                    gvar("entry-tunnel"),
                ],
            )
        }
        Entry::Template(n) => {
            if s.visibility(ComponentKind::Template, n, 0)
                .is_some_and(|v| !v.is_exposed())
            {
                return Err(err(
                    "XTDE0040",
                    format!("the template Q{{{}}}{} is not public", n.0, n.1),
                ));
            }
            let i = *g.named.get(n).ok_or_else(|| {
                err(
                    "XTDE0040",
                    format!("there is no template named Q{{{}}}{}", n.0, n.1),
                )
            })?;
            call(
                GEN_NS,
                &format!("t{i}"),
                vec![
                    try_(ex(ExprKind::ContextItem), empty()),
                    integer(1),
                    integer(1),
                    gvar("entry-params"),
                    gvar("entry-tunnel"),
                ],
            )
        }
    };
    // The streaming executor names the mode of each node it streams in
    // `$gen:stream-mode`; without it, the entry's mode.
    let body = match (stream, entry) {
        (Some(_), Entry::Mode(_)) => {
            prolog.push(PrologDecl::Variable {
                annotations: Vec::new(),
                name: gname("stream-mode"),
                ty: None,
                external: true,
                value: Some(empty()),
                span: sp(),
            });
            (0..g.modes.len()).rev().fold(body, |otherwise, i| {
                if_(
                    binary(BinaryOp::GenEq, gvar("stream-mode"), integer(i)),
                    call(
                        GEN_NS,
                        &format!("m{i}"),
                        vec![
                            g.initial_selection(i),
                            gvar("entry-params"),
                            gvar("entry-tunnel"),
                        ],
                    ),
                    otherwise,
                )
            })
        }
        _ => body,
    };
    let body = match global_context_item(s)? {
        Some(check) => seq(vec![check, body]),
        None => body,
    };
    // The result documents the run finished, after everything else: a
    // caught error may have dropped some from the result itself.
    let body = if g.keep_finished {
        let finished = call(
            urdr_xq_functions::URDR_NAMESPACE,
            "result-documents",
            vec![],
        );
        seq(vec![body, map_of(vec![(FINISHED_KEY.into(), finished)])])
    } else {
        body
    };
    // `current-group()` and `current-grouping-key()` still here are
    // outside any group: `xsl:for-each-group` bound its own.
    let mut body = body;
    unbound_group_functions(&mut body);
    bind_regex_group(&mut body, None);
    prolog.extend(std::mem::take(&mut g.number_indexes));
    for d in &mut prolog {
        match d {
            PrologDecl::Function {
                body: Some(v),
                params,
                ..
            } if params.iter().any(|p| p.name == gname("tunnel")) => {
                // A template: the captured substrings of its caller.
                unbound_group_functions(v);
                bind_regex_group(v, Some(&format!("$Q{{{GEN_NS}}}tunnel('{REGEX_KEY}')")));
            }
            PrologDecl::Variable { value: Some(v), .. }
            | PrologDecl::Function { body: Some(v), .. } => {
                unbound_group_functions(v);
                bind_regex_group(v, None);
            }
            _ => {}
        }
    }
    Ok(Generated {
        module: Module {
            version: None,
            module_decl: None,
            prolog,
            body: Some(body),
            span: sp(),
        },
        params,
        result_document_names: g.result_document_names,
        document_packages,
        places: g.places,
        mode_names: g.modes.iter().map(|(n, _)| n.clone()).collect(),
        mode_on_no_match: g.modes.iter().map(|(_, m)| m.on_no_match.clone()).collect(),
    })
}

/// Whether a declaration is an abstract component that nothing
/// overrides: invoking it is an error (section 3.5.3.3).
fn is_abstract(e: &XslElement) -> bool {
    e.text("visibility").map(str::trim) == Some("abstract")
}

/// `XTDE3052` for invoking the abstract component `e`.
fn abstract_call(e: &XslElement) -> Expr {
    let n = e.text("name").unwrap_or_default();
    error_call(
        "XTDE3052",
        &format!("{n} is abstract and no package overrides it"),
    )
}

/// Default priority of one alternative of a pattern (section 6.5).
fn default_priority(p: &Expr) -> f64 {
    match &p.kind {
        ExprKind::Path { root, steps } => {
            if *root != PathRoot::Relative || steps.len() != 1 {
                return if steps.is_empty() { -0.5 } else { 0.5 };
            }
            match &steps[0].kind {
                StepKind::Axis {
                    axis,
                    test,
                    predicates,
                } if predicates.is_empty()
                    // One step on a forward axis; `document-node(...)`
                    // alone is compiled to a step on the self axis.
                    && matches!(
                        axis,
                        urdr_xq_syntax::ast::Axis::Child
                            | urdr_xq_syntax::ast::Axis::Attribute
                            | urdr_xq_syntax::ast::Axis::SelfAxis
                            | urdr_xq_syntax::ast::Axis::Descendant
                            | urdr_xq_syntax::ast::Axis::DescendantOrSelf
                            | urdr_xq_syntax::ast::Axis::FollowingSibling
                            | urdr_xq_syntax::ast::Axis::Following
                            | urdr_xq_syntax::ast::Axis::Namespace
                    ) =>
                {
                    match test {
                        NodeTest::Name(NameTest::Name(_)) => 0.0,
                        NodeTest::Name(
                            NameTest::Prefix(_) | NameTest::Local(_) | NameTest::Uri(_),
                        ) => -0.25,
                        NodeTest::Name(NameTest::Any) => -0.5,
                        NodeTest::Kind(k) => kind_priority(k),
                    }
                }
                _ => 0.5,
            }
        }
        ExprKind::ContextItem => -1.0,
        // A predicate pattern, `.[p]` or `.[p][q]` (section 6.6).
        ExprKind::Filter { .. } if filter_on_context(p) => 1.0,
        _ => 0.5,
    }
}

/// The default priority of a pattern that is one kind test (section
/// 6.6.2): `0.25` for a test that names both a node and its type, or a
/// schema declaration; `0` for one that names either; `-0.5` otherwise.
fn kind_priority(k: &KindTest) -> f64 {
    match k {
        KindTest::Element { name, ty } => match (name, ty) {
            (Some(NameTest::Name(_)), Some(_)) => 0.25,
            (Some(NameTest::Name(_)), None) | (_, Some(_)) => 0.0,
            _ => -0.5,
        },
        KindTest::Attribute { name, ty } => match (name, ty) {
            (Some(NameTest::Name(_)), Some(_)) => 0.25,
            (Some(NameTest::Name(_)), None) | (_, Some(_)) => 0.0,
            _ => -0.5,
        },
        KindTest::SchemaElement(_) | KindTest::SchemaAttribute(_) => 0.25,
        KindTest::Pi(Some(_)) => 0.0,
        // That of the element test inside (`-0.5` for `element(*)`).
        KindTest::Document(Some(inner)) => kind_priority(inner),
        _ => -0.5,
    }
}

/// The paths of path pattern `p` with each step that is a union of
/// relative paths, `(a|b)`, replaced by each of its operands; `None` if it
/// has no such step.
fn distribute_unions(p: &Expr) -> Option<Vec<Expr>> {
    let ExprKind::Path { root, steps } = &p.kind else {
        return None;
    };
    let i = steps.iter().position(|s| match &s.kind {
        StepKind::Expr(e) => {
            let (e, _) = peel_filters(e);
            matches!(
                e.kind,
                ExprKind::Binary {
                    op: BinaryOp::Union,
                    ..
                }
            ) && alternatives(e).iter().all(|a| {
                matches!(&a.kind, ExprKind::Path { root: PathRoot::Relative, steps }
                        if matches!(steps.last(), Some(Step { kind: StepKind::Axis { .. }, .. })))
            })
        }
        StepKind::Axis { .. } => false,
    })?;
    let StepKind::Expr(e) = &steps[i].kind else {
        return None;
    };
    // `(a|b)[p]`, with no predicate that depends on position, is
    // `a[p] | b[p]`: the predicates move to each alternative's last step.
    let (e, predicates) = peel_filters(e);
    if !predicates.iter().all(non_positional) {
        return None;
    }
    let mut out = Vec::new();
    for a in alternatives(e) {
        let ExprKind::Path {
            steps: mut inner, ..
        } = a.kind
        else {
            return None;
        };
        if let Some(Step {
            kind: StepKind::Axis {
                predicates: own, ..
            },
            ..
        }) = inner.last_mut()
        {
            own.extend(predicates.iter().cloned());
        }
        let mut spliced = steps[..i].to_vec();
        for (k, mut st) in inner.into_iter().enumerate() {
            if k == 0 {
                st.descendants = steps[i].descendants;
            }
            spliced.push(st);
        }
        spliced.extend_from_slice(&steps[i + 1..]);
        out.push(Expr::new(
            ExprKind::Path {
                root: *root,
                steps: spliced,
            },
            p.span,
        ));
    }
    Some(out)
}

/// A namespace alias: stylesheet URI, result URI and result prefix
/// (`None` for `#default`).
type Alias = (String, String, Option<String>);

/// The namespace aliases of a stylesheet (section 11.1.4), which are
/// local to a package (section 3.5.5): those of each package, by
/// [`crate::compile::Declaration::package`]. Of several aliases for one
/// URI in a package the highest precedence wins; two at that precedence
/// that differ are `XTSE0810`.
fn namespace_aliases(s: &Stylesheet) -> Result<HashMap<u32, Vec<Alias>>> {
    let mut packages: Vec<u32> = s
        .declarations
        .iter()
        .filter(|d| d.element.name == "namespace-alias")
        .map(|d| d.package)
        .collect();
    packages.sort_unstable();
    packages.dedup();
    packages
        .into_iter()
        .map(|k| Ok((k, package_aliases(s, k)?)))
        .collect()
}

/// The namespace aliases the package of use `package` declares.
fn package_aliases(s: &Stylesheet, package: u32) -> Result<Vec<Alias>> {
    let mut found: Vec<(u32, String, String, Option<String>)> = Vec::new();
    for d in s
        .declarations
        .iter()
        .filter(|d| d.element.name == "namespace-alias" && d.package == package)
    {
        let e = &d.element;
        let names = &e.settings.names;
        let resolve = |attr: &str| -> Result<(String, Option<String>)> {
            let p = e.text(attr).unwrap_or_default().trim().to_owned();
            if p == "#default" {
                let uri = names
                    .namespaces
                    .iter()
                    .rev()
                    .find(|(q, _)| q.is_empty())
                    .map(|(_, u)| u.clone())
                    .unwrap_or_default();
                return Ok((uri, None));
            }
            match names.lookup(&p) {
                Some(u) => Ok((u.to_owned(), Some(p))),
                None => Err(XsltError::new(
                    "XTSE0812",
                    format!("the prefix '{p}' of xsl:namespace-alias is not declared"),
                )),
            }
        };
        let (from, _) = resolve("stylesheet-prefix")?;
        let (to, prefix) = resolve("result-prefix")?;
        match found.iter_mut().find(|(_, f, _, _)| *f == from) {
            Some(a) if a.0 == d.precedence && (a.2 != to || a.3 != prefix) => {
                return Err(XsltError::new(
                    "XTSE0810",
                    format!("two xsl:namespace-alias declarations for '{from}' conflict"),
                ));
            }
            Some(a) if a.0 <= d.precedence => *a = (d.precedence, from, to, prefix),
            Some(_) => {}
            None => found.push((d.precedence, from, to, prefix)),
        }
    }
    Ok(found.into_iter().map(|(_, f, t, p)| (f, t, p)).collect())
}

/// The URI of the codepoint collation.
/// The map key an `xsl:key` index files the context value under: see
/// [`Gen::key_function`].
const KEY_BUCKET: &str = "(if (. instance of xs:numeric) then xs:double(.) else if (. instance of xs:string or . instance of xs:untypedAtomic or . instance of xs:anyURI) then string(.) else 'Q{urn:urdr:xslt}other')";

/// Whether the value `$b` a key is asked for compares as a string: then
/// the nodes filed under that string in the index ([`KEY_BUCKET`]) are
/// exactly the nodes with an equal key value, since a string, an untyped
/// value and a URI equal each other when their characters do and equal
/// nothing else. (The one string the index files other types under is
/// left out.)
const KEY_EXACT: &str = "($Q{urn:urdr:xslt}b instance of xs:string or $Q{urn:urdr:xslt}b instance of xs:untypedAtomic or $Q{urn:urdr:xslt}b instance of xs:anyURI) and string($Q{urn:urdr:xslt}b) ne 'Q{urn:urdr:xslt}other'";

/// Up to how many element names a key's patterns may name for its index
/// to be built from one reading of the tree for each name. With more
/// names the tree is read once and each element is tested against all of
/// them.
const KEY_NAME_WALKS: usize = 8;

const CODEPOINT_COLLATION: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";

/// Gives the functions in `e` that compare strings and are called
/// without a collation the element's `[xsl:]default-collation`, and
/// `fn:default-collation()` its URI. [`Gen::with_collation`] sets it for
/// the rest of the expression (comparison operators included).
fn default_collation(e: &mut Expr, collation: &str) {
    if collation == CODEPOINT_COLLATION {
        return;
    }
    let _ = walk_exprs(e, &mut |x| {
        let ExprKind::FunctionCall { name, args } = &mut x.kind else {
            return Ok(());
        };
        if name.uri.as_deref() != Some(FN_NS) {
            return Ok(());
        }
        let arity = match name.local.as_str() {
            "default-collation" => {
                if args.is_empty() {
                    *x = string(collation);
                }
                return Ok(());
            }
            "distinct-values" | "max" | "min" | "sort" | "collation-key" => 1,
            "compare" | "contains" | "starts-with" | "ends-with" | "substring-before"
            | "substring-after" | "index-of" | "deep-equal" | "contains-token" => 2,
            _ => return Ok(()),
        };
        if args.len() == arity {
            args.push(Argument::Expr(string(collation)));
        }
        Ok(())
    });
}

/// The text giving the place of node `node` in the index `index` of an
/// `xsl:number` (`Gen::number_list`): looked up by its `generate-id`, or
/// for a node the count pattern does not match, how many counted nodes
/// come before it.
fn place_in(index: &str, node: &str) -> String {
    let (ix, p) = (format!("$Q{{{GEN_NS}}}nix"), format!("$Q{{{GEN_NS}}}npl"));
    format!(
        "(let {ix} := {index} let {p} := {ix}[1](generate-id({node})) \
         return if (exists({p})) then {p} \
         else Q{{{GEN_NS}}}nbefore({ix}[2], {node}, 1, Q{{http://www.w3.org/2005/xpath-functions/array}}size({ix}[2])))"
    )
}

/// The kind and name of node `v` (an expression's text) that is not an
/// element, as `xsl:number` files such nodes for its default count.
fn number_key(v: &str) -> String {
    format!(
        "((if ({v} instance of text()) then 't' else if ({v} instance of comment()) then 'c' \
           else if ({v} instance of processing-instruction()) then 'p' else 'd') \
           || '|' || local-name({v}))"
    )
}

/// Where the index `function` of an `xsl:number` with the default count
/// (`Gen::default_count_index`) lists the nodes around node `v`: its
/// tree's root on the `descendant-or-self` axis, its parent on `child`.
fn number_origin(axis: &str, v: &str) -> String {
    if axis == "child" {
        format!("{v}/..")
    } else {
        format!("root({v})")
    }
}

/// The text giving the nodes of the same kind and name as node `v` in
/// the index `function`, an array in document order.
fn number_class(function: &str, axis: &str, v: &str) -> String {
    format!(
        "(if ({v} instance of element()) then Q{{{GEN_NS}}}{function}e({from})(node-name({v})) \
          else Q{{{GEN_NS}}}{function}o({from})({key}))",
        from = number_origin(axis, v),
        key = number_key(v)
    )
}

/// The text giving the place of node `v` among the nodes of its kind and
/// name in the index `function`.
fn class_place(function: &str, axis: &str, v: &str) -> String {
    format!(
        "Q{{{GEN_NS}}}{function}p({class}(1))(generate-id({v}))",
        class = number_class(function, axis, v)
    )
}

/// How many rules of a chain must each name one element before the chain
/// dispatches on the node's name ([`Gen::name_dispatch`]).
const NAME_DISPATCH_MIN: usize = 8;

/// How many element names the rules of a `shallow-copy` mode may name
/// for its built-in rule to look for them inside an element before it
/// copies the element whole ([`Gen::no_rule_inside`]).
const COPIED_WHOLE_NAMES: usize = 4;

/// `"uri|local"` when pattern `p` can only match elements of that name:
/// its last step is `child::` with a name test (with any predicates).
fn element_key(p: &Expr) -> Option<String> {
    element_name(p).map(|(uri, local)| format!("{uri}|{local}"))
}

/// The namespace URI and local name of the elements pattern `p` can
/// only match, as for [`element_key`].
fn element_name(p: &Expr) -> Option<(String, String)> {
    let ExprKind::Path { steps, .. } = &p.kind else {
        return None;
    };
    match &steps.last()?.kind {
        StepKind::Axis {
            axis: urdr_xq_syntax::ast::Axis::Child,
            test: NodeTest::Name(NameTest::Name(n)),
            ..
        } => n.uri.as_ref().map(|u| (u.to_string(), n.local.to_string())),
        _ => None,
    }
}

/// The namespace URI and local name of the attributes pattern `p` can
/// only match: its last step is on the attribute axis and names them.
fn attribute_name(p: &Expr) -> Option<(String, String)> {
    let ExprKind::Path { steps, .. } = &p.kind else {
        return None;
    };
    match &steps.last()?.kind {
        StepKind::Axis {
            axis: urdr_xq_syntax::ast::Axis::Attribute,
            test: NodeTest::Name(NameTest::Name(n)),
            ..
        } => Some((
            n.uri.as_deref().unwrap_or("").to_owned(),
            n.local.to_string(),
        )),
        _ => None,
    }
}

/// Whether pattern `p` can match a text node. `false` only where its last
/// step plainly cannot: a name test, a kind test for another kind of
/// node, the attribute or namespace axis, or `/` alone. `true` when in
/// doubt (a predicate pattern, a variable, a call).
fn may_match_text(p: &Expr) -> bool {
    use urdr_xq_syntax::ast::Axis;
    match &p.kind {
        ExprKind::Binary {
            op: BinaryOp::Union,
            lhs,
            rhs,
        } => may_match_text(lhs) || may_match_text(rhs),
        ExprKind::Path { root, steps } => match steps.last().map(|s| &s.kind) {
            None => *root != PathRoot::Root,
            Some(StepKind::Axis { axis, test, .. }) => match test {
                NodeTest::Name(_) => false,
                NodeTest::Kind(KindTest::Text | KindTest::AnyKind) => {
                    !matches!(axis, Axis::Attribute | Axis::Namespace)
                }
                NodeTest::Kind(
                    KindTest::Document(_)
                    | KindTest::Element { .. }
                    | KindTest::Attribute { .. }
                    | KindTest::SchemaElement(_)
                    | KindTest::SchemaAttribute(_)
                    | KindTest::Pi(_)
                    | KindTest::Comment
                    | KindTest::NamespaceNode,
                ) => false,
            },
            Some(StepKind::Expr(_)) => true,
        },
        _ => true,
    }
}

/// `e[p1][p2]...`: the expression under the filters, and the predicates
/// in order.
fn peel_filters(e: &Expr) -> (&Expr, Vec<Expr>) {
    match &e.kind {
        ExprKind::Filter { base, predicate } => {
            let (inner, mut predicates) = peel_filters(base);
            predicates.push((**predicate).clone());
            (inner, predicates)
        }
        _ => (e, Vec::new()),
    }
}

/// The alternatives of a pattern: the operands of top-level unions.
fn alternatives(p: &Expr) -> Vec<Expr> {
    match &p.kind {
        ExprKind::Binary {
            op: BinaryOp::Union,
            lhs,
            rhs,
        } => {
            let mut v = alternatives(lhs);
            v.extend(alternatives(rhs));
            v
        }
        _ => vec![p.clone()],
    }
}

impl<'s> Gen<'s> {
    fn fresh(&mut self, base: &str) -> Name {
        self.fresh += 1;
        gname(&format!("{base}{}", self.fresh))
    }

    fn mode_index(&mut self, m: Option<QName>) -> usize {
        if let Some(i) = self.modes.iter().position(|(n, _)| *n == m) {
            return i;
        }
        self.modes.push((m, Mode::default()));
        self.modes.len() - 1
    }

    /// Finds templates, named templates and modes.
    fn collect(&mut self) -> Result<()> {
        self.collect_declarations()?;
        // `key()` and the other XSLT functions in match patterns.
        for m in 0..self.modes.len() {
            for r in 0..self.modes[m].1.rules.len() {
                let t = self.templates[self.modes[m].1.rules[r].template];
                self.names = t.settings.names.clone();
                self.package = t.settings.package;
                self.compat = t.settings.backwards_compatible() || t.settings.forwards_compatible();
                self.collation = t.settings.default_collation.clone();
                self.base_uri.clone_from(&t.settings.base_uri);
                let mut p = self.modes[m].1.rules[r].pattern.clone();
                xslt_function_refs(&mut p);
                let _ = crate::static_eval::substitute_xslt_functions(
                    &mut p,
                    &self.names,
                    false,
                    self.s.schema.as_deref(),
                );
                dynamic_xslt_functions(&mut p, &self.names, self.s.schema.as_deref());
                xslt_functions(&mut p, &self.base_uri);
                if let (true, Some(ns)) = (self.compat, &self.function_namespaces) {
                    unknown_extension_functions(&mut p, ns);
                }
                self.bind_keys(&mut p);
                self.modes[m].1.rules[r].pattern = p;
            }
        }
        Ok(())
    }

    fn collect_declarations(&mut self) -> Result<()> {
        // The default mode always exists.
        let default = self
            .s
            .settings
            .default_mode
            .as_ref()
            .map(|n| (n.uri.clone(), n.local.clone()));
        self.mode_index(None);
        self.mode_index(default);
        for (k, d) in self.s.declarations.iter().enumerate() {
            let e = &d.element;
            match e.name {
                "attribute-set" => {
                    let n = qname_of(e, "name").unwrap_or_default();
                    match self.attribute_sets.iter_mut().find(|(k, _)| *k == n) {
                        Some((_, decls)) => decls.push(e),
                        None => self.attribute_sets.push((n, vec![e])),
                    }
                }
                "key" => {
                    let n = qname_of(e, "name").unwrap_or_default();
                    match self.keys.iter_mut().find(|(k, _)| *k == n) {
                        Some((_, decls)) => decls.push(e),
                        None => self.keys.push((n, vec![e])),
                    }
                }
                "mode" => {
                    let i = self.mode_index(qname_of(e, "name"));
                    if e.attr("use-accumulators").is_some() || self.modes[i].1.declaration.is_none()
                    {
                        self.modes[i].1.declaration = Some(k);
                    }
                    if let Some(v) = e.text("on-no-match") {
                        self.modes[i].1.on_no_match = v.to_owned();
                    }
                    if let Some(v) = e.text("on-multiple-match") {
                        self.modes[i].1.fail_on_multiple = v.trim() == "fail";
                    }
                    let yes = |a: &str| {
                        e.text(a)
                            .is_some_and(|v| matches!(v.trim(), "yes" | "true" | "1"))
                    };
                    if e.attr("warning-on-multiple-match").is_some() {
                        self.modes[i].1.warn_on_multiple = yes("warning-on-multiple-match");
                    }
                    if e.attr("warning-on-no-match").is_some() {
                        self.modes[i].1.warn_on_no_match = yes("warning-on-no-match");
                    }
                    if let Some(v) = e.text("typed") {
                        self.modes[i].1.typed = match v.trim() {
                            "yes" | "true" | "1" | "strict" | "lax" => Some(true),
                            "no" | "false" | "0" => Some(false),
                            _ => None,
                        };
                        self.modes[i].1.implicit_schema_elements = match v.trim() {
                            "strict" => Some(true),
                            "lax" => Some(false),
                            _ => None,
                        };
                    }
                }
                "template" => {
                    let index = self.templates.len();
                    self.templates.push(e);
                    if let Some(n) = qname_of(e, "name") {
                        // Declarations come lowest precedence first.
                        self.named.insert(n, index);
                    }
                    let Some(Value::Pattern(pattern)) = e.attr("match").map(|a| &a.value) else {
                        continue;
                    };
                    let explicit = match e.text("priority") {
                        Some(p) => Some(p.parse::<f64>().map_err(|_| {
                            err("XTSE0530", format!("priority '{p}' is not a number"))
                        })?),
                        None => None,
                    };
                    let default_mode = e
                        .settings
                        .default_mode
                        .as_ref()
                        .map(|n| (n.uri.clone(), n.local.clone()));
                    let modes: Vec<Option<Option<QName>>> = match e.text("mode") {
                        None => vec![Some(default_mode)],
                        Some(list) => list
                            .split_whitespace()
                            .map(|t| match t {
                                "#all" => None,
                                "#default" => Some(default_mode.clone()),
                                "#unnamed" => Some(None),
                                _ => Some(
                                    resolve_qname(t, &e.settings.names, None)
                                        .ok()
                                        .map(|n| (n.uri, n.local)),
                                ),
                            })
                            .collect(),
                    };
                    let alts = if explicit.is_some() {
                        vec![pattern.clone()]
                    } else {
                        alternatives(pattern)
                    };
                    for m in modes {
                        let targets: Vec<usize> = match m {
                            Some(m) => vec![self.mode_index(m)],
                            // `#all`: every mode, filled in below.
                            None => vec![usize::MAX],
                        };
                        for t in targets {
                            for a in &alts {
                                let rule = Rule {
                                    pattern: a.clone(),
                                    template: index,
                                    priority: explicit.unwrap_or_else(|| default_priority(a)),
                                    precedence: d.precedence,
                                    imports_from: d.imports_from,
                                    order: index,
                                };
                                if t == usize::MAX {
                                    self.all_modes.push(rule);
                                } else {
                                    self.modes[t].1.rules.push(rule);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let all = std::mem::take(&mut self.all_modes);
        if !all.is_empty() {
            // `mode="#all"` also reaches the modes only `xsl:apply-templates`
            // names (section 6.6.1).
            fn applied(instrs: &[Instr], out: &mut Vec<QName>) {
                for i in instrs {
                    match i {
                        Instr::Xsl(x) => {
                            if x.name == "apply-templates"
                                && let Some(m) = x.text("mode")
                                && !m.trim().starts_with('#')
                                && let Ok(n) = resolve_qname(m.trim(), &x.settings.names, None)
                            {
                                out.push((n.uri, n.local));
                            }
                            applied(&x.children, out);
                        }
                        Instr::Literal(l) => applied(&l.children, out),
                        _ => {}
                    }
                }
            }
            let mut names = Vec::new();
            for d in &self.s.declarations {
                applied(&d.element.children, &mut names);
            }
            for n in names {
                self.mode_index(Some(n));
            }
        }
        let schema = self.s.schema.as_deref();
        for (_, m) in &mut self.modes {
            m.rules.extend(all.iter().map(|r| Rule {
                pattern: r.pattern.clone(),
                ..*r
            }));
            if let Some(strict) = m.implicit_schema_elements {
                for r in &mut m.rules {
                    implicit_schema_elements(&mut r.pattern, schema, strict)?;
                }
            }
            // Best first: higher precedence, then higher priority, then
            // later in the stylesheet.
            m.rules.sort_by(|a, b| {
                b.precedence
                    .cmp(&a.precedence)
                    .then(b.priority.total_cmp(&a.priority))
                    .then(b.order.cmp(&a.order))
            });
        }
        Ok(())
    }
}

/// Calls `f` on the name of every variable reference in `e`.
fn var_refs(e: &Expr, f: &mut dyn FnMut(&Name)) {
    let mut e = e.clone();
    let _ = walk_exprs(&mut e, &mut |x| {
        if let ExprKind::VarRef(n) = &x.kind {
            f(n);
        }
        Ok(())
    });
}

/// Calls `f` on the name of every variable reference in `e` that `e`
/// does not bind itself: `for`, `let`, `some`, `every` and the parameters
/// of an inline function bind a name for the part of `e` they govern
/// (XPath 3.1, section 2.1.1, in-scope variables). `bound` holds the names
/// bound around `e`, as (namespace URI, local name).
fn free_var_refs(e: &Expr, bound: &mut Vec<QName>, f: &mut dyn FnMut(&Name)) {
    fn key(n: &Name) -> QName {
        (n.uri.clone().unwrap_or_default(), n.local.clone())
    }
    fn go(e: &mut Expr, bound: &mut Vec<QName>, f: &mut dyn FnMut(&Name)) {
        let mark = bound.len();
        match &mut e.kind {
            ExprKind::VarRef(n) => {
                if !bound.contains(&key(n)) {
                    f(n);
                }
            }
            ExprKind::Flwor { clauses, ret } => {
                // An XPath expression has `for` and `let` only. Each
                // binding is in scope after its own expression.
                for c in clauses {
                    match c {
                        Clause::For(bindings) => {
                            for b in bindings {
                                go(&mut b.expr, bound, f);
                                bound.push(key(&b.var));
                                bound.extend(b.position.as_ref().map(key));
                            }
                        }
                        Clause::Let(bindings) => {
                            for b in bindings {
                                go(&mut b.expr, bound, f);
                                bound.push(key(&b.var));
                            }
                        }
                        _ => {}
                    }
                }
                go(ret, bound, f);
            }
            ExprKind::Quantified {
                bindings,
                satisfies,
                ..
            } => {
                for (name, _, expr) in bindings {
                    go(expr, bound, f);
                    bound.push(key(name));
                }
                go(satisfies, bound, f);
            }
            ExprKind::InlineFunction { params, body, .. } => {
                bound.extend(params.iter().map(|p| key(&p.name)));
                if let Some(body) = body {
                    go(body, bound, f);
                }
            }
            _ => for_each_operand(e, &mut |x| go(x, bound, f)),
        }
        bound.truncate(mark);
    }
    go(&mut e.clone(), bound, f);
}

/// Calls `f` on the name of every variable reference in the attributes
/// and content of `e` that is not bound inside `e`: by the expression it
/// stands in ([`free_var_refs`]) or by an `xsl:variable` or `xsl:param`
/// before it in the same sequence constructor or one around it (XSLT 3.0,
/// section 9.9). The error variables of an `xsl:catch` are in a reserved
/// namespace, where no global variable can be (`XTSE0080`), so they need
/// no rule here.
fn element_free_refs(e: &XslElement, bound: &mut Vec<QName>, f: &mut dyn FnMut(&Name)) {
    for a in &e.attrs {
        match &a.value {
            Value::Expr(x) | Value::Pattern(x) => free_var_refs(x, bound, f),
            Value::Avt(parts) => parts_free_refs(parts, bound, f),
            _ => {}
        }
    }
    instrs_free_refs(&e.children, bound, f);
}

fn parts_free_refs(parts: &[AvtPart], bound: &mut Vec<QName>, f: &mut dyn FnMut(&Name)) {
    for p in parts {
        if let AvtPart::Expr(x) = p {
            free_var_refs(x, bound, f);
        }
    }
}

fn instrs_free_refs(instrs: &[Instr], bound: &mut Vec<QName>, f: &mut dyn FnMut(&Name)) {
    let mark = bound.len();
    for i in instrs {
        match i {
            Instr::Xsl(x) => {
                element_free_refs(x, bound, f);
                // A local variable or parameter is in scope for what
                // follows it, not in its own declaration.
                if matches!(x.name, "variable" | "param")
                    && let Some(n) = qname_of(x, "name")
                {
                    bound.push(n);
                }
            }
            Instr::Literal(l) => {
                for (_, parts, _) in &l.attrs {
                    parts_free_refs(parts, bound, f);
                }
                instrs_free_refs(&l.children, bound, f);
            }
            Instr::Unknown(u) => instrs_free_refs(&u.fallbacks, bound, f),
            Instr::TextTemplate(parts, _) => parts_free_refs(parts, bound, f),
            Instr::Text(..) => {}
        }
    }
    bound.truncate(mark);
}

fn is_fn(n: &Name, local: &str) -> bool {
    n.local == local && n.uri.as_deref().is_none_or(|u| u == FN_NS)
}

/// Whether `e`, an expression as the stylesheet has it, gives exactly one
/// atomic value whatever it is evaluated on: a literal, `||`, `and`, `or`,
/// a general comparison, or a call of a standard function whose result is
/// declared so (`fn:string`, `fn:lower-case`, `fn:count` and the like).
/// `false` where that is not plain from the expression alone.
fn one_atomic(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Literal(_) => true,
        ExprKind::Sequence(items) => matches!(items.as_slice(), [one] if one_atomic(one)),
        ExprKind::Binary { op, .. } => matches!(
            op,
            BinaryOp::Concat
                | BinaryOp::And
                | BinaryOp::Or
                | BinaryOp::GenEq
                | BinaryOp::GenNe
                | BinaryOp::GenLt
                | BinaryOp::GenLe
                | BinaryOp::GenGt
                | BinaryOp::GenGe
        ),
        ExprKind::FunctionCall { name, args } => {
            // Without a prefix a function is in the standard namespace
            // (XSLT 3.0, section 5.3.1).
            let standard = match &name.uri {
                Some(uri) => uri == FN_NS,
                None => name.prefix.is_none(),
            };
            standard
                && args.iter().all(|a| matches!(a, Argument::Expr(_)))
                && match (name.local.as_str(), args.len()) {
                    ("true" | "false" | "position" | "last", 0) => true,
                    (
                        "string" | "normalize-space" | "string-length" | "name" | "local-name"
                        | "namespace-uri" | "number" | "generate-id",
                        0 | 1,
                    ) => true,
                    (
                        "lower-case"
                        | "upper-case"
                        | "count"
                        | "boolean"
                        | "not"
                        | "exists"
                        | "empty"
                        | "sum"
                        | "codepoints-to-string"
                        | "encode-for-uri",
                        1,
                    ) => true,
                    ("normalize-unicode" | "string-join", 1 | 2) => true,
                    (
                        "substring" | "substring-before" | "substring-after" | "contains"
                        | "starts-with" | "ends-with" | "matches" | "format-number",
                        2 | 3,
                    ) => true,
                    ("translate", 3) | ("replace", 3 | 4) | ("deep-equal", 2 | 3) => true,
                    ("concat", n) => n >= 2,
                    _ => false,
                }
        }
        _ => false,
    }
}

/// Whether evaluating `e`, the `select` of an accumulator rule, always
/// asks for the value the rule computes: `accumulator-after` of the
/// accumulator `own` (`Q{uri}local`) for the context node, or
/// `accumulator-before` in a rule of the start phase. Only calls that are
/// certain to run with the rule's own focus count, so operands of
/// arithmetic and of `,`; a call under a condition, in a path or in a
/// predicate may never run or may ask about another node.
fn needs_own_value(e: &Expr, names: &crate::xpath::NameContext, own: &str, end: bool) -> bool {
    match &e.kind {
        ExprKind::FunctionCall { name, args } => {
            let after = is_fn(name, "accumulator-after");
            if !after && !is_fn(name, "accumulator-before") {
                return false;
            }
            let [Argument::Expr(a)] = args.as_slice() else {
                return false;
            };
            let ExprKind::Literal(Literal::String(t)) = &a.kind else {
                return false;
            };
            (after || !end)
                && resolve_qname(t, names, None)
                    .is_ok_and(|q| format!("Q{{{}}}{}", q.uri, q.local) == own)
        }
        ExprKind::Binary { op, lhs, rhs } => {
            matches!(
                op,
                BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::IDiv
                    | BinaryOp::Mod
            ) && (needs_own_value(lhs, names, own, end) || needs_own_value(rhs, names, own, end))
        }
        ExprKind::Unary { expr, .. } => needs_own_value(expr, names, own, end),
        ExprKind::Sequence(items) => items.iter().any(|x| needs_own_value(x, names, own, end)),
        _ => false,
    }
}

/// Replaces `fn:position()` and `fn:last()` evaluated against the outer
/// focus of `e` (not inside predicates, later path steps, the right of
/// `!` or inline functions) by the variables `pos` and `last`.
fn bind_focus(e: &mut Expr, pos: &Name, last: &Name) {
    match &mut e.kind {
        ExprKind::FunctionCall { name, args } if args.is_empty() => {
            if is_fn(name, "position") {
                *e = var(pos.clone());
            } else if is_fn(name, "last") {
                *e = var(last.clone());
            }
        }
        ExprKind::Path { root, steps } => {
            if *root == PathRoot::Relative
                && let Some(Step {
                    kind: StepKind::Expr(first),
                    ..
                }) = steps.first_mut()
            {
                bind_focus(first, pos, last);
            }
        }
        ExprKind::Filter { base, .. } => bind_focus(base, pos, last),
        ExprKind::Binary {
            op: BinaryOp::SimpleMap,
            lhs,
            ..
        } => bind_focus(lhs, pos, last),
        ExprKind::InlineFunction { .. } => {}
        _ => {
            // Every other expression evaluates its operands against the
            // same focus: visit the direct operands only.
            for_each_operand(e, &mut |x| bind_focus(x, pos, last));
        }
    }
}

/// Replaces every `fn:current()` in `e` by a reference to `v`; whether
/// there was one. With `absent`, `v` is empty where the expression has no
/// context item, and a call that is evaluated there is `XTDE1360`
/// (section 20.4.1); one that is not evaluated raises nothing.
fn bind_current(e: &mut Expr, v: &Name, absent: bool) -> bool {
    let mut found = false;
    let _ = walk_exprs(e, &mut |x| {
        if let ExprKind::FunctionCall { name, args } = &x.kind
            && args.is_empty()
            && is_fn(name, "current")
        {
            *x = if absent {
                if_(
                    fn_("exists", vec![var(v.clone())]),
                    var(v.clone()),
                    error_call("XTDE1360", "current() is called without a context item"),
                )
            } else {
                var(v.clone())
            };
            found = true;
        }
        Ok(())
    });
    found
}

fn nimp(what: impl Into<String>) -> XsltError {
    err(
        "NIMP0001",
        format!("{} is not implemented yet", what.into()),
    )
}

/// `string-join(for $x in data(e) return string($x), sep)`: an attribute
/// value template part or `xsl:value-of` value.
/// Whether `e`, as written in the stylesheet, plainly cannot give a text
/// node: a literal, arithmetic, a comparison, a path that ends in a step
/// for elements, attributes or another kind that is not text, or a call
/// of a standard function that returns atomic values. `false` when in
/// doubt (a variable, the context item, `text()`, `node()`, any other
/// call).
fn gives_no_text_nodes(e: &Expr) -> bool {
    use urdr_xq_syntax::ast::{Argument, StepKind};
    const ATOMIC_FUNCTIONS: &[&str] = &[
        "abs",
        "avg",
        "base-uri",
        "boolean",
        "ceiling",
        "concat",
        "contains",
        "count",
        "current-date",
        "current-dateTime",
        "current-time",
        "data",
        "distinct-values",
        "document-uri",
        "empty",
        "encode-for-uri",
        "ends-with",
        "escape-html-uri",
        "exists",
        "false",
        "floor",
        "format-date",
        "format-dateTime",
        "format-integer",
        "format-number",
        "format-time",
        "generate-id",
        "iri-to-uri",
        "lang",
        "last",
        "local-name",
        "lower-case",
        "matches",
        "max",
        "min",
        "name",
        "namespace-uri",
        "normalize-space",
        "normalize-unicode",
        "not",
        "number",
        "position",
        "replace",
        "resolve-uri",
        "round",
        "starts-with",
        "string",
        "string-join",
        "string-length",
        "substring",
        "substring-after",
        "substring-before",
        "sum",
        "system-property",
        "tokenize",
        "translate",
        "true",
        "upper-case",
    ];
    match &e.kind {
        ExprKind::Literal(_) | ExprKind::Unary { .. } => true,
        ExprKind::Sequence(items) => items.iter().all(gives_no_text_nodes),
        ExprKind::If {
            then, otherwise, ..
        } => gives_no_text_nodes(then) && gives_no_text_nodes(otherwise),
        ExprKind::Filter { base, .. } => gives_no_text_nodes(base),
        ExprKind::Binary { op, lhs, rhs } => match op {
            BinaryOp::Union => gives_no_text_nodes(lhs) && gives_no_text_nodes(rhs),
            BinaryOp::Intersect | BinaryOp::Except => gives_no_text_nodes(lhs),
            BinaryOp::SimpleMap => gives_no_text_nodes(rhs),
            _ => true,
        },
        ExprKind::FunctionCall { name, args } => {
            let standard = match (&name.prefix, name.uri.as_deref()) {
                (None, None) => true,
                (_, Some(uri)) => uri == crate::names::FN_NS,
                (Some(_), None) => false,
            };
            standard
                && ATOMIC_FUNCTIONS.contains(&name.local.as_str())
                && args.iter().all(|a| matches!(a, Argument::Expr(_)))
        }
        ExprKind::Path { steps, .. } => match steps.last().map(|s| &s.kind) {
            // A lone `/` is a document node.
            None => true,
            Some(StepKind::Expr(x)) => gives_no_text_nodes(x),
            Some(StepKind::Axis { test, .. }) => match test {
                urdr_xq_syntax::ast::NodeTest::Name(_) => true,
                urdr_xq_syntax::ast::NodeTest::Kind(k) => {
                    !matches!(k, KindTest::AnyKind | KindTest::Text)
                }
            },
        },
        _ => false,
    }
}

fn joined(e: Expr, sep: &str) -> Expr {
    fn_(
        "string-join",
        vec![
            map_op(
                fn_("data", vec![e]),
                fn_("string", vec![ex(ExprKind::ContextItem)]),
            ),
            string(sep),
        ],
    )
}

impl<'s> Gen<'s> {
    /// Global variables and parameters, each after those its value
    /// refers to.
    fn globals_in_order(&self) -> Result<Vec<&'s XslElement>> {
        // The highest-precedence declaration of each name wins.
        let mut by_name: HashMap<QName, &'s XslElement> = HashMap::new();
        let mut order: Vec<QName> = Vec::new();
        for d in &self.s.declarations {
            let e = &d.element;
            if matches!(e.name, "variable" | "param") {
                let n = qname_of(e, "name").unwrap_or_default();
                if by_name.insert(n.clone(), e).is_none() {
                    order.push(n);
                }
            }
        }
        let mut done: Vec<QName> = Vec::new();
        let mut out = Vec::new();
        let mut visiting: Vec<QName> = Vec::new();
        fn visit<'s>(
            n: &QName,
            by_name: &HashMap<QName, &'s XslElement>,
            done: &mut Vec<QName>,
            visiting: &mut Vec<QName>,
            out: &mut Vec<&'s XslElement>,
        ) -> Result<()> {
            if done.contains(n) {
                return Ok(());
            }
            if visiting.contains(n) {
                return Err(err(
                    "XTDE0640",
                    format!("global variable ${} depends on itself", n.1),
                ));
            }
            let Some(e) = by_name.get(n) else {
                return Ok(());
            };
            visiting.push(n.clone());
            // The references the declaration leaves free are those to
            // global variables: a name bound inside it, by `for` or by a
            // local variable, shadows a global of that name.
            let mut refs = Vec::new();
            element_free_refs(e, &mut Vec::new(), &mut |r| {
                refs.push((r.uri.clone().unwrap_or_default(), r.local.clone()));
            });
            // A global variable is not in scope in its own declaration
            // (XSLT 3.0, section 9.5).
            if refs.contains(n) {
                return Err(err(
                    "XPST0008",
                    format!("global variable ${} is used in its own declaration", n.1),
                ));
            }
            for r in refs {
                visit(&r, by_name, done, visiting, out)?;
            }
            visiting.pop();
            done.push(n.clone());
            out.push(e);
            Ok(())
        }
        for n in &order {
            visit(n, &by_name, &mut done, &mut visiting, &mut out)?;
        }
        Ok(out)
    }

    /// The value of a variable or parameter element: its `select`, or its
    /// content (a document node unless `as` is given), or `""`.
    fn variable_value(&mut self, e: &XslElement) -> Result<Expr> {
        let base = e.settings.base_uri.clone();
        self.with_base(&base, |g| g.variable_value_here(e))
    }

    fn variable_value_here(&mut self, e: &XslElement) -> Result<Expr> {
        if is_abstract(e) {
            return Ok(abstract_call(e));
        }
        if let Some(x) = expr_attr(e, "select")? {
            // With the namespaces and the base URI of the variable's own
            // element.
            let names = std::mem::replace(&mut self.names, e.settings.names.clone());
            let package = std::mem::replace(&mut self.package, e.settings.package);
            self.base_uri.clone_from(&e.settings.base_uri);
            let prepared = self.prepare(x);
            self.names = names;
            self.package = package;
            return Ok(self.compat(&e.settings, prepared));
        }
        let content = body(e);
        if content.is_empty() {
            return Ok(if e.attr("as").is_some() {
                empty()
            } else {
                string("")
            });
        }
        let raw = std::mem::replace(&mut self.raw_result, e.attr("as").is_some());
        let value = self.temporary_constructor(&content);
        self.raw_result = raw;
        let value = value?;
        Ok(if e.attr("as").is_some() {
            value
        } else {
            // A temporary tree keeps the types of the nodes its content
            // made (section 9.4): its document node is built with
            // construction mode `preserve`.
            construction(
                false,
                ex(ExprKind::CompDocument(Some(Box::new(construction(
                    true, value,
                ))))),
            )
        })
    }

    /// A sequence constructor evaluated in temporary output state (the
    /// content of a variable, a sort key or a merge key).
    fn temporary_constructor(&mut self, content: &[&Instr]) -> Result<Expr> {
        let temporary = std::mem::replace(&mut self.temporary, true);
        let value = self.constructor(content);
        self.temporary = temporary;
        value
    }

    /// An XPath expression from the stylesheet, made ready to run where
    /// it is: `current()` bound to the context item.
    fn prepare(&mut self, e: Expr) -> Expr {
        let out = self.current_output_uri();
        let mut e = self.prepare_with(e, &out);
        if let Some(c) = self.collation.clone() {
            default_collation(&mut e, &c);
        }
        let v = self.fresh("current");
        let e = if bind_current(&mut e, &v, true) {
            let_(v, try_(ex(ExprKind::ContextItem), empty()), e)
        } else {
            e
        };
        let e = if !self.document_sets.is_empty() && reads_documents(&e) {
            self.with_documents(e)
        } else {
            e
        };
        self.with_collation(e)
    }

    /// `e`, reading the documents of the package whose code is being
    /// generated, in a stylesheet where a package's `xsl:strip-space`
    /// and `xsl:preserve-space` differ from the top-level package's
    /// (section 4.3): the `urdr:documents` pragma names the set of the
    /// package, 0 for the top-level package's own. Elsewhere `e` as it
    /// is.
    fn with_documents(&self, e: Expr) -> Expr {
        if self.document_sets.is_empty() {
            return e;
        }
        let set = self.document_sets.get(&self.package).copied().unwrap_or(0);
        ex(ExprKind::Extension {
            pragmas: vec![urdr_xq_syntax::ast::Pragma {
                name: name(urdr_xq_functions::URDR_NAMESPACE, "documents"),
                contents: set.to_string(),
            }],
            body: Some(Box::new(e)),
        })
    }

    /// `e` with the `[xsl:]default-collation` in effect (section 3.7.2),
    /// which may differ from one element to the next: the engine's default
    /// collation is the codepoint collation, so any other is set with the
    /// `urdr:default-collation` pragma.
    fn with_collation(&self, e: Expr) -> Expr {
        match self.collation.as_deref() {
            Some(c) if c != CODEPOINT_COLLATION => ex(ExprKind::Extension {
                pragmas: vec![urdr_xq_syntax::ast::Pragma {
                    name: name(urdr_xq_functions::URDR_NAMESPACE, "default-collation"),
                    contents: c.to_owned(),
                }],
                body: Some(Box::new(e)),
            }),
            _ => e,
        }
    }

    /// [`Gen::prepare`] for a pattern, which [`Gen::matches`] then tests:
    /// `current()` stays, since in a pattern it is the item being matched
    /// (section 5.5.4), which `matches` binds.
    /// `current-output-uri()` in a pattern is empty (section 25.2).
    fn prepare_pattern(&mut self, e: Expr) -> Expr {
        self.prepare_with(e, &empty())
    }

    /// [`Gen::prepare_pattern`], with `out` for `current-output-uri()`.
    fn prepare_with(&mut self, mut e: Expr, out: &Expr) -> Expr {
        xslt_function_refs(&mut e);
        let _ = crate::static_eval::substitute_xslt_functions(
            &mut e,
            &self.names,
            false,
            self.s.schema.as_deref(),
        );
        dynamic_xslt_functions(&mut e, &self.names, self.s.schema.as_deref());
        xslt_functions(&mut e, &self.base_uri);
        if let (true, Some(ns)) = (self.compat, &self.function_namespaces) {
            unknown_extension_functions(&mut e, ns);
        }
        bind_output_uri(&mut e, out);
        self.bind_keys(&mut e);
        self.bind_accumulators(&mut e);
        e
    }

    fn function(&mut self, e: &XslElement) -> Result<PrologDecl> {
        let n = qname_of(e, "name").unwrap_or_default();
        let params = children(e, "param")
            .map(|p| {
                let pn = qname_of(p, "name").unwrap_or_default();
                Param {
                    name: name(&pn.0, &pn.1),
                    ty: type_attr(p),
                }
            })
            .collect();
        let b = if is_abstract(e) {
            abstract_call(e)
        } else {
            let raw = std::mem::replace(&mut self.raw_result, true);
            let b = self.constructor(&body(e));
            self.raw_result = raw;
            b?
        };
        // `new-each-time="no"`: calls with the same arguments give the
        // same result, nodes included (section 10.3.2), so every result
        // is kept for the run. `cache="yes"` asks for that too, but a
        // function that is not declared deterministic must behave as if
        // each call ran its body (it is proactive by default), so only
        // the results of calls that cannot be told from a second run are
        // kept; `new-each-time="maybe"` leaves the choice to the
        // processor, which makes the same one.
        let yes = |a: &str| matches!(e.text(a).map(str::trim), Some("yes" | "true" | "1"));
        let no = |a: &str| matches!(e.text(a).map(str::trim), Some("no" | "false" | "0"));
        let memo = if no("new-each-time") {
            Some(urdr_xq_plan::MEMO_ANNOTATION)
        } else if yes("cache") {
            Some(urdr_xq_plan::MEMO_UNOBSERVED_ANNOTATION)
        } else {
            None
        };
        let annotations = memo
            .map(|(uri, local)| urdr_xq_syntax::ast::Annotation {
                name: name(uri, local),
                values: Vec::new(),
            })
            .into_iter()
            .collect();
        Ok(PrologDecl::Function {
            annotations,
            name: name(&n.0, &n.1),
            params,
            ret: type_attr(e),
            external: false,
            body: Some(b),
            span: sp(),
        })
    }

    /// `t{i}($node, $pos, $last, $params, $tunnel)`.
    /// The function of template `i` as called in mode `mode` (`None`: by
    /// name).
    fn template_function(&mut self, i: usize, rule: Option<(usize, usize)>) -> Result<PrologDecl> {
        let e = self.templates[i];
        self.in_template = true;
        self.current_mode = rule.map(|(m, _)| m);
        self.current_rule = rule.map(|(_, k)| k);
        // With `xsl:context-item use="absent"` the caller's current
        // template rule does not reach the body either.
        self.rule_absent = children(e, "context-item").any(|c| c.text("use") == Some("absent"));
        let pos = gname("pos");
        let last = gname("last");
        let b = if is_abstract(e) {
            Ok(abstract_call(e))
        } else {
            // A template's result usually becomes part of a tree, which
            // copies it; one with `as` may be kept as it is.
            let raw = std::mem::replace(&mut self.raw_result, e.attr("as").is_some());
            let b = self.constructor(&body(e));
            self.raw_result = raw;
            b
        };
        self.rule_absent = false;
        let mut b = b?;
        if let Some((m, _)) = rule
            && self.streamed(m)
            && self.stream.is_some_and(|st| st.bursts.contains(&e.pos))
        {
            b = if_(
                on_spine(gvar("node")),
                stream_marker("burst", Vec::new()),
                b,
            );
        }
        bind_focus_seq(&mut b, &pos, &last);
        // Parameters: from the maps, else their defaults.
        let mut bindings = Vec::new();
        for p in children(e, "param") {
            let pn = qname_of(p, "name").unwrap_or_default();
            let map = if yes(p, "tunnel") {
                gvar("tunnel")
            } else {
                gvar("params")
            };
            let key = string(&param_key(&pn));
            let ty = type_attr(p);
            // A supplied value that does not convert is XTTE0590, a
            // default that does not is XTTE0600.
            let default = if yes(p, "required") || implicitly_mandatory(p) {
                missing_param(&pn.1)
            } else {
                let mut d = self.variable_value(p)?;
                bind_focus_seq(&mut d, &pos, &last);
                coerce(d, ty.as_ref(), "XTTE0600")
            };
            let value = if_(
                call(MAP_NS, "contains", vec![map.clone(), key.clone()]),
                coerce(call(MAP_NS, "get", vec![map, key]), ty.as_ref(), "XTTE0590"),
                default,
            );
            let value = self.placed_at(value, p.pos);
            bindings.push(LetBinding {
                var: name(&pn.0, &pn.1),
                ty: None,
                expr: value,
            });
        }
        let b = if bindings.is_empty() {
            b
        } else {
            ex(ExprKind::Flwor {
                clauses: vec![Clause::Let(bindings)],
                ret: Box::new(b),
            })
        };
        // The body, and the parameters' defaults, run with the node as
        // context item when there is one, and without one under
        // `xsl:context-item use="absent"`.
        let absent =
            children(e, "context-item").any(|c| c.text("use").map(str::trim) == Some("absent"));
        let mut result = if absent {
            b
        } else {
            if_(
                fn_("exists", vec![gvar("node")]),
                map_op(gvar("node"), b.clone()),
                b,
            )
        };
        if let Some(ty) = type_attr(e) {
            // The markers of the result documents written in the body are
            // not part of the template's result: the type is asked of the
            // other items, and the markers go on beside them.
            result = if self.lift && may_hold_markers(&result) {
                let marker =
                    format!("(. instance of map(*) and map:contains(., '{RESULT_DOCUMENT_KEY}'))");
                let r = format!("$Q{{{GEN_NS}}}tresult");
                let kept = parse_template(&format!("{r}[not{marker}]"), Vec::new())?;
                parse_template(
                    &format!(
                        "let {r} := $Q{{{GEN_NS}}}_result \
                         return if ({r} instance of node()*) then $Q{{{GEN_NS}}}_all \
                           else ($Q{{{GEN_NS}}}_kept, {r}[{marker}])"
                    ),
                    vec![
                        ("_result", result),
                        ("_all", coerce(gvar("tresult"), Some(&ty), "XTTE0505")),
                        ("_kept", coerce(kept, Some(&ty), "XTTE0505")),
                    ],
                )?
            } else {
                coerce(result, Some(&ty), "XTTE0505")
            };
        }
        // `xsl:context-item as="..."`: a context item of another type is a
        // type error (section 10.1.1). The item is not converted: a node
        // is not atomized to match an atomic type.
        if let Some(ty) = children(e, "context-item").find_map(type_attr) {
            result = if_(
                binary(
                    BinaryOp::Or,
                    fn_("empty", vec![gvar("node")]),
                    ex(ExprKind::InstanceOf(Box::new(gvar("node")), Box::new(ty))),
                ),
                result,
                error_call(
                    "XTTE0590",
                    "the context item does not match the type xsl:context-item declares",
                ),
            );
        }
        // `xsl:context-item use="required"`: called without one is a
        // type error.
        if children(e, "context-item").any(|c| c.text("use").map(str::trim) == Some("required")) {
            result = if_(
                fn_("empty", vec![gvar("node")]),
                error_call("XTTE3090", "the template requires a context item"),
                result,
            );
        }
        if is_abstract(e) {
            result = abstract_call(e);
        }
        // What is left is the template's own: the checks of its result
        // and of its context item.
        let result = self.placed_at(result, e.pos);
        self.in_template = false;
        self.current_mode = None;
        self.current_rule = None;
        Ok(PrologDecl::Function {
            annotations: Vec::new(),
            name: gname(&template_fn(i, rule)),
            params: vec![
                Param {
                    name: gname("node"),
                    ty: None,
                },
                Param {
                    name: pos,
                    ty: None,
                },
                Param {
                    name: last,
                    ty: None,
                },
                Param {
                    name: gname("params"),
                    ty: None,
                },
                Param {
                    name: gname("tunnel"),
                    ty: None,
                },
            ],
            ret: None,
            external: false,
            body: Some(result),
            span: sp(),
        })
    }
}

/// [`bind_focus`] over a generated sequence constructor: the expressions
/// directly in it (not inside the bodies of `for` clauses that change the
/// focus, which bind their own).
fn bind_focus_seq(e: &mut Expr, pos: &Name, last: &Name) {
    bind_focus(e, pos, last);
}

impl<'s> Gen<'s> {
    /// `m{i}($select, $params, $tunnel)` applies the mode's rules to each
    /// item; `m{i}-one($node, $pos, $last, $params, $tunnel)` to one.
    fn mode_functions(&mut self, i: usize) -> Vec<PrologDecl> {
        let n = gname("node");
        let p = gname("pos");
        let l = gname("last");
        let s = gname("s");
        let mut dispatch = self.rule_chain(i, 0, None);
        if let Some(typed) = self.modes[i].1.typed {
            // `typed="yes"`, `"strict"` or `"lax"` accepts only typed
            // elements and attributes (XTTE3100); `"no"` only untyped
            // ones (XTTE3110).
            let node = format!("$Q{{{GEN_NS}}}node");
            let untyped = format!(
                "({node} instance of element(*, xs:untyped) or {node} instance of attribute(*, xs:untypedAtomic))"
            );
            let kind = format!("({node} instance of element() or {node} instance of attribute())");
            let (test, code, message) = if typed {
                (
                    untyped,
                    "XTTE3100",
                    "a mode with typed=\"yes\" is applied to an untyped node",
                )
            } else {
                (
                    format!("not{untyped}"),
                    "XTTE3110",
                    "a mode with typed=\"no\" is applied to a typed node",
                )
            };
            dispatch = parse_template(
                &format!(
                    "if ({kind} and {test}) then error(QName('{}', 'err:{code}'), '{message}') else $Q{{{GEN_NS}}}_d",
                    crate::names::ERR_NS
                ),
                vec![("_d", dispatch)],
            )
            .unwrap_or_else(|e| error_call(e.code(), e.message()));
        }
        let all = ex(ExprKind::Flwor {
            clauses: vec![
                Clause::Let(vec![LetBinding {
                    var: l.clone(),
                    ty: None,
                    expr: fn_("count", vec![var(s.clone())]),
                }]),
                Clause::For(vec![ForBinding {
                    var: n.clone(),
                    ty: None,
                    allowing_empty: false,
                    position: Some(p.clone()),
                    expr: var(s.clone()),
                }]),
            ],
            ret: Box::new(dispatch),
        });
        let param = |n: Name| Param { name: n, ty: None };
        let mut out = vec![PrologDecl::Function {
            annotations: Vec::new(),
            name: gname(&format!("m{i}")),
            params: vec![param(s), param(gname("params")), param(gname("tunnel"))],
            ret: None,
            external: false,
            body: Some(all),
            span: sp(),
        }];
        let chains: Vec<(usize, Option<usize>)> = self
            .chains
            .iter()
            .filter(|(m, ..)| *m == i)
            .map(|&(_, k, to)| (k, to))
            .collect();
        for (k, to) in chains {
            let body = self.rule_chain(i, k, to);
            out.push(PrologDecl::Function {
                annotations: Vec::new(),
                name: gname(&chain_fn(i, k, to)),
                params: vec![
                    param(n.clone()),
                    param(p.clone()),
                    param(l.clone()),
                    param(gname("params")),
                    param(gname("tunnel")),
                ],
                ret: None,
                external: false,
                body: Some(body),
                span: sp(),
            });
        }
        out
    }

    /// Tries the rules of mode `i` from the `k`th on `$node`, up to but
    /// not the `to`th if that is given, then the built-in rule.
    fn rule_chain(&mut self, i: usize, k: usize, to: Option<usize>) -> Expr {
        let len = self.modes[i].1.rules.len();
        let from = k.min(len);
        let all = &self.modes[i].1.rules[..to.map_or(len, |t| t.clamp(from, len))];
        let fail = self.modes[i].1.fail_on_multiple;
        let warn = self.modes[i].1.warn_on_multiple;
        let rules: Vec<(Expr, usize, usize, Vec<Expr>)> = all[from..]
            .iter()
            .enumerate()
            .map(|(j, r)| {
                // Later rules of other templates as good as this one.
                let ties = if fail || warn {
                    all[from + j + 1..]
                        .iter()
                        .filter(|o| {
                            o.template != r.template
                                && o.precedence == r.precedence
                                && o.priority == r.priority
                        })
                        .map(|o| o.pattern.clone())
                        .collect()
                } else {
                    Vec::new()
                };
                (r.pattern.clone(), r.template, from + j, ties)
            })
            .collect();
        let mut dispatch = self.builtin_rule(i);
        if self.modes[i].1.warn_on_no_match && from == 0 {
            dispatch = seq(vec![
                warning("no template rule matches; the built-in rule is used"),
                dispatch,
            ]);
        }
        // Many rules that each match elements of one name: the node's name
        // picks the rules that can match it, from a map built once, instead
        // of testing every rule in turn. Rules keep their order, and rules
        // that can match other nodes stay in every list.
        let keyed = rules
            .iter()
            .filter(|(p, ..)| element_key(p).is_some())
            .count();
        if !fail && !warn && to.is_none() && keyed >= NAME_DISPATCH_MIN {
            return self.name_dispatch(i, k, rules, dispatch);
        }
        self.chain_of(i, rules, dispatch, &HashMap::new())
    }

    /// The rules of a chain tested in turn, best first, falling back to
    /// `dispatch`.
    fn chain_of(
        &mut self,
        i: usize,
        rules: Vec<(Expr, usize, usize, Vec<Expr>)>,
        mut dispatch: Expr,
        shared: &HashMap<usize, Expr>,
    ) -> Expr {
        let args = || {
            vec![
                gvar("node"),
                gvar("pos"),
                gvar("last"),
                gvar("params"),
                gvar("tunnel"),
            ]
        };
        let fail = self.modes[i].1.fail_on_multiple;
        for (pattern, t, j, ties) in rules.into_iter().rev() {
            let test = match shared.get(&j) {
                Some(t) => t.clone(),
                None => self.matches(&pattern, gvar("node")),
            };
            let mut chosen = call(GEN_NS, &template_fn(t, Some((i, j))), args());
            if !ties.is_empty() {
                let tests: Vec<Expr> = ties.iter().map(|p| self.matches(p, gvar("node"))).collect();
                let any = tests
                    .into_iter()
                    .reduce(|a, b| binary(BinaryOp::Or, a, b))
                    .unwrap_or_else(false_);
                let tied = if fail {
                    error_call("XTDE0540", "several template rules match equally well")
                } else {
                    seq(vec![
                        warning("several template rules match equally well; the last is used"),
                        chosen.clone(),
                    ])
                };
                chosen = if_(any, tied, chosen);
            }
            dispatch = if_(test, chosen, dispatch);
        }
        dispatch
    }

    /// Chain `k` of mode `i` dispatched on the node's name: a `typeswitch`
    /// with a case for each element name some rule names, calling a
    /// function (`mc{i}_{k}_{n}`) that tests only the rules that can match
    /// an element of that name, in their order; other nodes and other
    /// names test the rules that name no element, and a text node only
    /// those of them that can match one ([`may_match_text`]). The engine
    /// finds the case of an element by its name
    /// (`urdr_xq_plan::NamedCases`).
    ///
    /// The rules that name no element ("generic") are tested in segments
    /// (`mg{i}_{k}_{s}`), each ending in a call of the next: a name's
    /// function tests its own rules and the generic rules ranked above its
    /// last one, then calls the segment of the generic rules ranked below
    /// it. So each generic rule is written once in the segments, and again
    /// only in the names it ranks among.
    fn name_dispatch(
        &mut self,
        i: usize,
        k: usize,
        rules: Vec<(Expr, usize, usize, Vec<Expr>)>,
        fallback: Expr,
    ) -> Expr {
        let all = ["node", "pos", "last", "params", "tunnel"];
        let params = || {
            all.iter()
                .map(|n| Param {
                    name: gname(n),
                    ty: None,
                })
                .collect::<Vec<_>>()
        };
        let args = || all.iter().map(|n| gvar(n)).collect::<Vec<_>>();
        let keys: Vec<Option<String>> = rules.iter().map(|(p, ..)| element_key(p)).collect();
        // For each rule, how many generic rules rank above it.
        let mut above = Vec::with_capacity(rules.len());
        let mut generic = 0;
        for key in &keys {
            above.push(generic);
            if key.is_none() {
                generic += 1;
            }
        }
        // Each name, with its rules and the first generic rule ranked
        // below its last one.
        let mut names: Vec<(String, Vec<usize>)> = Vec::new();
        for (r, key) in keys.iter().enumerate() {
            if let Some(key) = key {
                match names.iter_mut().find(|(n, _)| n == key) {
                    Some((_, own)) => own.push(r),
                    None => names.push((key.clone(), vec![r])),
                }
            }
        }
        let tail = |own: &[usize]| {
            let last = *own.last().unwrap_or(&0);
            (last, above[last])
        };
        let mut starts: Vec<usize> = names.iter().map(|(_, own)| tail(own).1).collect();
        starts.push(0);
        starts.sort_unstable();
        starts.dedup();
        let generic_rules: Vec<_> = rules
            .iter()
            .zip(&keys)
            .filter(|(_, key)| key.is_none())
            .map(|(r, _)| r.clone())
            .collect();
        let push_fn = |g: &mut Self, name: &str, body: Expr| {
            g.number_indexes.push(PrologDecl::Function {
                annotations: Vec::new(),
                name: gname(name),
                params: params(),
                ret: None,
                external: false,
                body: Some(body),
                span: sp(),
            });
        };
        let fallback_fn = format!("mf{i}_{k}");
        push_fn(self, &fallback_fn, fallback);
        let segment = |s: usize| {
            if s == generic_rules.len() {
                call(GEN_NS, &fallback_fn, args())
            } else {
                call(GEN_NS, &format!("mg{i}_{k}_{s}"), args())
            }
        };
        for (n, &s) in starts.iter().enumerate() {
            if s == generic_rules.len() {
                continue;
            }
            let e = starts.get(n + 1).copied().unwrap_or(generic_rules.len());
            let body = self.chain_of(i, generic_rules[s..e].to_vec(), segment(e), &HashMap::new());
            push_fn(self, &format!("mg{i}_{k}_{s}"), body);
        }
        // Generic rules ranked among a name's rules are tested by one
        // shared function each (`rt{i}_{k}_{j}`).
        let mut shared = HashMap::new();
        // Each name's namespace, local name and function.
        let mut named: Vec<(String, String, String)> = Vec::new();
        for (n, (key, own)) in names.iter().enumerate() {
            let (last, s) = tail(own);
            let mut chain = Vec::new();
            for (r, rule) in rules.iter().enumerate().take(last + 1) {
                match &keys[r] {
                    Some(other) if other != key => continue,
                    Some(_) => {}
                    None => {
                        let j = rule.2;
                        if let std::collections::hash_map::Entry::Vacant(e) = shared.entry(j) {
                            let f = format!("rt{i}_{k}_{j}");
                            let test = self.matches(&rule.0, gvar("node"));
                            self.number_indexes.push(PrologDecl::Function {
                                annotations: Vec::new(),
                                name: gname(&f),
                                params: vec![Param {
                                    name: gname("node"),
                                    ty: None,
                                }],
                                ret: None,
                                external: false,
                                body: Some(test),
                                span: sp(),
                            });
                            e.insert(call(GEN_NS, &f, vec![gvar("node")]));
                        }
                    }
                }
                chain.push(rule.clone());
            }
            let body = self.chain_of(i, chain, segment(s), &shared);
            let f = format!("mc{i}_{k}_{n}");
            push_fn(self, &f, body);
            let (uri, local) = own
                .first()
                .and_then(|&r| element_name(&rules[r].0))
                .unwrap_or_default();
            named.push((uri, local, f));
        }
        // A text node can match only the generic rules whose patterns can
        // match one: it tries those, in their order, and then does what
        // the built-in rule does with text, without a call for each
        // segment of the generic rules.
        let text_rules: Vec<_> = generic_rules
            .iter()
            .filter(|(p, ..)| may_match_text(p))
            .cloned()
            .collect();
        let text_rule = self.builtin_text_rule(i);
        let text = (text_rules.len() < generic_rules.len() || text_rule.is_some()).then(|| {
            let fallback = text_rule.unwrap_or_else(|| call(GEN_NS, &fallback_fn, args()));
            self.chain_of(i, text_rules, fallback, &HashMap::new())
        });
        let node = format!("$Q{{{GEN_NS}}}node");
        let passed = format!(
            "({node}, $Q{{{GEN_NS}}}pos, $Q{{{GEN_NS}}}last, $Q{{{GEN_NS}}}params, $Q{{{GEN_NS}}}tunnel)"
        );
        let mut holes = vec![("_otherwise", segment(0))];
        if text.is_some() {
            holes.extend(text.map(|text| ("_text", text)));
        }
        let has_text = holes.len() > 1;
        // A `typeswitch` with a case for each name: the engine looks the
        // name of an element up among such cases instead of trying them
        // in order (`urdr_xq_plan::NamedCases`), and each case calls its
        // function by name. (A URI that cannot be written in `Q{}` as it
        // is makes the names keys of a map of functions instead.)
        if named.iter().all(|(uri, ..)| !uri.contains(['{', '}', '&'])) {
            let cases: String = named
                .iter()
                .map(|(uri, local, f)| {
                    format!(" case element(Q{{{uri}}}{local}) return Q{{{GEN_NS}}}{f}{passed}")
                })
                .collect();
            let text_case = if has_text {
                format!(" case text() return $Q{{{GEN_NS}}}_text")
            } else {
                String::new()
            };
            return parse_template(
                &format!(
                    "typeswitch ({node}){cases}{text_case} default return $Q{{{GEN_NS}}}_otherwise"
                ),
                holes,
            )
            .unwrap_or_else(|e| error_call(e.code(), e.message()));
        }
        let table = format!("mx{i}_{k}");
        let literal = |t: &str| quote(&t.replace('&', "&amp;"));
        let entries: Vec<String> = named
            .iter()
            .map(|(uri, local, f)| {
                format!(
                    "QName({}, {}): Q{{{GEN_NS}}}{f}#5",
                    literal(uri),
                    literal(local)
                )
            })
            .collect();
        let map = parse_template(&format!("map {{ {} }}", entries.join(", ")), Vec::new())
            .unwrap_or_else(|e| error_call(e.code(), e.message()));
        self.number_indexes.push(PrologDecl::Variable {
            annotations: Vec::new(),
            name: gname(&table),
            ty: None,
            external: false,
            value: Some(map),
            span: sp(),
        });
        let fv = format!("$Q{{{GEN_NS}}}chain");
        let others = if has_text {
            format!(
                "if ({node} instance of text()) then $Q{{{GEN_NS}}}_text else $Q{{{GEN_NS}}}_otherwise"
            )
        } else {
            format!("$Q{{{GEN_NS}}}_otherwise")
        };
        parse_template(
            &format!(
                "if ({node} instance of element()) \
                 then (let {fv} := $Q{{{GEN_NS}}}{table}(node-name({node})) \
                   return if (exists({fv})) then {fv}{passed} else $Q{{{GEN_NS}}}_otherwise) \
                 else {others}"
            ),
            holes,
        )
        .unwrap_or_else(|e| error_call(e.code(), e.message()))
    }

    /// What the built-in rule of mode `i` does with a text node, where
    /// that is one expression for every text node: `None` for a streamed
    /// mode, a mode that warns when no rule matches, and
    /// `on-no-match="fail"`, which keep the whole rule
    /// ([`Self::builtin_rule`]).
    fn builtin_text_rule(&self, i: usize) -> Option<Expr> {
        let mode = &self.modes[i].1;
        if self.streamed(i) || mode.warn_on_no_match {
            return None;
        }
        match mode.on_no_match.as_str() {
            "deep-copy" | "shallow-copy" => Some(builtin_copy(gvar("node"))),
            "deep-skip" | "shallow-skip" => Some(empty()),
            "" | "text-only-copy" => Some(ex(ExprKind::CompText(Some(Box::new(fn_(
                "string",
                vec![gvar("node")],
            )))))),
            _ => None,
        }
    }

    /// The built-in template rule of mode `i` for `$node` (section 6.8).
    fn builtin_rule(&self, i: usize) -> Expr {
        let node = || gvar("node");
        let recurse = |sel: Expr| {
            call(
                GEN_NS,
                &format!("m{i}"),
                vec![sel, gvar("params"), gvar("tunnel")],
            )
        };
        // An array: templates are applied to its members.
        let is_array = || {
            ex(ExprKind::InstanceOf(
                Box::new(node()),
                Box::new(SequenceType::Item(
                    urdr_xq_syntax::ast::ItemType::AnyArray,
                    urdr_xq_syntax::ast::Occurrence::One,
                )),
            ))
        };
        let members = || {
            recurse(ex(ExprKind::Lookup {
                base: Box::new(node()),
                key: urdr_xq_syntax::ast::KeySpecifier::Wildcard,
            }))
        };
        let rule = self.builtin_node_rule(i);
        match self.modes[i].1.on_no_match.as_str() {
            "deep-copy" | "deep-skip" | "fail" => rule,
            _ => if_(is_array(), members(), rule),
        }
    }

    /// A test that no rule of mode `i` can match a node inside the
    /// element `$node`, for `on-no-match="shallow-copy"`: the built-in
    /// rule then gives every node inside it as it is, so the element is
    /// copied whole, as `on-no-match="deep-copy"` copies it, instead of
    /// node by node. `None` where that cannot be told cheaply or the
    /// nodes inside must each be visited:
    ///
    /// - a rule that does not name the elements it matches (it may match
    ///   any node), or more than [`COPIED_WHOLE_NAMES`] names. With no
    ///   rules at all nothing is looked for;
    /// - a streamed mode, a mode that warns when no rule matches, and a
    ///   mode with `typed`, which tests every node it is applied to.
    ///
    /// The test looks for the first element of each name inside `$node`,
    /// so an element with none is read once more than it is copied. Only
    /// an untyped element is copied whole: the copy of a typed one keeps
    /// type annotations a shallow copy does not give.
    fn no_rule_inside(&self, i: usize) -> Option<Expr> {
        let mode = &self.modes[i].1;
        if self.streamed(i) || mode.warn_on_no_match || mode.typed.is_some() {
            return None;
        }
        let mut names: Vec<(String, String)> = Vec::new();
        for rule in &mode.rules {
            for alternative in alternatives(&rule.pattern) {
                let name = element_name(&alternative)?;
                if name.0.contains(['{', '}']) {
                    return None;
                }
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        if names.len() > COPIED_WHOLE_NAMES {
            return None;
        }
        let node = format!("$Q{{{GEN_NS}}}node");
        let mut test = format!("{node} instance of element(*, Q{{{XS_NS}}}untyped)");
        for (uri, local) in &names {
            // On the focus, the step stops at the first element it finds.
            test.push_str(&format!(
                " and ({node} ! empty(descendant::Q{{{uri}}}{local}))"
            ));
        }
        parse_template(&test, Vec::new()).ok()
    }

    /// The built-in template rule of mode `i` for anything but an array.
    fn builtin_node_rule(&self, i: usize) -> Expr {
        let node = || gvar("node");
        let children = || {
            path(
                node(),
                urdr_xq_syntax::ast::Axis::Child,
                kind(KindTest::AnyKind),
            )
        };
        let recurse = |sel: Expr| {
            call(
                GEN_NS,
                &format!("m{i}"),
                vec![sel, gvar("params"), gvar("tunnel")],
            )
        };
        let streamed = self.streamed(i);
        let recurse_children = || {
            let r = recurse(children());
            if streamed {
                if_(on_spine(node()), stream_hole(i, "all"), r)
            } else {
                r
            }
        };
        let attributes_then_children = || {
            if streamed {
                seq(vec![
                    recurse(path(
                        node(),
                        urdr_xq_syntax::ast::Axis::Attribute,
                        kind(KindTest::AnyKind),
                    )),
                    recurse_children(),
                ])
            } else {
                recurse(seq(vec![
                    path(
                        node(),
                        urdr_xq_syntax::ast::Axis::Attribute,
                        kind(KindTest::AnyKind),
                    ),
                    children(),
                ]))
            }
        };
        let is = |k: KindTest| instance_of(node(), k);
        // Text and attribute nodes, and atomic values, become text.
        let text_like = || {
            binary(
                BinaryOp::Or,
                binary(
                    BinaryOp::Or,
                    is(KindTest::Text),
                    is(KindTest::Attribute {
                        name: None,
                        ty: None,
                    }),
                ),
                fn_("not", vec![is(KindTest::AnyKind)]),
            )
        };
        let element_or_doc = || {
            binary(
                BinaryOp::Or,
                is(KindTest::Element {
                    name: None,
                    ty: None,
                }),
                is(KindTest::Document(None)),
            )
        };
        let copied = || builtin_copy(node());
        match self.modes[i].1.on_no_match.as_str() {
            "deep-copy" if streamed => if_(
                on_spine(node()),
                stream_marker("burst", Vec::new()),
                copied(),
            ),
            "deep-copy" => copied(),
            // A document node's children are still processed ("Built-in
            // Templates: Deep Skip").
            "deep-skip" => if_(is(KindTest::Document(None)), recurse_children(), empty()),
            "shallow-skip" => if_(element_or_doc(), attributes_then_children(), empty()),
            "fail" => fn_(
                "error",
                vec![
                    fn_(
                        "QName",
                        vec![string(crate::names::ERR_NS), string("err:XTDE0555")],
                    ),
                    string("no template rule matches and the mode's on-no-match is fail"),
                ],
            ),
            "shallow-copy" => {
                let content = attributes_then_children();
                let element = copy_base(
                    node(),
                    ex(ExprKind::CompElement(
                        CompName::Expr(Box::new(fn_("node-name", vec![node()]))),
                        Some(Box::new(seq(vec![copy_namespaces(node()), content]))),
                    )),
                );
                // An element no rule can match inside is copied whole.
                let element = match self.no_rule_inside(i) {
                    Some(none_inside) => if_(none_inside, copied(), element),
                    None => element,
                };
                if_(
                    is(KindTest::Document(None)),
                    copy_base(
                        node(),
                        ex(ExprKind::CompDocument(Some(Box::new(recurse_children())))),
                    ),
                    if_(
                        is(KindTest::Element {
                            name: None,
                            ty: None,
                        }),
                        element,
                        // Any other node is copied; an atomic value or
                        // function stays as it is.
                        copied(),
                    ),
                )
            }
            // text-only-copy, the default.
            _ => if_(
                element_or_doc(),
                recurse_children(),
                if_(
                    text_like(),
                    ex(ExprKind::CompText(Some(Box::new(fn_(
                        "string",
                        vec![node()],
                    ))))),
                    empty(),
                ),
            ),
        }
    }
}

/// What the built-in rules of `deep-copy` and `shallow-copy` give for
/// `node`, where a deep copy is what they make (for `shallow-copy`, a
/// node that is neither an element nor a document). It is the copy
/// `xsl:copy-of` makes with `validation="preserve"`, so type annotations
/// are kept (section 6.7). In final output state the node goes into the
/// result tree, whose constructor copies it; in temporary output state
/// and for a raw result (the tunnel's `#copies` entry) it may be
/// delivered as it is, so the copy is made here.
fn builtin_copy(node: Expr) -> Expr {
    let copy = construction(
        false,
        copy_nodes(node.clone(), true).unwrap_or_else(|_| node.clone()),
    );
    if_(delivers_nodes(), copy, node)
}

/// Whether `x` is the node being streamed (`$gen:spine`), for the
/// streaming executor.
fn on_spine(x: Expr) -> Expr {
    if_(
        instance_of(x.clone(), KindTest::AnyKind),
        binary(BinaryOp::Is, x, gvar("spine")),
        false_(),
    )
}

/// A marker element for the streaming executor ([`StreamGen`]).
fn stream_marker(local: &str, attrs: Vec<(&str, Expr)>) -> Expr {
    let content: Vec<Expr> = attrs
        .into_iter()
        .map(|(n, v)| {
            ex(ExprKind::CompAttribute(
                CompName::Name(name("", n)),
                Some(Box::new(v)),
            ))
        })
        .collect();
    ex(ExprKind::CompElement(
        CompName::Name(name(STREAM_NS, local)),
        Some(Box::new(seq(content))),
    ))
}

/// The `hole` marker: stream the children (`f`) in mode `m` here.
fn stream_hole(m: usize, f: &str) -> Expr {
    stream_marker(
        "hole",
        vec![("m", string(&m.to_string())), ("f", string(f))],
    )
}

/// Namespace nodes copying the in-scope namespaces of the element `e`,
/// in the order it declares them (`urdr:in-scope-namespaces`).
fn copy_namespaces(e: Expr) -> Expr {
    call(
        urdr_xq_functions::URDR_NAMESPACE,
        "in-scope-namespaces",
        vec![e],
    )
}

fn axis_step(axis: urdr_xq_syntax::ast::Axis, test: NodeTest, predicates: Vec<Expr>) -> Step {
    Step {
        descendants: false,
        kind: StepKind::Axis {
            axis,
            test,
            predicates,
        },
        span: sp(),
    }
}

fn expr_step(e: Expr) -> Step {
    Step {
        descendants: false,
        kind: StepKind::Expr(Box::new(e)),
        span: sp(),
    }
}

fn false_() -> Expr {
    fn_("false", Vec::new())
}

fn and(a: Expr, b: Expr) -> Expr {
    binary(BinaryOp::And, a, b)
}

impl Gen<'_> {
    /// A boolean expression: whether the item `x` matches pattern `p`
    /// (section 5.5.3).
    fn matches(&mut self, p: &Expr, x: Expr) -> Expr {
        let mut p = p.clone();
        self.bind_accumulators(&mut p);
        // `current-output-uri()` is empty in a pattern (section 25.2).
        bind_output_uri(&mut p, &empty());
        // A pattern has no captured substrings (section 5.5.4).
        bind_regex_group(&mut p, None);
        let current = self.fresh("current");
        let bound = bind_current(&mut p, &current, false);
        let test = self.match_expr(&p, x.clone());
        if bound { let_(current, x, test) } else { test }
    }

    fn match_expr(&mut self, p: &Expr, x: Expr) -> Expr {
        use urdr_xq_syntax::ast::Axis;
        // A union inside a path, `x/(a|b)`, is the union of the paths
        // through each operand.
        if let Some(alternatives) = distribute_unions(p) {
            let mut tests = alternatives.iter().map(|a| self.match_expr(a, x.clone()));
            let first = tests.next().unwrap_or_else(false_);
            return tests.fold(first, |a, b| binary(BinaryOp::Or, a, b));
        }
        match &p.kind {
            // A node matches `p | q` when it matches either (section
            // 5.5.2). Testing the operands one by one avoids selecting
            // every match in the document. `intersect` and `except` do not
            // split this way: their operands are evaluated from the same
            // context node.
            ExprKind::Binary {
                op: BinaryOp::Union,
                lhs,
                rhs,
            } => {
                let l = self.match_expr(lhs, x.clone());
                let r = self.match_expr(rhs, x);
                binary(BinaryOp::Or, l, r)
            }
            ExprKind::ContextItem => fn_("exists", vec![x]),
            // An error in the predicate means no match (section 5.5.4).
            ExprKind::Filter { .. } if filter_on_context(p) => {
                pattern_try(fn_("exists", vec![replace_context(p.clone(), x)]))
            }
            ExprKind::Path { root, steps } if steps.is_empty() && *root == PathRoot::Root => {
                instance_of(x, KindTest::Document(None))
            }
            ExprKind::Path { root, steps }
                if steps.iter().all(|s| {
                    matches!(
                        &s.kind,
                        StepKind::Axis {
                            axis: Axis::Child | Axis::Attribute | Axis::Namespace,
                            ..
                        }
                    )
                }) =>
            {
                and(
                    instance_of(x.clone(), KindTest::AnyKind),
                    self.match_steps(*root, steps, x),
                )
            }
            _ => {
                // root(x)//(p) contains x. A pattern that starts at a
                // function call or variable (`key(...)//p`, `id(...)`,
                // `$v/p`) selects the same nodes from any context in the
                // tree, so it is evaluated once, from the root.
                let rooted = rooted_pattern(p);
                let mut candidates = ex(ExprKind::Path {
                    root: PathRoot::Relative,
                    steps: vec![
                        expr_step(fn_("root", vec![x.clone()])),
                        Step {
                            descendants: !rooted,
                            kind: StepKind::Expr(Box::new(p.clone())),
                            span: sp(),
                        },
                    ],
                });
                // A first step on the child axis also matches a root that
                // is not a document node, as `x` matches a parentless `x`
                // (section 5.5.3): that step is tried on the root itself.
                if let ExprKind::Path {
                    root: PathRoot::Relative,
                    steps,
                } = &p.kind
                    && !rooted
                    && let Some(Step {
                        kind:
                            StepKind::Axis {
                                axis: Axis::Child,
                                test,
                                predicates,
                            },
                        ..
                    }) = steps.first()
                {
                    let mut own = steps.clone();
                    own[0] = axis_step(Axis::SelfAxis, test.clone(), predicates.clone());
                    let r = self.fresh("root");
                    let from_root = if_(
                        instance_of(var(r.clone()), KindTest::Document(None)),
                        empty(),
                        ex(ExprKind::Path {
                            root: PathRoot::Relative,
                            steps: std::iter::once(expr_step(var(r.clone())))
                                .chain(own)
                                .collect(),
                        }),
                    );
                    candidates = let_(
                        r,
                        fn_("root", vec![x.clone()]),
                        binary(BinaryOp::Union, candidates, from_root),
                    );
                }
                and(
                    instance_of(x.clone(), KindTest::AnyKind),
                    pattern_try(fn_(
                        "exists",
                        vec![binary(BinaryOp::Intersect, candidates, x)],
                    )),
                )
            }
        }
    }

    /// Whether node `x` matches the path pattern `root steps`, whose steps
    /// are all on the child, attribute or namespace axis.
    fn match_steps(&mut self, root: PathRoot, steps: &[Step], x: Expr) -> Expr {
        use urdr_xq_syntax::ast::Axis;
        let Some((last, prefix)) = steps.split_last() else {
            return instance_of(x, KindTest::Document(None));
        };
        let StepKind::Axis {
            axis,
            test,
            predicates,
        } = &last.kind
        else {
            return false_();
        };
        let own = if predicates.is_empty() {
            step_test(*axis, test, &x)
        } else if predicates.iter().all(non_positional) {
            // No predicate depends on where x is among its siblings, so x
            // is tested on its own, not against all of them.
            and(
                step_test(*axis, test, &x),
                fn_(
                    "exists",
                    vec![ex(ExprKind::Path {
                        root: PathRoot::Relative,
                        steps: vec![
                            expr_step(x.clone()),
                            axis_step(Axis::SelfAxis, kind(KindTest::AnyKind), predicates.clone()),
                        ],
                    })],
                ),
            )
        } else {
            // x is among its parent's children (or attributes) that pass
            // the step with its predicates.
            let mut candidates = ex(ExprKind::Path {
                root: PathRoot::Relative,
                steps: vec![
                    expr_step(x.clone()),
                    axis_step(Axis::Parent, kind(KindTest::AnyKind), Vec::new()),
                    axis_step(*axis, test.clone(), predicates.clone()),
                ],
            });
            // A parentless node matches a single child step on its own
            // (section 5.5.3): `*[p]` matches an element with no parent
            // for which `self::*[p]` holds.
            if *axis == Axis::Child && prefix.is_empty() && root == PathRoot::Relative {
                let alone = ex(ExprKind::Path {
                    root: PathRoot::Relative,
                    steps: vec![
                        expr_step(x.clone()),
                        axis_step(Axis::SelfAxis, test.clone(), predicates.clone()),
                    ],
                });
                let parent = ex(ExprKind::Path {
                    root: PathRoot::Relative,
                    steps: vec![
                        expr_step(x.clone()),
                        axis_step(Axis::Parent, kind(KindTest::AnyKind), Vec::new()),
                    ],
                });
                candidates = if_(fn_("exists", vec![parent]), candidates, alone);
            }
            fn_(
                "exists",
                vec![binary(BinaryOp::Intersect, x.clone(), candidates)],
            )
        };
        // An error in a predicate means no match (section 5.5.4).
        let own = if predicates.is_empty() {
            own
        } else {
            pattern_try(own)
        };
        let parent = || {
            ex(ExprKind::Path {
                root: PathRoot::Relative,
                steps: vec![
                    expr_step(x.clone()),
                    axis_step(Axis::Parent, kind(KindTest::AnyKind), Vec::new()),
                ],
            })
        };
        let context = if prefix.is_empty() {
            match root {
                PathRoot::Relative => None,
                PathRoot::Root => Some(instance_of(parent(), KindTest::Document(None))),
                PathRoot::RootDescendants => Some(instance_of(
                    fn_("root", vec![x.clone()]),
                    KindTest::Document(None),
                )),
            }
        } else if last.descendants {
            let a = self.fresh("a");
            let inner = self.match_steps(root, prefix, var(a.clone()));
            Some(ex(ExprKind::Quantified {
                every: false,
                bindings: vec![(
                    a,
                    None,
                    ex(ExprKind::Path {
                        root: PathRoot::Relative,
                        steps: vec![
                            expr_step(x.clone()),
                            axis_step(Axis::Ancestor, kind(KindTest::AnyKind), Vec::new()),
                        ],
                    }),
                )],
                satisfies: Box::new(inner),
            }))
        } else {
            let a = self.fresh("p");
            let inner = self.match_steps(root, prefix, var(a.clone()));
            Some(ex(ExprKind::Quantified {
                every: false,
                bindings: vec![(a, None, parent())],
                satisfies: Box::new(inner),
            }))
        };
        match context {
            Some(c) => and(own, c),
            None => own,
        }
    }
}

/// Whether `x` passes a pattern step `axis::test` without predicates.
fn step_test(axis: urdr_xq_syntax::ast::Axis, test: &NodeTest, x: &Expr) -> Expr {
    use urdr_xq_syntax::ast::Axis;
    match (axis, test) {
        (Axis::Attribute, NodeTest::Name(nt)) => instance_of(
            x.clone(),
            KindTest::Attribute {
                name: Some(nt.clone()),
                ty: None,
            },
        ),
        (Axis::Attribute, NodeTest::Kind(KindTest::AnyKind)) => instance_of(
            x.clone(),
            KindTest::Attribute {
                name: None,
                ty: None,
            },
        ),
        (
            Axis::Attribute,
            NodeTest::Kind(k @ (KindTest::Attribute { .. } | KindTest::SchemaAttribute(_))),
        ) => instance_of(x.clone(), k.clone()),
        (Axis::Attribute, _) => false_(),
        // A namespace node's name is its prefix, in no namespace.
        (Axis::Namespace, test) => {
            let is_ns = instance_of(x.clone(), KindTest::NamespaceNode);
            let named = |local: &str| {
                and(
                    is_ns.clone(),
                    binary(
                        BinaryOp::ValEq,
                        fn_("local-name", vec![x.clone()]),
                        string(local),
                    ),
                )
            };
            match test {
                NodeTest::Name(NameTest::Any)
                | NodeTest::Kind(KindTest::AnyKind | KindTest::NamespaceNode) => is_ns.clone(),
                NodeTest::Name(NameTest::Uri(u)) if u.is_empty() => is_ns.clone(),
                NodeTest::Name(NameTest::Name(n)) if n.uri.as_deref().unwrap_or("").is_empty() => {
                    named(&n.local)
                }
                NodeTest::Name(NameTest::Local(l)) => named(l),
                _ => false_(),
            }
        }
        (Axis::Child, NodeTest::Kind(KindTest::AnyKind)) => fn_(
            "not",
            vec![binary(
                BinaryOp::Or,
                instance_of(
                    x.clone(),
                    KindTest::Attribute {
                        name: None,
                        ty: None,
                    },
                ),
                instance_of(x.clone(), KindTest::Document(None)),
            )],
        ),
        (
            Axis::Child,
            NodeTest::Kind(
                KindTest::Document(_) | KindTest::Attribute { .. } | KindTest::SchemaAttribute(_),
            ),
        ) => false_(),
        (_, NodeTest::Name(nt)) => instance_of(
            x.clone(),
            KindTest::Element {
                name: Some(nt.clone()),
                ty: None,
            },
        ),
        (_, NodeTest::Kind(k)) => instance_of(x.clone(), k.clone()),
    }
}

/// Whether a pattern predicate cannot depend on the position of the node
/// it filters: it calls neither `position()` nor `last()`, at any depth,
/// and its value is never a number.
fn non_positional(p: &Expr) -> bool {
    let mut positional = false;
    let mut q = p.clone();
    let _ = walk_exprs(&mut q, &mut |e| {
        if let ExprKind::FunctionCall { name, args } = &e.kind
            && args.is_empty()
            && matches!(name.local.as_str(), "position" | "last")
            && (name.uri.as_deref() == Some(FN_NS) || name.uri.is_none())
        {
            positional = true;
        }
        Ok(())
    });
    !positional && never_numeric(p)
}

/// Whether the value of `e` is never a number: booleans, strings and
/// nodes only.
fn never_numeric(e: &Expr) -> bool {
    use BinaryOp::*;
    match &e.kind {
        ExprKind::Literal(Literal::String(_))
        | ExprKind::Quantified { .. }
        | ExprKind::InstanceOf(..)
        | ExprKind::CastableAs(..) => true,
        ExprKind::Binary { op, .. } => matches!(
            op,
            Or | And
                | GenEq
                | GenNe
                | GenLt
                | GenLe
                | GenGt
                | GenGe
                | ValEq
                | ValNe
                | ValLt
                | ValLe
                | ValGt
                | ValGe
                | Is
                | Precedes
                | Follows
                | Union
                | Intersect
                | Except
        ),
        ExprKind::Path { steps, .. } => steps
            .last()
            .is_some_and(|s| matches!(s.kind, StepKind::Axis { .. })),
        ExprKind::FunctionCall { name, .. } => {
            (name.uri.as_deref() == Some(FN_NS) || (name.uri.is_none() && name.prefix.is_none()))
                && matches!(
                    name.local.as_str(),
                    "not"
                        | "exists"
                        | "empty"
                        | "boolean"
                        | "true"
                        | "false"
                        | "contains"
                        | "starts-with"
                        | "ends-with"
                        | "matches"
                        | "lang"
                        | "deep-equal"
                        | "has-children"
                )
        }
        ExprKind::Sequence(v) if v.len() == 1 => never_numeric(&v[0]),
        _ => false,
    }
}

/// Whether `p` is `.[...]`, possibly with several predicates.
fn filter_on_context(p: &Expr) -> bool {
    match &p.kind {
        ExprKind::Filter { base, .. } => {
            matches!(base.kind, ExprKind::ContextItem) || filter_on_context(base)
        }
        _ => false,
    }
}

/// `p` with its innermost base `.` replaced by `x`.
fn replace_context(p: Expr, x: Expr) -> Expr {
    match p.kind {
        ExprKind::Filter { base, predicate } => ex(ExprKind::Filter {
            base: Box::new(replace_context(*base, x)),
            predicate,
        }),
        ExprKind::ContextItem => x,
        other => ex(other),
    }
}

/// The fixed value of an attribute value template, if it has no
/// expressions.
fn avt_text(e: &XslElement, attr: &str) -> Option<String> {
    match e.attr(attr).map(|a| &a.value) {
        Some(Value::Avt(parts)) => {
            let mut s = String::new();
            for p in parts {
                match p {
                    AvtPart::Text(t) => s.push_str(t),
                    AvtPart::Expr(_) => return None,
                }
            }
            Some(s)
        }
        Some(Value::Text(t)) => Some(t.clone()),
        _ => None,
    }
}

/// `body`, evaluated through `urdr:guard` with the key `key` (a string):
/// evaluating it again with the same key in the course of evaluating it
/// raises `code` (a circularity, such as `XTDE0640` or `XTDE3400`)
/// instead of recursing without end.
fn guarded(key: Expr, code: &str, body: Expr) -> Result<Expr> {
    parse_template(
        &format!(
            "Q{{{}}}guard($Q{{{GEN_NS}}}_key, '{code}', function() {{ $Q{{{GEN_NS}}}_body }})",
            urdr_xq_functions::URDR_NAMESPACE,
        ),
        vec![("_key", key), ("_body", body)],
    )
}

fn error_call(code: &str, message: &str) -> Expr {
    fn_(
        "error",
        vec![
            fn_(
                "QName",
                vec![string(crate::names::ERR_NS), string(&format!("err:{code}"))],
            ),
            string(message),
        ],
    )
}

impl Gen<'_> {
    /// An attribute holding an expression, prepared to run.
    fn x(&mut self, e: &XslElement, attr: &str) -> Result<Option<Expr>> {
        self.names = e.settings.names.clone();
        self.package = e.settings.package;
        self.compat = e.settings.backwards_compatible() || e.settings.forwards_compatible();
        self.collation = e.settings.default_collation.clone();
        self.base_uri.clone_from(&e.settings.base_uri);
        Ok(expr_attr(e, attr)?.map(|x| {
            let x = self.prepare(x);
            self.compat(&e.settings, x)
        }))
    }

    /// `x` in XPath 1.0 compatibility mode or out of it, when the
    /// `[xsl:]version` in effect at the element differs from the
    /// stylesheet's, which the transformation runs with (section 3.9).
    fn compat(&self, settings: &crate::compile::Settings, x: Expr) -> Expr {
        let on = settings.backwards_compatible();
        if on == self.s.settings.backwards_compatible() {
            return x;
        }
        ex(ExprKind::Extension {
            pragmas: vec![urdr_xq_syntax::ast::Pragma {
                name: name(urdr_xq_functions::URDR_NAMESPACE, "xpath1-compatibility"),
                contents: if on { "yes" } else { "no" }.to_owned(),
            }],
            body: Some(Box::new(x)),
        })
    }

    /// The value of an attribute value template as a string.
    ///
    /// Each expression's value is made into a string as simple content
    /// with a space between items (section 5.6), so adjacent text nodes
    /// join without one; an expression that plainly gives no text node
    /// skips the check for them. With XSLT 1.0 behaviour (`backwards`)
    /// only the first item of the atomized value is used (section
    /// 5.6.1).
    fn avt(&mut self, parts: &[AvtPart], backwards: bool) -> Expr {
        let mut items = Vec::new();
        for p in parts {
            match p {
                AvtPart::Text(t) => items.push(string(t)),
                AvtPart::Expr(x) => {
                    let textless = gives_no_text_nodes(x);
                    let x = self.prepare(x.clone());
                    items.push(if backwards {
                        fn_("string", vec![fn_("head", vec![fn_("data", vec![x])])])
                    } else if textless {
                        joined(x, " ")
                    } else {
                        simple_content(x, string(" "))
                    });
                }
            }
        }
        match items.len() {
            0 => string(""),
            1 => items.pop().unwrap_or_else(|| string("")),
            _ => fn_("string-join", vec![seq(items), string("")]),
        }
    }

    /// A text value template: as [`Gen::avt`], but each expression's
    /// value is made into a string as simple content (section 5.6.2),
    /// so adjacent text nodes join without a space.
    fn tvt(&mut self, parts: &[AvtPart]) -> Expr {
        let mut items = Vec::new();
        for p in parts {
            match p {
                AvtPart::Text(t) => items.push(string(t)),
                AvtPart::Expr(x) => {
                    let x = self.prepare(x.clone());
                    items.push(simple_content(x, string(" ")));
                }
            }
        }
        match items.len() {
            0 => string(""),
            1 => items.pop().unwrap_or_else(|| string("")),
            _ => fn_("string-join", vec![seq(items), string("")]),
        }
    }

    fn avt_attr(&mut self, e: &XslElement, attr: &str) -> Result<Option<Expr>> {
        match e.attr(attr).map(|a| &a.value) {
            Some(Value::Avt(parts)) => {
                let v = self.avt(parts, e.settings.backwards_compatible());
                Ok(Some(self.compat(&e.settings, v)))
            }
            Some(Value::Text(t)) => Ok(Some(string(t))),
            Some(Value::Deferred(error)) => Err(error.clone()),
            _ => Ok(None),
        }
    }

    /// A sequence constructor.
    fn constructor(&mut self, instrs: &[&Instr]) -> Result<Expr> {
        if instrs.iter().any(|i| conditional(i).is_some()) {
            return self.conditional_constructor(instrs);
        }
        let mut out = Vec::new();
        for (k, i) in instrs.iter().enumerate() {
            if let Instr::Xsl(x) = i
                && x.name == "variable"
            {
                let n = qname_of(x, "name").unwrap_or_default();
                let value = self.variable_value(x)?;
                let value = self.placed_at(coerce(value, type_attr(x).as_ref(), "XTTE0570"), x.pos);
                let mut rest = self.constructor(&instrs[k + 1..])?;
                let v = name(&n.0, &n.1);
                // A variable nothing refers to is not evaluated, as XPath
                // 3.1 section 2.3.4 allows for values a result does not
                // need, so a circularity through it is no error.
                let mut used = false;
                let _ = walk_exprs(&mut rest, &mut |x| {
                    if let ExprKind::VarRef(r) = &x.kind {
                        used |= r.uri == v.uri && r.local == v.local;
                    }
                    Ok(())
                });
                // Its expression stays, never evaluated, for the static
                // errors it may hold.
                out.push(if used {
                    let_(v, value, rest)
                } else {
                    seq(vec![if_(false_(), value, empty()), rest])
                });
                return Ok(seq(out));
            }
            out.push(self.instruction(i)?);
        }
        Ok(seq(out))
    }

    /// The sequence constructor of an `xsl:try` with
    /// `rollback-output="no"` (section 8.3.1; decision
    /// `try-without-rollback`): what an instruction delivers is written
    /// when the instruction ends, and an error that comes after
    /// something was written cannot be caught by this `xsl:try`
    /// ([`uncaught_after`]). `written` is the variable that says whether
    /// the instructions before `instrs` wrote anything, absent before the
    /// first; `fin` says whether the `xsl:try` runs in final output
    /// state; `caught` are the name tests of its `xsl:catch` children.
    fn committed_constructor(
        &mut self,
        instrs: &[&Instr],
        written: Option<&Name>,
        fin: &Name,
        caught: &[NameTest],
    ) -> Result<Expr> {
        let Some((first, rest)) = instrs.split_first() else {
            return Ok(empty());
        };
        if let Instr::Xsl(x) = first
            && x.name == "variable"
        {
            // As in [`Gen::constructor`]: a variable nothing refers to is
            // not evaluated.
            let n = qname_of(x, "name").unwrap_or_default();
            let value = self.variable_value(x)?;
            let value = self.placed_at(coerce(value, type_attr(x).as_ref(), "XTTE0570"), x.pos);
            let value = uncaught_after(written, value, caught)?;
            let mut rest = self.committed_constructor(rest, written, fin, caught)?;
            let v = name(&n.0, &n.1);
            let mut used = false;
            let _ = walk_exprs(&mut rest, &mut |x| {
                if let ExprKind::VarRef(r) = &x.kind {
                    used |= r.uri == v.uri && r.local == v.local;
                }
                Ok(())
            });
            return Ok(if used {
                let_(v, value, rest)
            } else {
                seq(vec![if_(false_(), value, empty()), rest])
            });
        }
        let e = uncaught_after(written, self.instruction(first)?, caught)?;
        if rest.is_empty() {
            return Ok(e);
        }
        let part = self.fresh("part");
        let now = self.fresh("written");
        let wrote = fn_("exists", vec![var(part.clone())]);
        let wrote = match written {
            Some(before) => binary(BinaryOp::Or, var(before.clone()), wrote),
            None => binary(BinaryOp::And, var(fin.clone()), wrote),
        };
        let rest = self.committed_constructor(rest, Some(&now), fin, caught)?;
        Ok(let_(
            part.clone(),
            e,
            let_(now, wrote, seq(vec![var(part), rest])),
        ))
    }

    /// A sequence constructor with `xsl:on-empty` or `xsl:on-non-empty`
    /// (XSLT 3.0, section 8.4). The ordinary instructions are bound to
    /// variables in order, with the local variables between them; then
    /// `$non-vacuous` says whether any of them gave an item that is not
    /// vacuous. If so, the result is the ordinary results with those of
    /// `xsl:on-non-empty` in their places; if not, it is the result of
    /// `xsl:on-empty`, or else the (vacuous) ordinary results.
    fn conditional_constructor(&mut self, instrs: &[&Instr]) -> Result<Expr> {
        enum Part {
            Ordinary(Name),
            /// The expression, and how many clauses come before it.
            NonEmpty(Expr, usize),
            Empty(Expr),
        }
        let mut clauses = Vec::new();
        let mut parts = Vec::new();
        // Variables bound so far, to see whether an `xsl:on-non-empty`
        // evaluated at the end would see a later variable of the same
        // name in place of the one in scope where it stands.
        let mut later: Vec<Vec<Name>> = Vec::new();
        for i in instrs {
            match (i, conditional(i)) {
                (Instr::Xsl(x), Some(kind)) => {
                    let value = match self.x(x, "select")? {
                        Some(s) => s,
                        None => self.constructor(&body(x))?,
                    };
                    if kind == "on-empty" {
                        parts.push(Part::Empty(value));
                    } else {
                        later.push(Vec::new());
                        parts.push(Part::NonEmpty(value, clauses.len()));
                    }
                }
                (Instr::Xsl(x), None) if x.name == "variable" => {
                    let n = qname_of(x, "name").unwrap_or_default();
                    let value = self.variable_value(x)?;
                    let value =
                        self.placed_at(coerce(value, type_attr(x).as_ref(), "XTTE0570"), x.pos);
                    let v = name(&n.0, &n.1);
                    for l in &mut later {
                        l.push(v.clone());
                    }
                    clauses.push(Clause::Let(vec![LetBinding {
                        var: v,
                        ty: None,
                        expr: value,
                    }]));
                }
                _ => {
                    let v = self.fresh("ordinary");
                    let e = self.instruction(i)?;
                    clauses.push(Clause::Let(vec![LetBinding {
                        var: v.clone(),
                        ty: None,
                        expr: e,
                    }]));
                    parts.push(Part::Ordinary(v));
                }
            }
        }
        // An `xsl:on-non-empty` that refers to a variable bound again
        // after it is evaluated in its place instead, and dropped when
        // it is not needed.
        let mut early = Vec::new();
        let mut k = 0;
        for p in &mut parts {
            if let Part::NonEmpty(e, at) = p {
                let rebound = &later[k];
                k += 1;
                let mut clash = false;
                var_refs(e, &mut |n| {
                    clash |= rebound.iter().any(|r| r.uri == n.uri && r.local == n.local);
                });
                if clash {
                    let v = self.fresh("on-non-empty");
                    let value = std::mem::replace(e, var(v.clone()));
                    early.push((*at, v, value));
                }
            }
        }
        // Bound where it stands, among the clauses before it; inserted
        // from the last so the earlier places stay right.
        for (at, v, value) in early.into_iter().rev() {
            clauses.insert(
                at,
                Clause::Let(vec![LetBinding {
                    var: v,
                    ty: None,
                    expr: value,
                }]),
            );
        }
        let ordinary: Vec<Expr> = parts
            .iter()
            .filter_map(|p| match p {
                Part::Ordinary(v) => Some(var(v.clone())),
                _ => None,
            })
            .collect();
        let flag = self.fresh("non-vacuous");
        let test = parse_template(
            "not(every $y in (for $x in $Q{urn:urdr:xslt}_r return \
               if ($x instance of array(*)) then array:flatten($x) else $x) satisfies \
               (typeswitch ($y) \
                  case text() return string-length($y) eq 0 \
                  case document-node() return empty($y/node()) \
                  case xs:anyAtomicType return string($y) eq '' \
                  default return false()))",
            vec![("_r", seq(ordinary.clone()))],
        )?;
        clauses.push(Clause::Let(vec![LetBinding {
            var: flag.clone(),
            ty: None,
            expr: test,
        }]));
        let mut when_full = Vec::new();
        let mut on_empty = None;
        for p in parts {
            match p {
                Part::Ordinary(v) => when_full.push(var(v)),
                Part::NonEmpty(e, _) => when_full.push(e),
                Part::Empty(e) => on_empty = Some(e),
            }
        }
        let otherwise = on_empty.unwrap_or_else(|| seq(ordinary));
        Ok(ex(ExprKind::Flwor {
            clauses,
            ret: Box::new(if_(var(flag), seq(when_full), otherwise)),
        }))
    }

    fn instruction(&mut self, i: &Instr) -> Result<Expr> {
        let (base, pos) = match i {
            Instr::Literal(l) => (l.settings.base_uri.clone(), l.pos),
            Instr::Xsl(x) => (x.settings.base_uri.clone(), x.pos),
            Instr::Unknown(u) => (String::new(), u.pos),
            Instr::Text(_, pos) | Instr::TextTemplate(_, pos) => (String::new(), *pos),
        };
        let mut e = self.with_base(&base, |g| g.instruction_here(i))?;
        self.placed(&mut e, pos);
        Ok(e)
    }

    /// `e`, [`Gen::placed`] at `pos`.
    fn placed_at(&mut self, mut e: Expr, pos: Pos) -> Expr {
        self.placed(&mut e, pos);
        e
    }

    /// Marks the code generated for the instruction at `pos` as its code,
    /// so that an error it raises can be reported there (`$err:module`
    /// and `$err:line-number` in `xsl:catch`).
    fn placed(&mut self, e: &mut Expr, pos: Pos) {
        if e.span != sp() {
            return;
        }
        let at = self
            .s
            .xpath
            .past()
            .saturating_add(u32::try_from(self.places.len()).unwrap_or(u32::MAX));
        self.places.push(pos);
        stamp(e, Span { start: at, end: at });
    }

    /// What `f` generates, run with the static base URI `base` (section
    /// 5.1.1: an `xml:base` in the stylesheet changes it for the elements
    /// within), which nodes constructed in it get.
    fn with_base(&mut self, base: &str, f: impl FnOnce(&mut Self) -> Result<Expr>) -> Result<Expr> {
        if base.is_empty() || base == self.running_base {
            return f(self);
        }
        let outer = std::mem::replace(&mut self.running_base, base.to_owned());
        let e = f(self);
        self.running_base = outer;
        Ok(ex(ExprKind::Extension {
            pragmas: vec![urdr_xq_syntax::ast::Pragma {
                name: name(urdr_xq_functions::URDR_NAMESPACE, "static-base-uri"),
                contents: base.to_owned(),
            }],
            body: Some(Box::new(e?)),
        }))
    }

    fn instruction_here(&mut self, i: &Instr) -> Result<Expr> {
        match i {
            Instr::Text(t, _) => Ok(ex(ExprKind::CompText(Some(Box::new(string(t)))))),
            Instr::TextTemplate(parts, _) => {
                let v = self.tvt(parts);
                Ok(ex(ExprKind::CompText(Some(Box::new(v)))))
            }
            Instr::Literal(l) => self.literal(l),
            Instr::Unknown(u) => {
                if u.fallbacks.is_empty() {
                    Ok(error_call(
                        "XTDE1450",
                        &format!(
                            "{} is not an instruction this processor knows",
                            u.name.local
                        ),
                    ))
                } else {
                    // The content of each xsl:fallback, in order.
                    let f: Vec<&Instr> = u
                        .fallbacks
                        .iter()
                        .flat_map(|i| match i {
                            Instr::Xsl(x) if x.name == "fallback" => x.children.iter().collect(),
                            other => vec![other],
                        })
                        .collect();
                    self.constructor(&f)
                }
            }
            Instr::Xsl(x) => self.xsl(x),
        }
    }

    /// The text node `xsl:text` or `xsl:value-of` makes. With
    /// `disable-output-escaping="yes"` it is marked to be serialized
    /// without escaping (`urdr:unescaped-text`), unless the stylesheet
    /// ignores the attribute or the instruction runs in temporary output
    /// state, where the attribute has no effect (section 20.2): known here
    /// inside variables and functions, and from the tunnel map in a
    /// template, as for `xsl:result-document`.
    fn text_node(&mut self, x: &XslElement, value: Expr) -> Expr {
        let disabled = matches!(
            x.text("disable-output-escaping").map(str::trim),
            Some("yes" | "true" | "1")
        );
        let plain = |v: Expr| ex(ExprKind::CompText(Some(Box::new(v))));
        if !disabled || self.s.ignore_disable_output_escaping || self.temporary || !self.in_template
        {
            return plain(value);
        }
        let v = self.fresh("text");
        let unescaped = call(
            urdr_xq_functions::URDR_NAMESPACE,
            "unescaped-text",
            vec![var(v.clone())],
        );
        let temporary = call(
            MAP_NS,
            "contains",
            vec![gvar("tunnel"), string(TEMPORARY_KEY)],
        );
        let_(v.clone(), value, if_(temporary, plain(var(v)), unescaped))
    }

    /// What `xsl:copy` makes of a context item that is neither an element
    /// nor a document node: a copy of any other node, and the item itself
    /// when it is an atomic value or a function. Where the node goes
    /// straight into a node being constructed, that constructor makes
    /// the copy, as for `xsl:copy-of`; where it may be delivered as it
    /// is (see `raw_result`, and [`COPIES_KEY`] at run time), the copy
    /// is made here.
    fn copied_item(&self, x: &XslElement, validation: &Validation) -> Result<Expr> {
        let dot = || ex(ExprKind::ContextItem);
        let copy = copy_nodes(dot(), true)?;
        Ok(if *validation != Validation::Strip {
            copy
        } else if self.temporary || x.settings.default_validation.as_deref() == Some("preserve") {
            // The enclosing constructor may keep types, so the copy loses
            // its own here.
            construction(true, copy)
        } else if self.raw_result || !self.in_template {
            copy
        } else {
            if_(delivers_nodes(), copy, dot())
        })
    }

    fn literal(&mut self, l: &LiteralElement) -> Result<Expr> {
        self.names = l.settings.names.clone();
        self.package = l.settings.package;
        self.compat = l.settings.backwards_compatible() || l.settings.forwards_compatible();
        self.collation = l.settings.default_collation.clone();
        self.base_uri.clone_from(&l.settings.base_uri);
        let mut content = Vec::new();
        let excluded = &l.settings.excluded_namespaces;
        let aliases = self
            .aliases
            .get(&l.settings.package)
            .cloned()
            .unwrap_or_default();
        let alias = |uri: &str| aliases.iter().find(|(f, _, _)| f == uri).cloned();
        for (p, u) in l.settings.names.namespaces.iter() {
            // A namespace with an alias is replaced by its result
            // namespace.
            if let Some((_, to, prefix)) = alias(u) {
                if !to.is_empty() {
                    content.push(ex(ExprKind::CompNamespace(
                        CompName::Name(name("", prefix.as_deref().unwrap_or(""))),
                        Some(Box::new(string(&to))),
                    )));
                }
                continue;
            }
            // The default namespace is a namespace node too, unless the
            // element's name is unprefixed (namespace fixup binds it).
            let unprefixed = l.name.prefix.as_deref().unwrap_or("").is_empty();
            if (p.is_empty() && (unprefixed || u.is_empty())) || p == "xml" || u == XSLT_NS {
                continue;
            }
            // A namespace node for the target namespace of an alias is
            // copied even when the namespace is excluded (section 11.1.4).
            let target = aliases.iter().any(|(_, to, _)| to == u);
            if !target && (excluded.contains(u) || l.settings.extension_namespaces.contains(u)) {
                continue;
            }
            content.push(ex(ExprKind::CompNamespace(
                CompName::Name(name("", p)),
                Some(Box::new(string(u))),
            )));
        }
        let mut sets = false;
        for (attr, value) in &l.xsl_attrs {
            if attr == "use-attribute-sets" && !value.trim().is_empty() {
                let e = XslElement {
                    name: "use-attribute-sets",
                    attrs: Vec::new(),
                    children: Vec::new(),
                    pos: l.pos,
                    settings: std::sync::Arc::clone(&l.settings),
                };
                content.push(self.use_attribute_sets(&e, Some(value))?);
                sets = true;
            }
        }
        // The name of the element or of an attribute, with its alias.
        // An attribute without a prefix is in no namespace, never an
        // alias's.
        let aliased = |n: &crate::tree::XName, attribute: bool| match alias(&n.uri)
            .filter(|_| !(attribute && n.uri.is_empty()))
        {
            Some((_, to, _)) if to.is_empty() => Name {
                prefix: None,
                uri: Some(String::new()),
                local: n.local.clone(),
                span: sp(),
            },
            Some((_, to, prefix)) => Name {
                prefix,
                uri: Some(to),
                local: n.local.clone(),
                span: sp(),
            },
            None => Name {
                prefix: n.prefix.clone(),
                uri: Some(n.uri.clone()),
                local: n.local.clone(),
                span: sp(),
            },
        };
        // Two attributes an alias gives the same name (the erratum for
        // bug 30400).
        let mut attribute_names: Vec<(String, String)> = Vec::new();
        for (n, ..) in &l.attrs {
            let a = aliased(n, true);
            let key = (a.uri.unwrap_or_default(), a.local);
            if attribute_names.contains(&key) {
                return Err(XsltError::new(
                    "XTSE0813",
                    format!(
                        "xsl:namespace-alias gives two attributes of the element the name {}",
                        key.1
                    ),
                )
                .at(Some(self.s.sources.location(l.pos))));
            }
            attribute_names.push(key);
        }
        for (n, parts, _) in &l.attrs {
            let v = self.avt(parts, l.settings.backwards_compatible());
            // `xsl:version` on the element itself sets the mode its
            // attribute value templates run in.
            let v = self.compat(&l.settings, v);
            content.push(ex(ExprKind::CompAttribute(
                CompName::Name(aliased(n, true)),
                Some(Box::new(v)),
            )));
        }
        let children: Vec<&Instr> = l.children.iter().collect();
        let raw = std::mem::replace(&mut self.raw_result, false);
        let built = self.constructor(&children);
        self.raw_result = raw;
        content.push(built?);
        let mut content = seq(content);
        if sets || makes_attributes(&children) {
            content = attributes_first(content);
        }
        let inherit = !l
            .xsl_attrs
            .iter()
            .any(|(a, v)| a == "inherit-namespaces" && matches!(v.trim(), "no" | "false" | "0"));
        let element_name = aliased(&l.name, false);
        let attr = |a: &str| {
            l.xsl_attrs
                .iter()
                .find(|(n, _)| n == a)
                .map(|(_, v)| v.as_str())
        };
        let validation = Validation::of(
            attr("validation"),
            attr("type"),
            l.settings.default_validation.as_deref(),
            &l.settings.names,
            self.s.schema.as_ref(),
        )?;
        let content = validation.content(content);
        let v = self.fresh("content");
        validation.apply(inheriting(v, inherit, content, |c| {
            ex(ExprKind::CompElement(
                CompName::Name(element_name),
                Some(Box::new(c)),
            ))
        }))
    }

    /// `$gen:select`, the initial match selection, when mode `i` is the
    /// initial mode: only the accumulators its declaration names apply to
    /// the trees of its nodes (section 18.2.2).
    fn initial_selection(&self, i: usize) -> Expr {
        let d = self.modes[i]
            .1
            .declaration
            .map(|k| &self.s.declarations[k].element);
        self.use_accumulators(gvar("select"), d)
    }

    /// `items`, after `urdr:use-accumulators` has made only the
    /// accumulators that `x` (an `xsl:source-document`, `xsl:merge-source`
    /// or `xsl:mode`) names in `use-accumulators` applicable to their
    /// trees (section 18.2.2): none when `x` is `None` or names none, all
    /// for `#all`. This processor reads a streamed document whole, so an
    /// accumulator not declared streamable applies to it too, as the
    /// specification allows (`XTDE3362` is optional there).
    fn use_accumulators(&self, items: Expr, x: Option<&XslElement>) -> Expr {
        let text = x.and_then(|x| x.text("use-accumulators")).unwrap_or("");
        let tokens: Vec<&str> = text.split_whitespace().collect();
        let all = tokens.contains(&"#all");
        let named: Vec<String> = match x {
            Some(x) => tokens
                .iter()
                .filter_map(|t| resolve_qname(t, &x.settings.names, None).ok())
                .map(|q| format!("Q{{{}}}{}", q.uri, q.local))
                .collect(),
            None => Vec::new(),
        };
        let names = self
            .accumulators
            .iter()
            .filter(|(k, _)| all || named.contains(k))
            .map(|(k, _)| string(k))
            .collect();
        call(
            urdr_xq_functions::URDR_NAMESPACE,
            "use-accumulators",
            vec![items, seq(names)],
        )
    }

    /// `docs`, the documents `xsl:source-document` or `xsl:merge-source`
    /// `x` reads, annotated as its `validation` or `type` attribute says;
    /// without them the documents are used as they are.
    fn validate_sources(&self, x: &XslElement, docs: Expr) -> Result<Expr> {
        if x.text("validation").is_none() && x.text("type").is_none() {
            return Ok(docs);
        }
        Validation::of(
            x.text("validation"),
            x.text("type"),
            None,
            &x.settings.names,
            self.s.schema.as_ref(),
        )?
        .apply(docs)
    }

    /// The effective validation of instruction `x` (section 25.4).
    fn validation(&self, x: &XslElement) -> Result<Validation> {
        Validation::of(
            x.text("validation"),
            x.text("type"),
            x.settings.default_validation.as_deref(),
            &x.settings.names,
            self.s.schema.as_ref(),
        )
    }

    /// A QName computed from the lexical name `lexical`, resolved against
    /// the namespaces in scope of `e` (`namespace` given: in it). For an
    /// element (`use_default`) an invalid name is `XTDE0820` and an
    /// undeclared prefix `XTDE0830`; for an attribute `XTDE0850`,
    /// `XTDE0860`, and `xmlns` without a namespace is `XTDE0855`. The
    /// prefix `xmlns` is never kept: with a `namespace` the name is made
    /// without it, and the result gets a prefix of its own.
    fn computed_name(
        &mut self,
        e: &XslElement,
        lexical: Expr,
        namespace: Option<Expr>,
        use_default: bool,
    ) -> Expr {
        if let Some(q) = fixed_name(e, &lexical, namespace.as_ref(), use_default) {
            return q;
        }
        let entries = e
            .settings
            .names
            .namespaces
            .iter()
            .filter(|(p, _)| use_default || !p.is_empty())
            .map(|(p, u)| (string(p), string(u)))
            .collect();
        let (invalid, undeclared, reserved) = if use_default {
            ("XTDE0820", "XTDE0830", "XTDE0835")
        } else {
            ("XTDE0850", "XTDE0860", "XTDE0865")
        };
        let given = namespace.is_some();
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        let (l, p, n, u) = (g("l"), g("p"), g("n"), g("u"));
        let xs = crate::names::XS_NS;
        let err = |code: &str, msg: &str| {
            format!("error(QName('http://www.w3.org/2005/xqt-errors', 'err:{code}'), {msg})")
        };
        let xmlns = if use_default || given {
            String::new()
        } else {
            format!(
                "else if ({l} eq 'xmlns') then {} ",
                err("XTDE0855", "'xmlns cannot name an attribute'")
            )
        };
        let uri = if given {
            g("_ns")
        } else {
            format!("{}({p})", g("_map"))
        };
        let bad = err(
            invalid,
            &format!("'''' || {l} || ''' is not a valid QName'"),
        );
        let undeclared = err(
            undeclared,
            &format!("'the prefix ''' || {p} || ''' is not declared'"),
        );
        // A name with no prefix, the usual case, is checked and made in
        // one step each. Without a `namespace` its namespace is known
        // here: the default namespace for an element, none for an
        // attribute.
        let reserved_err = err(reserved, "'the xmlns namespace cannot hold names'");
        let unprefixed = if given {
            Some(format!(
                "let {u} := {uri} return \
                 if ({u} eq 'http://www.w3.org/2000/xmlns/') then {reserved_err} \
                 else QName({u}, {l})"
            ))
        } else {
            let default = e
                .settings
                .names
                .namespaces
                .iter()
                .find(|(q, _)| use_default && q.is_empty())
                .map(|(_, u)| u.to_string());
            match default.as_deref() {
                Some("http://www.w3.org/2000/xmlns/") => None,
                Some(u) => Some(format!("QName({}, {l})", quote(u))),
                None if use_default => Some(format!("QName((), {l})")),
                None => Some(format!(
                    "if ({l} eq 'xmlns') then {} else QName((), {l})",
                    err("XTDE0855", "'xmlns cannot name an attribute'")
                )),
            }
        };
        let short = unprefixed.map_or_else(String::new, |q| {
            format!("if ({l} castable as Q{{{xs}}}NCName) then {q} else ")
        });
        let text = format!(
            "let {l} := normalize-space({lex}) return {short}\
             let {p} := if (contains({l}, ':')) then substring-before({l}, ':') else '' \
             let {n} := if (contains({l}, ':')) then substring-after({l}, ':') else {l} \
             return if (not({n} castable as Q{{{xs}}}NCName) \
                        or not({p} eq '' or {p} castable as Q{{{xs}}}NCName) \
                        or (contains({l}, ':') and {p} eq '')) \
                    then {bad} {xmlns}\
                    else let {u} := {uri} return \
                      if (empty({u}) and {p} ne '') then {undeclared} \
                      else if ({u} eq 'http://www.w3.org/2000/xmlns/') then {reserved_err} \
                      else QName({u}, if (string({u}) eq '' or {p} eq 'xmlns') then {n} else {l})",
            lex = g("_lex"),
        );
        let mut holes = vec![("_lex", lexical), ("_map", ex(ExprKind::Map(entries)))];
        if let Some(ns) = namespace {
            holes.push(("_ns", ns));
        }
        parse_template(&text, holes).unwrap_or_else(|_| empty())
    }

    fn params_map(&mut self, e: &XslElement, tunnel: bool) -> Result<Expr> {
        let mut entries = Vec::new();
        for w in children(e, "with-param") {
            if yes(w, "tunnel") != tunnel {
                continue;
            }
            let n = qname_of(w, "name").unwrap_or_default();
            let v = self.variable_value(w)?;
            entries.push((param_key(&n), coerce(v, type_attr(w).as_ref(), "XTTE0590")));
        }
        let own_empty = entries.is_empty();
        let own = map_of(entries);
        Ok(if tunnel {
            // Templates called in temporary output state (from the
            // content of a variable, a function, a key...) run in it too.
            let temporary = map_of(temporary_state());
            let inherited = if self.in_template && self.temporary {
                // A tunnel map that is in temporary output state already
                // (the template was itself called in it) is passed on as
                // it is: the entry that says so is only ever set with
                // the others of that state, and with no output URI.
                if_(
                    call(
                        MAP_NS,
                        "contains",
                        vec![gvar("tunnel"), string(TEMPORARY_KEY)],
                    ),
                    gvar("tunnel"),
                    call(
                        MAP_NS,
                        "merge",
                        vec![seq(vec![
                            call(MAP_NS, "remove", vec![gvar("tunnel"), string(OUTPUT_KEY)]),
                            temporary,
                        ])],
                    ),
                )
            } else if self.in_template {
                gvar("tunnel")
            } else {
                temporary
            };
            if own_empty {
                return Ok(inherited);
            }
            call(
                MAP_NS,
                "merge",
                vec![
                    seq(vec![inherited, own]),
                    map_of(vec![("duplicates".into(), string("use-last"))]),
                ],
            )
        } else {
            own
        })
    }

    /// `select` sorted by the `xsl:sort` children of `e`.
    fn sorted(&mut self, e: &XslElement, select: Expr) -> Result<Expr> {
        if children(e, "sort").next().is_none() {
            return Ok(select);
        }
        let item = self.fresh("item");
        // A sort key sees the item's position in the input and the input's
        // size (section 13.1.2).
        let (pos, last, all) = (self.fresh("pos"), self.fresh("last"), self.fresh("all"));
        self.sort_focus = Some((pos.clone(), last.clone()));
        let specs = self.sort_specs(e, &var(item.clone()));
        self.sort_focus = None;
        let (specs, computed) = specs?;
        Ok(lets(
            computed,
            let_(
                all.clone(),
                select,
                let_(
                    last,
                    fn_("count", vec![var(all.clone())]),
                    ex(ExprKind::Flwor {
                        clauses: vec![
                            Clause::For(vec![ForBinding {
                                var: item.clone(),
                                ty: None,
                                allowing_empty: false,
                                position: Some(pos),
                                expr: var(all),
                            }]),
                            Clause::OrderBy {
                                stable: true,
                                specs,
                            },
                        ],
                        ret: Box::new(var(item)),
                    }),
                ),
            ),
        ))
    }

    /// The `order by` specs of the `xsl:sort` children of `e`, with each
    /// sort key evaluated with `item` as the context item, and the
    /// variables they use for the attribute value templates of `order`,
    /// `data-type` and `collation`. Those are evaluated once, with the
    /// focus of the sorting instruction (section 13.1.1), so the caller
    /// binds them around the whole instruction ([`lets`]).
    fn sort_specs(&mut self, e: &XslElement, item: &Expr) -> Result<(Vec<OrderSpec>, Bindings)> {
        let mut specs = Vec::new();
        let mut lets = Vec::new();
        for s in children(e, "sort") {
            // The key: `select`, else the content, else the item.
            let content = body(s);
            let key = match self.x(s, "select")? {
                Some(sel) => sel,
                None if !content.is_empty() => self.temporary_constructor(&content)?,
                None => ex(ExprKind::ContextItem),
            };
            // A sort key of more than one item is XTTE1020 (section
            // 13.1.2); with XSLT 1.0 behaviour, the first item is the key.
            let key = if s.settings.backwards_compatible() {
                parse_template(&format!("data($Q{{{GEN_NS}}}_key)[1]"), vec![("_key", key)])?
            } else {
                parse_template(
                    &format!(
                        "let $Q{{{GEN_NS}}}k := data($Q{{{GEN_NS}}}_key) return \
                         if (count($Q{{{GEN_NS}}}k) gt 1) then error(QName('{ERR_NS}', 'err:XTTE1020'), \
                           'a sort key has more than one item') else $Q{{{GEN_NS}}}k"
                    ),
                    vec![("_key", key)],
                )?
            };
            let mut key = key;
            if let Some((pos, last)) = &self.sort_focus {
                bind_focus(&mut key, pos, last);
            }
            let mut key = map_op(item.clone(), key);
            // A computed attribute: a variable bound to its value.
            let mut computed = |g: &mut Self, attr: &str, check: &str| -> Result<Option<Expr>> {
                if s.attr(attr).is_none() || avt_text(s, attr).is_some() {
                    return Ok(None);
                }
                let Some(v) = g.avt_attr(s, attr)? else {
                    return Ok(None);
                };
                let n = g.fresh(attr);
                lets.push((n.clone(), parse_template(check, vec![("_v", v)])?));
                Ok(Some(var(n)))
            };
            let dt = computed(self, "data-type", "normalize-space($Q{urn:urdr:xslt}_v)")?;
            key = match dt {
                Some(dt) => parse_template(
                    &format!(
                        "let $Q{{{GEN_NS}}}k := $Q{{{GEN_NS}}}_key return \
                         if ($Q{{{GEN_NS}}}_dt eq 'number') then number(data($Q{{{GEN_NS}}}k)) \
                         else if ($Q{{{GEN_NS}}}_dt eq 'text') then string($Q{{{GEN_NS}}}k) \
                         else $Q{{{GEN_NS}}}k"
                    ),
                    vec![("_key", key), ("_dt", dt)],
                )?,
                None => match avt_text(s, "data-type").as_deref() {
                    Some("number") => fn_("number", vec![fn_("data", vec![key])]),
                    Some("text") => fn_("string", vec![key]),
                    _ => key,
                },
            };
            // A computed collation: strings compare by their collation
            // keys, which order as the collation does.
            // `lang` must be a language code (XTDE0030); the sorting
            // itself does not use it.
            let lang_check = format!(
                "let $Q{{{GEN_NS}}}l := normalize-space($Q{{{GEN_NS}}}_v) return \
                 if ($Q{{{GEN_NS}}}l eq '' or $Q{{{GEN_NS}}}l castable as Q{{{XS_NS}}}language) then () \
                 else error(QName('{ERR_NS}', 'err:XTDE0030'), \
                   '''' || $Q{{{GEN_NS}}}l || ''' is not a language code for xsl:sort')"
            );
            let bad_lang = match avt_text(s, "lang") {
                Some(l) => (!is_language(l.trim())).then(|| {
                    error_call(
                        "XTDE0030",
                        &format!("'{}' is not a language code for xsl:sort", l.trim()),
                    )
                }),
                None => computed(self, "lang", &lang_check)?,
            };
            if let Some(check) = bad_lang {
                key = seq(vec![check, key]);
            }
            let c = computed(self, "collation", "string($Q{urn:urdr:xslt}_v)")?;
            let collation = match c {
                Some(c) => {
                    key = parse_template(
                        &format!(
                            "let $Q{{{GEN_NS}}}k := $Q{{{GEN_NS}}}_key return \
                             if ($Q{{{GEN_NS}}}k instance of Q{{{XS_NS}}}string \
                                 or $Q{{{GEN_NS}}}k instance of Q{{{XS_NS}}}untypedAtomic \
                                 or $Q{{{GEN_NS}}}k instance of Q{{{XS_NS}}}anyURI) \
                             then collation-key(string($Q{{{GEN_NS}}}k), $Q{{{GEN_NS}}}_c) \
                             else $Q{{{GEN_NS}}}k"
                        ),
                        vec![("_key", key), ("_c", c)],
                    )?;
                    None
                }
                None => match avt_text(s, "collation") {
                    Some(c) => Some(c),
                    // `lang` and `case-order` choose a collation of the
                    // Unicode Collation Algorithm (section 13.1.3).
                    None => lang_collation(s),
                },
            };
            let check = format!(
                "let $Q{{{GEN_NS}}}o := normalize-space($Q{{{GEN_NS}}}_v) return \
                 if ($Q{{{GEN_NS}}}o = ('ascending', 'descending')) then $Q{{{GEN_NS}}}o \
                 else error(QName('{ERR_NS}', 'err:XTDE0030'), \
                   'the sort order ''' || $Q{{{GEN_NS}}}o || ''' is neither ascending nor descending')"
            );
            match computed(self, "order", &check)? {
                // A computed order: a spec for each direction, of which
                // only the chosen one has keys.
                Some(o) => {
                    let descending = binary(BinaryOp::ValEq, o, string("descending"));
                    for d in [false, true] {
                        let test = if d {
                            descending.clone()
                        } else {
                            fn_("not", vec![descending.clone()])
                        };
                        specs.push(OrderSpec {
                            expr: if_(test, key.clone(), empty()),
                            descending: Some(d),
                            empty_greatest: Some(false),
                            collation: collation.clone(),
                        });
                    }
                }
                None => specs.push(OrderSpec {
                    expr: key,
                    descending: Some(avt_text(s, "order").as_deref() == Some("descending")),
                    empty_greatest: Some(false),
                    collation,
                }),
            }
        }
        Ok((specs, lets))
    }

    /// `xsl:for-each-group` (section 19): the groups are found by
    /// position, then sorted, then the body runs once per group with the
    /// group's first item as the context item.
    fn for_each_group(&mut self, x: &XslElement) -> Result<Expr> {
        let sel = self.x(x, "select")?.unwrap_or_else(empty);
        let composite = yes(x, "composite");
        let [s, n, kl, ks, starts, order, j, grp, key, pos, last, cv] = [
            "s", "n", "kl", "ks", "st", "order", "j", "grp", "key", "pos", "last", "coll",
        ]
        .map(|b| self.fresh(b));
        let q = |v: &Name| format!("$Q{{{GEN_NS}}}{}", v.local);
        let (sv, nv, klv, ksv, stv, jv) = (q(&s), q(&n), q(&kl), q(&ks), q(&starts), q(&j));
        // A computed collation is evaluated once, before grouping.
        let mut computed_collation = None;
        // The codepoint collation by name is the one used without a name.
        let named = |c: &str| {
            if c == CODEPOINT_COLLATION {
                String::new()
            } else {
                format!(", '{}'", c.replace('\'', "''"))
            }
        };
        let coll = match x.attr("collation") {
            Some(_) => match avt_text(x, "collation") {
                Some(c) => named(&c),
                None => {
                    let c = self.avt_attr(x, "collation")?.unwrap_or_else(empty);
                    computed_collation = Some((cv.clone(), fn_("string", vec![c])));
                    format!(", {}", q(&cv))
                }
            },
            None => x
                .settings
                .default_collation
                .as_deref()
                .map(named)
                .unwrap_or_default(),
        };
        let mut holes = vec![("_sel", sel)];
        // The keys of each item, as an array per position. For a built-in
        // function (`found`), which atomizes them itself, the array
        // holds what the expression gives, evaluated with the population
        // as the focus, unless the key must be checked to be one value.
        let mut keyed = |g: &mut Self, attr: &str, adjacent: bool, found: bool| -> Result<()> {
            let Some(mut k) = g.x(x, attr)? else {
                return Ok(());
            };
            // A key that is always one atomic value is given as it is,
            // with no array made for each item.
            if found && !composite && expr_attr(x, attr)?.is_some_and(|raw| one_atomic(&raw)) {
                let text = format!("{sv} ! ($Q{{{GEN_NS}}}_key)");
                holes.push(("_kl", parse_template(&text, vec![("_key", k)])?));
                return Ok(());
            }
            if found && (composite || !adjacent) {
                let text = format!("{sv} ! [$Q{{{GEN_NS}}}_key]");
                holes.push(("_kl", parse_template(&text, vec![("_key", k)])?));
                return Ok(());
            }
            let p = gname("p");
            bind_focus(&mut k, &p, &n);
            let one = if adjacent && !composite {
                format!(
                    "if (count($Q{{{GEN_NS}}}k) eq 1) then $Q{{{GEN_NS}}}k else error(QName('{}', 'err:XTTE1100'), 'a grouping key of xsl:for-each-group group-adjacent must be a single value')",
                    crate::names::ERR_NS
                )
            } else {
                format!("$Q{{{GEN_NS}}}k")
            };
            let text = format!(
                "for $Q{{{GEN_NS}}}it at $Q{{{GEN_NS}}}p in {sv} return let $Q{{{GEN_NS}}}k := data($Q{{{GEN_NS}}}it ! ($Q{{{GEN_NS}}}_key)) return [{one}]"
            );
            holes.push(("_kl", parse_template(&text, vec![("_key", k)])?));
            Ok(())
        };
        // How the groups are found: (the number of groups, group j, its
        // key).
        // With the codepoint collation one built-in function finds the
        // groups from the keys, each as an array of its key and its
        // items: `urdr:group-by` (not for composite keys) and
        // `urdr:group-adjacent`.
        let found = |function: &str| {
            parse_template(
                &format!(
                    "Q{{{}}}{function}({sv}, {klv})",
                    urdr_xq_functions::URDR_NAMESPACE
                ),
                Vec::new(),
            )
        };
        let of_found = || {
            (
                format!("count({ksv})"),
                format!("{ksv}[{jv}]?2"),
                format!("{ksv}[{jv}]?1"),
            )
        };
        let (count, group, group_key) = if x.attr("group-by").is_some()
            && !composite
            && coll.is_empty()
        {
            keyed(self, "group-by", false, true)?;
            holes.push(("_ks", found("group-by")?));
            of_found()
        } else if x.attr("group-adjacent").is_some() && coll.is_empty() {
            keyed(self, "group-adjacent", true, true)?;
            holes.push(("_ks", found("group-adjacent")?));
            of_found()
        } else if x.attr("group-by").is_some() {
            keyed(self, "group-by", false, false)?;
            let distinct = if composite {
                format!(
                    "fold-left({klv}, [], function($a, $k) {{ if (some $x in $a?* satisfies deep-equal($x, $k{coll})) then $a else array:append($a, $k) }})?*"
                )
            } else {
                format!("for $v in distinct-values({klv}?*{coll}) return [$v]")
            };
            holes.push(("_ks", parse_template(&distinct, Vec::new())?));
            let member = if composite {
                format!("deep-equal({klv}[$p], {ksv}[{jv}]{coll})")
            } else {
                format!("some $x in {klv}[$p]?* satisfies deep-equal($x, {ksv}[{jv}]?*{coll})")
            };
            let group = format!("for $p in 1 to {nv} return if ({member}) then {sv}[$p] else ()");
            (format!("count({ksv})"), group, format!("{ksv}[{jv}]?*"))
        } else {
            let start_at = if x.attr("group-adjacent").is_some() {
                keyed(self, "group-adjacent", true, false)?;
                format!("not(deep-equal({klv}[$Q{{{GEN_NS}}}p], {klv}[$Q{{{GEN_NS}}}p - 1]{coll}))")
            } else if let Some(pattern) = pattern_attr(x, "group-starting-with") {
                let pattern = self.prepare_pattern(pattern.clone());
                let m = self.matches(&pattern, var(gname("_item")));
                holes.push(("_match", m));
                format!(
                    "(let $Q{{{GEN_NS}}}_item := {sv}[$Q{{{GEN_NS}}}p] return $Q{{{GEN_NS}}}_match)"
                )
            } else if let Some(pattern) = pattern_attr(x, "group-ending-with") {
                let pattern = self.prepare_pattern(pattern.clone());
                let m = self.matches(&pattern, var(gname("_item")));
                holes.push(("_match", m));
                format!(
                    "(let $Q{{{GEN_NS}}}_item := {sv}[$Q{{{GEN_NS}}}p - 1] return $Q{{{GEN_NS}}}_match)"
                )
            } else {
                return Err(err(
                    "XTSE1080",
                    "xsl:for-each-group needs a grouping attribute",
                ));
            };
            holes.push((
                "_st",
                parse_template(
                    &format!(
                        "for $Q{{{GEN_NS}}}p in 1 to {nv} return if ($Q{{{GEN_NS}}}p eq 1 or {start_at}) then $Q{{{GEN_NS}}}p else ()"
                    ),
                    Vec::new(),
                )?,
            ));
            let key = if x.attr("group-adjacent").is_some() {
                format!("{klv}[{stv}[{jv}]]?*")
            } else {
                "()".to_owned()
            };
            (
                format!("count({stv})"),
                format!(
                    "subsequence({sv}, {stv}[{jv}], ({stv}[{jv} + 1], {nv} + 1)[1] - {stv}[{jv}])"
                ),
                key,
            )
        };
        // Sort the groups, then run the body on each.
        let first = parse_template(&format!("{}[1]", q(&grp)), Vec::new())?;
        let (mut specs, computed) = self.sort_specs(x, &first)?;
        let keyed =
            (x.attr("group-by").is_some() || x.attr("group-adjacent").is_some()).then_some(&key);
        for spec in &mut specs {
            bind_group(&mut spec.expr, &grp, keyed);
        }
        let absent = std::mem::replace(&mut self.rule_absent, true);
        let b = self.constructor(&body(x));
        self.rule_absent = absent;
        let mut b = b?;
        bind_group(&mut b, &grp, keyed);
        bind_focus(&mut b, &pos, &last);
        let (grpv, keyv, posv, orderv, lastv) = (q(&grp), q(&key), q(&pos), q(&order), q(&last));
        let ordered = if specs.is_empty() {
            // No `xsl:sort`: the groups in the order they are found.
            parse_template(&format!("1 to {count}"), Vec::new())?
        } else {
            ex(ExprKind::Flwor {
                clauses: vec![
                    Clause::For(vec![ForBinding {
                        var: j.clone(),
                        ty: None,
                        allowing_empty: false,
                        position: None,
                        expr: parse_template(&format!("1 to {count}"), Vec::new())?,
                    }]),
                    Clause::Let(vec![
                        LetBinding {
                            var: grp.clone(),
                            ty: None,
                            expr: parse_template(&group, Vec::new())?,
                        },
                        LetBinding {
                            var: key.clone(),
                            ty: None,
                            expr: parse_template(&group_key, Vec::new())?,
                        },
                    ]),
                    Clause::OrderBy {
                        stable: true,
                        specs,
                    },
                ],
                ret: Box::new(var(j.clone())),
            })
        };
        holes.push(("_order", ordered));
        holes.push(("_body", b));
        let text = format!(
            "let {sv} := $Q{{{GEN_NS}}}_sel, {nv} := count({sv}) \
             let {klv} := {kl_hole} \
             let {ksv} := {ks_hole} \
             let {stv} := {st_hole} \
             let {orderv} := $Q{{{GEN_NS}}}_order \
             let {lastv} := count({orderv}) \
             for {jv} at {posv} in {orderv} \
             let {grpv} := {group}, {keyv} := {group_key} \
             return {grpv}[1] ! ($Q{{{GEN_NS}}}_body)",
            kl_hole = hole_or_empty(&holes, "_kl"),
            ks_hole = hole_or_empty(&holes, "_ks"),
            st_hole = hole_or_empty(&holes, "_st"),
        );
        let mut grouped = parse_template(&text, holes)?;
        // An unknown collation is XTDE1110, before any grouping.
        if x.attr("collation").is_some() {
            let check = parse_template(
                &format!(
                    "try {{ compare('', ''{coll})[. ne 0] }} catch * {{ \
                       error(QName('{ERR_NS}', 'err:XTDE1110'), \
                         'xsl:for-each-group names an unknown collation') }}"
                ),
                Vec::new(),
            )?;
            grouped = seq(vec![check, grouped]);
        }
        Ok(lets(
            computed_collation.into_iter().chain(computed).collect(),
            grouped,
        ))
    }

    /// `for $n at $pos in $s return $n ! body`, with `position()` and
    /// `last()` in the body bound to the loop.
    fn for_each(&mut self, select: Expr, body_instrs: &[&Instr]) -> Result<Expr> {
        let s = self.fresh("s");
        let n = self.fresh("n");
        let pos = self.fresh("pos");
        let last = self.fresh("last");
        let absent = std::mem::replace(&mut self.rule_absent, true);
        let b = self.constructor(body_instrs);
        self.rule_absent = absent;
        let mut b = b?;
        bind_focus(&mut b, &pos, &last);
        Ok(ex(ExprKind::Flwor {
            clauses: vec![
                Clause::Let(vec![
                    LetBinding {
                        var: s.clone(),
                        ty: None,
                        expr: select,
                    },
                    LetBinding {
                        var: last,
                        ty: None,
                        expr: fn_("count", vec![var(s.clone())]),
                    },
                ]),
                Clause::For(vec![ForBinding {
                    var: n.clone(),
                    ty: None,
                    allowing_empty: false,
                    position: Some(pos),
                    expr: var(s),
                }]),
            ],
            ret: Box::new(map_op(var(n), b)),
        }))
    }
}

/// The key of the one map a generated module puts at the end of its
/// result when the stylesheet has `xsl:result-document` and `xsl:try`:
/// the markers of every result document the run finished, those a
/// caught error dropped from the result among them (`Gen::keep_finished`).
pub const FINISHED_KEY: &str = "#finished-result-documents";

/// The key under which such a stylesheet's marker carries the URI its
/// result document took, resolved against the base output URI: no two
/// finished markers of a run have the same one.
pub const TAKEN_URI_KEY: &str = "uri";

/// The key of the marker maps `xsl:result-document` leaves in the result.
pub const RESULT_DOCUMENT_KEY: &str = "#result-document";
/// The `fn:trace` label of `xsl:message` output.
pub const MESSAGE_LABEL: &str = "urn:urdr:xslt:message";

/// The `fn:trace` label of a warning the transformation reports, a
/// string ([`crate::Messages::take_warnings`]).
pub const WARNING_LABEL: &str = "urn:urdr:xslt:warning";

/// Reports the warning `text` through `fn:trace` and returns nothing.
fn warning(text: &str) -> Expr {
    parse_template(
        "for $x in fn:trace($Q{urn:urdr:xslt}_t, $Q{urn:urdr:xslt}_l) return ()",
        vec![("_t", string(text)), ("_l", string(WARNING_LABEL))],
    )
    .unwrap_or_else(|_| empty())
}
/// The external variable that enables `xsl:assert`.
pub const ASSERTIONS_VAR: &str = "assertions";

/// Hidden entries of the tunnel map that carry the caller's current
/// mode and current template rule into named templates.
const MODE_KEY: &str = "#mode";
const NEXT_KEY: &str = "#next";
const IMPORTS_KEY: &str = "#imports";
/// The hidden tunnel entry with the current output URI
/// (`current-output-uri()`); absent in temporary output state.
pub const OUTPUT_KEY: &str = "#output";
/// The hidden tunnel entry that says templates run in temporary output
/// state, where `xsl:result-document` is `XTDE1480`.
pub const TEMPORARY_KEY: &str = "#temporary";
/// The hidden tunnel entry that says a node a template delivers may be
/// kept as it is, so an instruction that copies makes the copy itself
/// instead of leaving it to the constructor the node goes into: set in
/// temporary output state, and for the initial template or mode when
/// the result is raw (no result tree is built).
pub const COPIES_KEY: &str = "#copies";

/// The tunnel entries of temporary output state.
fn temporary_state() -> Vec<(String, Expr)> {
    [TEMPORARY_KEY, COPIES_KEY]
        .into_iter()
        .map(|key| (key.to_owned(), fn_("true", Vec::new())))
        .collect()
}

/// Whether the template runs where a node it delivers may be kept as it
/// is ([`COPIES_KEY`]).
fn delivers_nodes() -> Expr {
    call(MAP_NS, "contains", vec![gvar("tunnel"), string(COPIES_KEY)])
}

/// The tunnel map entry that holds the `fn:match` element of the
/// enclosing `xsl:matching-substring` for the templates it calls.
const REGEX_KEY: &str = "#regex";
/// The external variable with the base output URI, if there is one.
pub const BASE_OUTPUT_VAR: &str = "base-output-uri";

impl Gen<'_> {
    /// Whether a named template (no mode of its own) is being generated
    /// outside any `xsl:for-each`.
    /// Whether mode `i` is streamed by the executor this module is
    /// generated for.
    fn streamed(&self, i: usize) -> bool {
        self.stream
            .is_some_and(|st| st.modes.contains(&self.modes[i].0))
    }

    fn in_named_template(&self) -> bool {
        self.in_template && self.current_mode.is_none() && !self.rule_absent
    }

    /// The function of attribute set `i`: `as{i}($ctx, $pos, $last,
    /// $tunnel)` returns its attributes, the sets it uses first. They
    /// are evaluated with the focus of the instruction that uses the set
    /// (section 10.2.2), and the current mode and current template rule
    /// stay the caller's (section 6.8), which `$tunnel` carries as it
    /// does for a named template; it holds no tunnel parameters, since
    /// an attribute set passes none on (section 10.1.3). Declarations of
    /// the same name add up in precedence order, so a later attribute of
    /// the same name wins.
    fn attribute_set_function(&mut self, i: usize) -> Result<PrologDecl> {
        let decls = self.attribute_sets[i].1.clone();
        let saved = (
            self.in_template,
            self.current_mode,
            self.current_rule,
            self.rule_absent,
            self.temporary,
            self.in_attribute_set,
        );
        // As in a named template: the caller's state is read from
        // `$tunnel`.
        self.in_template = true;
        self.current_mode = None;
        self.current_rule = None;
        self.rule_absent = false;
        self.temporary = true;
        self.in_attribute_set = true;
        let mut parts = Vec::new();
        let mut failed = None;
        for d in decls {
            self.names = d.settings.names.clone();
            self.package = d.settings.package;
            self.compat = d.settings.backwards_compatible() || d.settings.forwards_compatible();
            self.collation = d.settings.default_collation.clone();
            self.base_uri.clone_from(&d.settings.base_uri);
            match self
                .use_attribute_sets(d, d.text("use-attribute-sets"))
                .and_then(|u| Ok((u, self.constructor(&body(d))?)))
            {
                Ok((u, c)) => {
                    parts.push(u);
                    parts.push(c);
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        (
            self.in_template,
            self.current_mode,
            self.current_rule,
            self.rule_absent,
            self.temporary,
            self.in_attribute_set,
        ) = saved;
        if let Some(e) = failed {
            return Err(e);
        }
        let ctx = gname("ctx");
        let (pos, last) = (gname("pos"), gname("last"));
        let mut all = match self.attribute_sets[i].1.iter().find(|d| is_abstract(d)) {
            Some(d) => abstract_call(d),
            None => seq(parts),
        };
        bind_focus_seq(&mut all, &pos, &last);
        let body = if_(
            fn_("exists", vec![var(ctx.clone())]),
            map_op(var(ctx.clone()), all.clone()),
            all,
        );
        Ok(PrologDecl::Function {
            annotations: Vec::new(),
            name: gname(&format!("as{i}")),
            params: [ctx, pos, last, gname("tunnel")]
                .into_iter()
                .map(|name| Param { name, ty: None })
                .collect(),
            ret: None,
            external: false,
            body: Some(body),
            span: sp(),
        })
    }

    /// Whether attribute set `i` reads the caller's current mode or
    /// current template rule: it, or a set it uses, holds
    /// `xsl:next-match`, `xsl:apply-imports`, `mode="#current"`, an
    /// `xsl:call-template` or an element that uses attribute sets.
    fn set_reads_caller_state(&mut self, i: usize) -> bool {
        fn scan(instrs: &[Instr]) -> bool {
            instrs.iter().any(|i| match i {
                Instr::Xsl(x) => {
                    matches!(x.name, "next-match" | "apply-imports" | "call-template")
                        || (x.name == "apply-templates"
                            && x.text("mode").map(str::trim) == Some("#current"))
                        || x.attr("use-attribute-sets").is_some()
                        || scan(&x.children)
                }
                Instr::Literal(l) => {
                    l.xsl_attrs.iter().any(|(a, _)| a == "use-attribute-sets") || scan(&l.children)
                }
                Instr::Unknown(u) => scan(&u.fallbacks),
                Instr::Text(..) | Instr::TextTemplate(..) => false,
            })
        }
        if self.set_reads_state.is_none() {
            let n = self.attribute_sets.len();
            let mut reads: Vec<bool> = self
                .attribute_sets
                .iter()
                .map(|(_, decls)| decls.iter().any(|d| scan(&d.children)))
                .collect();
            let uses: Vec<Vec<usize>> = self
                .attribute_sets
                .iter()
                .map(|(_, decls)| {
                    decls
                        .iter()
                        .flat_map(|d| {
                            d.text("use-attribute-sets")
                                .unwrap_or("")
                                .split_whitespace()
                                .filter_map(|u| resolve_qname(u, &d.settings.names, None).ok())
                                .collect::<Vec<_>>()
                        })
                        .filter_map(|q| {
                            self.attribute_sets
                                .iter()
                                .position(|(k, _)| k.0 == q.uri && k.1 == q.local)
                        })
                        .collect()
                })
                .collect();
            let mut changed = true;
            while changed {
                changed = false;
                for i in 0..n {
                    if !reads[i] && uses[i].iter().any(|&u| reads[u]) {
                        reads[i] = true;
                        changed = true;
                    }
                }
            }
            self.set_reads_state = Some(reads);
        }
        self.set_reads_state
            .as_ref()
            .is_none_or(|r| r.get(i).copied().unwrap_or(true))
    }

    /// The attributes of the attribute sets `value` names, in order.
    fn use_attribute_sets(&mut self, e: &XslElement, value: Option<&str>) -> Result<Expr> {
        let mut calls = Vec::new();
        for n in value.unwrap_or("").split_whitespace() {
            let q = resolve_qname(n, &e.settings.names, None)?;
            let Some(i) = self
                .attribute_sets
                .iter()
                .position(|(k, _)| k.0 == q.uri && k.1 == q.local)
            else {
                return Err(err("XTSE0710", format!("no attribute set is named {n}")));
            };
            // The set runs in temporary output state, as attribute
            // content does, without tunnel parameters.
            let temporary = temporary_state();
            let state = if !self.set_reads_caller_state(i) {
                map_of(temporary)
            } else if self.in_named_template() {
                let mut entries = temporary;
                for key in [MODE_KEY, NEXT_KEY, IMPORTS_KEY] {
                    entries.push((
                        key.to_owned(),
                        call(MAP_NS, "get", vec![gvar("tunnel"), string(key)]),
                    ));
                }
                map_of(entries)
            } else {
                self.with_caller_state(map_of(temporary))
            };
            calls.push(call(
                GEN_NS,
                &format!("as{i}"),
                vec![
                    try_(ex(ExprKind::ContextItem), empty()),
                    try_(fn_("position", Vec::new()), integer(1)),
                    try_(fn_("last", Vec::new()), integer(1)),
                    state,
                ],
            ));
        }
        Ok(seq(calls))
    }

    /// Replaces calls to `key()` whose key name is a string literal by
    /// calls to the key's function. A name no `xsl:key` declares raises
    /// `XTDE1260`.
    fn bind_keys(&self, e: &mut Expr) {
        let names = self.names.clone();
        let _ = walk_exprs(e, &mut |x| {
            let ExprKind::FunctionCall { name, args } = &x.kind else {
                return Ok(());
            };
            if !is_fn(name, "key") || !(2..=3).contains(&args.len()) {
                return Ok(());
            }
            let arg = |i: usize| match args.get(i) {
                Some(Argument::Expr(a)) => Some(a.clone()),
                _ => None,
            };
            let (Some(key_name), Some(values), top) = (arg(0), arg(1), arg(2)) else {
                return Ok(());
            };
            // Without a third argument, the document of the context node
            // (absent in a function body). Either way the tree's root
            // must be a document node (section 20.2.2).
            let context = || {
                parse_template(
                    "try { . } catch Q{http://www.w3.org/2005/xqt-errors}XPDY0002 { () }",
                    Vec::new(),
                )
                .unwrap_or_else(|_| ex(ExprKind::ContextItem))
            };
            let three = top.is_some();
            let t = format!("$Q{{{GEN_NS}}}t");
            let text = format!(
                "let {t} := $Q{{{GEN_NS}}}_top return \
                 if ({t} instance of node() and root({t}) instance of document-node()) \
                 then (if ({three}) then {t} else root({t})) \
                 else if ({three} or {t} instance of node()) \
                 then $Q{{{GEN_NS}}}_tree \
                 else $Q{{{GEN_NS}}}_none",
                three = if three { "true()" } else { "false()" },
            );
            let top = parse_template(
                &text,
                vec![
                    ("_top", top.unwrap_or_else(context)),
                    (
                        "_tree",
                        error_call(
                            "XTDE1270",
                            "key() searches a tree whose root is not a document node",
                        ),
                    ),
                    (
                        "_none",
                        error_call("XTDE1270", "key() needs a context node or a third argument"),
                    ),
                ],
            )
            .unwrap_or_else(|_| empty());
            if let ExprKind::Literal(Literal::String(k)) = &key_name.kind {
                let i = resolve_qname(k, &names, None).ok().and_then(|q| {
                    self.keys
                        .iter()
                        .position(|(n, _)| n.0 == q.uri && n.1 == q.local)
                });
                *x = match i {
                    Some(i) => call(GEN_NS, &format!("k{i}"), vec![values, top]),
                    None => error_call("XTDE1260", &format!("no xsl:key is named {k}")),
                };
                return Ok(());
            }
            // A computed name: compare it with the lexical forms each key
            // name can take here.
            let (k, v, t) = (gname("key-name"), gname("key-values"), gname("key-top"));
            let mut dispatch = error_call("XTDE1260", "no xsl:key has the name key() is given");
            for (i, (n, _)) in self.keys.iter().enumerate().rev() {
                let mut forms = vec![string(&format!("Q{{{}}}{}", n.0, n.1))];
                if n.0.is_empty() {
                    forms.push(string(&n.1));
                }
                for (p, u) in names.namespaces.iter() {
                    if !p.is_empty() && *u == n.0 {
                        forms.push(string(&format!("{p}:{}", n.1)));
                    }
                }
                dispatch = if_(
                    binary(
                        BinaryOp::GenEq,
                        fn_("normalize-space", vec![var(k.clone())]),
                        seq(forms),
                    ),
                    call(
                        GEN_NS,
                        &format!("k{i}"),
                        vec![var(v.clone()), var(t.clone())],
                    ),
                    dispatch,
                );
            }
            *x = let_(k, key_name, let_(v, values, let_(t, top, dispatch)));
            Ok(())
        });
    }

    /// The function of key `i`: `k{i}($values, $top)` returns the nodes
    /// under `$top` (or `$top` itself) that one of the key's declarations
    /// matches and whose key value equals one of `$values`.
    ///
    /// Where every value compares by codepoints and no declaration is
    /// composite, the key is indexed (section 20.2.2 leaves how to the
    /// processor): `kt{i}($top)` maps each key value to its nodes, and
    /// is declared `memo` so the map is built once per tree for the whole
    /// run. The map's keys are coarser than the walk's comparison and
    /// never finer: numbers as `xs:double` (so `3.7` finds `3.7e0`),
    /// strings, untyped values and URIs as strings, and every other type
    /// under one shared key. So a lookup for a number or another type
    /// reads the map and then checks the nodes it finds with the same
    /// comparison as the walk. A lookup for a string, an untyped value or
    /// a URI needs no check ([`KEY_EXACT`]): those are filed exactly as
    /// they compare. Either way the answer is the walk's. Other keys walk
    /// the tree on each call.
    fn key_function(&mut self, i: usize) -> Result<Vec<PrologDecl>> {
        let decls = self.keys[i].1.clone();
        let (values, top, node) = (gname("values"), gname("top"), gname("n"));
        let mut tests = Vec::new();
        let mut entries = Vec::new();
        let mut indexable = true;
        let mut string_keys = None;
        let mut namespaces = false;
        // The element names and the attribute names every pattern of the
        // key is limited to, if each alternative of each pattern names
        // one.
        type Names = Vec<(String, String)>;
        let mut named: Option<(Names, Names)> = Some((Vec::new(), Vec::new()));
        for d in decls {
            self.names = d.settings.names.clone();
            self.package = d.settings.package;
            self.compat = d.settings.backwards_compatible() || d.settings.forwards_compatible();
            self.collation = d.settings.default_collation.clone();
            self.base_uri.clone_from(&d.settings.base_uri);
            let Some(Value::Pattern(pattern)) = d.attr("match").map(|a| &a.value) else {
                continue;
            };
            namespaces |= may_match_namespaces(pattern);
            let pattern = self.prepare_pattern(pattern.clone());
            for alt in alternatives(&pattern) {
                let name = (element_name(&alt).map(|n| (false, n)))
                    .or_else(|| attribute_name(&alt).map(|n| (true, n)));
                match (&mut named, name) {
                    (Some((elements, attributes)), Some((attribute, n))) => {
                        let names = if attribute { attributes } else { elements };
                        if !names.contains(&n) {
                            names.push(n);
                        }
                    }
                    (named, _) => *named = None,
                }
            }
            let matches = self.matches(&pattern, var(node.clone()));
            let use_ = match self.x(d, "use")? {
                Some(u) => u,
                None => self.constructor(&body(d))?,
            };
            let collation_uri = match d.attr("collation") {
                Some(_) => avt_text(d, "collation"),
                None => d.settings.default_collation.clone(),
            };
            let collation = collation_uri
                .as_ref()
                .map(|c| format!(", '{}'", c.replace('\'', "''")))
                .unwrap_or_default();
            // With XSLT 1.0 behaviour the values compare as strings
            // (section 20.2.2).
            let backwards = d.settings.backwards_compatible();
            let as_string = if backwards { " ! string(.)" } else { "" };
            let composite = yes(d, "composite");
            indexable &= !composite
                && collation_uri
                    .as_deref()
                    .is_none_or(|c| c == CODEPOINT_COLLATION)
                && *string_keys.get_or_insert(backwards) == backwards;
            let compare = if composite {
                format!("deep-equal($Q{{{GEN_NS}}}u, data($Q{{{GEN_NS}}}values){collation})")
            } else {
                format!(
                    "some $Q{{{GEN_NS}}}a in $Q{{{GEN_NS}}}u{as_string}, $Q{{{GEN_NS}}}b in data($Q{{{GEN_NS}}}values){as_string} satisfies deep-equal($Q{{{GEN_NS}}}a, $Q{{{GEN_NS}}}b{collation})"
                )
            };
            tests.push(parse_template(
                &format!(
                    "$Q{{{GEN_NS}}}_match and (let $Q{{{GEN_NS}}}u := data($Q{{{GEN_NS}}}n ! ($Q{{{GEN_NS}}}_use)) return {compare})"
                ),
                vec![("_match", matches.clone()), ("_use", use_.clone())],
            )?);
            if indexable {
                entries.push(parse_template(
                    &format!(
                        "if ($Q{{{GEN_NS}}}_match) then (for $Q{{{GEN_NS}}}a in data($Q{{{GEN_NS}}}n ! ($Q{{{GEN_NS}}}_use)){as_string} ! {KEY_BUCKET} return map:entry($Q{{{GEN_NS}}}a, $Q{{{GEN_NS}}}n)) else ()"
                    ),
                    vec![("_match", matches), ("_use", use_)],
                )?);
            }
        }
        // Namespace nodes are indexed only when a pattern can match one
        // (section 20.2.1 allows it in XSLT 3.0).
        // XQuery has no namespace axis, so that path is built as a tree.
        let namespace_nodes = || {
            use urdr_xq_syntax::ast::Axis;
            ex(ExprKind::Path {
                root: PathRoot::Relative,
                steps: vec![
                    expr_step(var(top.clone())),
                    axis_step(
                        Axis::DescendantOrSelf,
                        kind(KindTest::Element {
                            name: None,
                            ty: None,
                        }),
                        Vec::new(),
                    ),
                    axis_step(Axis::Namespace, kind(KindTest::AnyKind), Vec::new()),
                ],
            })
        };
        let ns_union = if namespaces {
            format!(" | $Q{{{GEN_NS}}}_ns")
        } else {
            String::new()
        };
        // When every pattern names the elements or the attributes it
        // matches, only those nodes are read; each is still tested
        // against the patterns. (A URI with braces cannot be written in
        // `Q{}`: such keys read every node.)
        let q = |(uri, local): &(String, String)| format!("Q{{{uri}}}{local}");
        let named = named.filter(|(elements, attributes)| {
            !namespaces
                && !(elements.is_empty() && attributes.is_empty())
                && (elements.iter().chain(attributes)).all(|(uri, _)| !uri.contains(['{', '}']))
        });
        let elements = |names: &[(String, String)]| match names {
            [one] => format!("$Q{{{GEN_NS}}}top/descendant-or-self::{}", q(one)),
            // A few names: the elements of each are found by name, which
            // reads the tree once for each name without evaluating
            // anything for the elements of other names.
            names if names.len() <= KEY_NAME_WALKS => format!(
                "({})",
                names
                    .iter()
                    .map(|n| format!("$Q{{{GEN_NS}}}top/descendant-or-self::{}", q(n)))
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
            names => format!(
                "$Q{{{GEN_NS}}}top/descendant-or-self::element()[{}]",
                names
                    .iter()
                    .map(|n| format!("self::{}", q(n)))
                    .collect::<Vec<_>>()
                    .join(" or ")
            ),
        };
        // The attributes of those names under `$top`, and `$top` itself
        // where it is an attribute.
        let attributes = |names: &[(String, String)]| {
            format!(
                "$Q{{{GEN_NS}}}top/descendant-or-self::element()/({}) | $Q{{{GEN_NS}}}top[. instance of attribute()]",
                names
                    .iter()
                    .map(|n| format!("attribute::{}", q(n)))
                    .collect::<Vec<_>>()
                    .join(" | ")
            )
        };
        let nodes = match &named {
            Some((e, a)) if a.is_empty() => elements(e),
            Some((e, a)) if e.is_empty() => format!("({})", attributes(a)),
            Some((e, a)) => format!("({} | {})", elements(e), attributes(a)),
            None => format!(
                "($Q{{{GEN_NS}}}top/descendant-or-self::node() | $Q{{{GEN_NS}}}top/descendant-or-self::element()/attribute::node(){ns_union})"
            ),
        };
        let param = |n: Name| Param { name: n, ty: None };
        if indexable && !entries.is_empty() {
            let each = entries
                .into_iter()
                .reduce(|a, b| seq(vec![a, b]))
                .unwrap_or_else(empty);
            let mut holes = vec![("_each", each)];
            if namespaces {
                holes.push(("_ns", namespace_nodes()));
            }
            let table = parse_template(
                &format!(
                    "map:merge(for $Q{{{GEN_NS}}}n in {nodes} return $Q{{{GEN_NS}}}_each, map {{ 'duplicates': 'combine' }})"
                ),
                holes,
            )?;
            // A key whose patterns or values need the key itself is
            // circular: XTDE0640.
            let table = guarded(
                string(&format!(
                    "key Q{{{}}}{}",
                    self.keys[i].0.0, self.keys[i].0.1
                )),
                "XTDE0640",
                table,
            )?;
            let as_string = if string_keys == Some(true) {
                " ! string(.)"
            } else {
                ""
            };
            let test = tests
                .into_iter()
                .reduce(|a, b| binary(BinaryOp::Or, a, b))
                .unwrap_or_else(false_);
            let lookup = parse_template(
                &format!(
                    "let $Q{{{GEN_NS}}}m := $Q{{{GEN_NS}}}_table return ((for $Q{{{GEN_NS}}}b in data($Q{{{GEN_NS}}}values){as_string} return if ({KEY_EXACT}) then $Q{{{GEN_NS}}}m(string($Q{{{GEN_NS}}}b)) else $Q{{{GEN_NS}}}m($Q{{{GEN_NS}}}b ! {KEY_BUCKET})[let $Q{{{GEN_NS}}}n := . return $Q{{{GEN_NS}}}_test]) | ())"
                ),
                vec![
                    (
                        "_table",
                        call(GEN_NS, &format!("kt{i}"), vec![var(top.clone())]),
                    ),
                    ("_test", test),
                ],
            )?;
            return Ok(vec![
                PrologDecl::Function {
                    annotations: vec![urdr_xq_syntax::ast::Annotation {
                        name: name(
                            urdr_xq_plan::MEMO_ANNOTATION.0,
                            urdr_xq_plan::MEMO_ANNOTATION.1,
                        ),
                        values: Vec::new(),
                    }],
                    name: gname(&format!("kt{i}")),
                    params: vec![param(top.clone())],
                    ret: None,
                    external: false,
                    body: Some(table),
                    span: sp(),
                },
                PrologDecl::Function {
                    annotations: Vec::new(),
                    name: gname(&format!("k{i}")),
                    params: vec![param(values), param(top)],
                    ret: None,
                    external: false,
                    body: Some(lookup),
                    span: sp(),
                },
            ]);
        }
        let any = tests
            .into_iter()
            .reduce(|a, b| binary(BinaryOp::Or, a, b))
            .unwrap_or_else(false_);
        let mut holes = vec![("_test", any)];
        if namespaces {
            holes.push(("_ns", namespace_nodes()));
        }
        let body = parse_template(
            &format!("{nodes}[let $Q{{{GEN_NS}}}n := . return $Q{{{GEN_NS}}}_test]"),
            holes,
        )?;
        let body = guarded(
            string(&format!(
                "key Q{{{}}}{}",
                self.keys[i].0.0, self.keys[i].0.1
            )),
            "XTDE0640",
            body,
        )?;
        Ok(vec![PrologDecl::Function {
            annotations: Vec::new(),
            name: gname(&format!("k{i}")),
            params: vec![param(values), param(top)],
            ret: None,
            external: false,
            body: Some(body),
            span: sp(),
        }])
    }

    /// The function name of the chain of rules after rule `k` of mode
    /// `m` that `xsl:next-match` (`next`) or `xsl:apply-imports` goes on
    /// to, registering the chain.
    ///
    /// `xsl:apply-imports` looks only at the rules of the modules
    /// imported into the stylesheet level of the current rule (section
    /// 6.8): those of lower precedence, down to the level's
    /// `imports_from`. A module imported beside that level, with a
    /// precedence lower still, is not one of them.
    fn chain_after(&mut self, m: usize, k: usize, next: bool) -> String {
        let rules = &self.modes[m].1.rules;
        let (from, to) = if next {
            (k + 1, None)
        } else {
            let (p, low) = (rules[k].precedence, rules[k].imports_from);
            let from = (k + 1..rules.len())
                .find(|&j| rules[j].precedence < p)
                .unwrap_or(rules.len());
            let to = (from..rules.len()).find(|&j| rules[j].precedence < low);
            (from, to)
        };
        if !self.chains.contains(&(m, from, to)) {
            self.chains.push((m, from, to));
        }
        chain_fn(m, from, to)
    }

    /// What `current-output-uri()` returns where expressions are being
    /// generated: the entry the tunnel map carries in a template outside
    /// temporary output state, else the empty sequence (in functions,
    /// global variables, keys and the content of variables).
    fn current_output_uri(&self) -> Expr {
        if self.in_template && !self.temporary {
            call(MAP_NS, "get", vec![gvar("tunnel"), string(OUTPUT_KEY)])
        } else {
            empty()
        }
    }

    /// `tunnel` with the hidden entries a named template needs: the
    /// current mode and the continuations of `xsl:next-match` and
    /// `xsl:apply-imports`. A named template passes on what it got.
    /// Whether named template `t` needs its caller's current mode and
    /// template rule: it, or a template it calls by name, has
    /// `xsl:apply-templates mode="#current"`, `xsl:next-match` or
    /// `xsl:apply-imports`. Only those read them, so a call of any other
    /// template passes the tunnel map as it is.
    fn reads_caller_state(&mut self, t: usize) -> bool {
        fn scan(instrs: &[Instr], g: &Gen<'_>, own: &mut bool, calls: &mut Vec<usize>) {
            for i in instrs {
                match i {
                    Instr::Xsl(x) => {
                        match x.name {
                            "next-match" | "apply-imports" => *own = true,
                            "apply-templates"
                                if x.text("mode").map(str::trim) == Some("#current") =>
                            {
                                *own = true;
                            }
                            "call-template" => {
                                match qname_of(x, "name").and_then(|n| g.named.get(&n)) {
                                    Some(&c) => calls.push(c),
                                    None => *own = true,
                                }
                            }
                            _ => {}
                        }
                        // An attribute set may read the state too.
                        if x.attr("use-attribute-sets").is_some() {
                            *own = true;
                        }
                        scan(&x.children, g, own, calls);
                    }
                    Instr::Literal(l) => {
                        if l.xsl_attrs.iter().any(|(a, _)| a == "use-attribute-sets") {
                            *own = true;
                        }
                        scan(&l.children, g, own, calls);
                    }
                    Instr::Unknown(u) => scan(&u.fallbacks, g, own, calls),
                    Instr::Text(..) | Instr::TextTemplate(..) => {}
                }
            }
        }
        if self.reads_state.is_none() {
            let n = self.templates.len();
            let mut reads = vec![false; n];
            let mut calls = vec![Vec::new(); n];
            for (i, e) in self.templates.iter().enumerate() {
                scan(&e.children, self, &mut reads[i], &mut calls[i]);
            }
            let mut changed = true;
            while changed {
                changed = false;
                for i in 0..n {
                    if !reads[i] && calls[i].iter().any(|&c| reads[c]) {
                        reads[i] = true;
                        changed = true;
                    }
                }
            }
            self.reads_state = Some(reads);
        }
        self.reads_state
            .as_ref()
            .is_none_or(|r| r.get(t).copied().unwrap_or(true))
    }

    fn with_caller_state(&mut self, tunnel: Expr) -> Expr {
        if self.in_named_template() {
            return tunnel;
        }
        let mut entries: Vec<(String, Expr)> = Vec::new();
        if let Some(m) = self.current_mode {
            let (sv, pv, tv) = (gname("s"), gname("p"), gname("t"));
            entries.push((
                MODE_KEY.into(),
                inline_fn(
                    vec![sv.clone(), pv.clone(), tv.clone()],
                    call(GEN_NS, &format!("m{m}"), vec![var(sv), var(pv), var(tv)]),
                ),
            ));
        } else {
            entries.push((MODE_KEY.into(), empty()));
        }
        for (key, next) in [(NEXT_KEY, true), (IMPORTS_KEY, false)] {
            let value = match (self.current_mode, self.current_rule, self.rule_absent) {
                (Some(m), Some(k), false) => {
                    let chain = self.chain_after(m, k, next);
                    let (pv, tv) = (gname("p"), gname("t"));
                    inline_fn(
                        vec![pv.clone(), tv.clone()],
                        call(
                            GEN_NS,
                            &chain,
                            vec![gvar("node"), gvar("pos"), gvar("last"), var(pv), var(tv)],
                        ),
                    )
                }
                _ => empty(),
            };
            entries.push((key.into(), value));
        }
        call(
            MAP_NS,
            "merge",
            vec![
                seq(vec![tunnel, map_of(entries)]),
                map_of(vec![("duplicates".into(), string("use-last"))]),
            ],
        )
    }

    fn xsl(&mut self, x: &XslElement) -> Result<Expr> {
        let e = self.xsl_instruction(x)?;
        Ok(match self.pending_lift.take() {
            Some((v, c)) => {
                let markers = parse_template(
                    &format!(
                        "$Q{{{GEN_NS}}}{}[. instance of map(*) and map:contains(., '{RESULT_DOCUMENT_KEY}')]",
                        v.local
                    ),
                    Vec::new(),
                )?;
                let_(v, c, seq(vec![e, markers]))
            }
            None => e,
        })
    }

    fn xsl_instruction(&mut self, x: &XslElement) -> Result<Expr> {
        self.names = x.settings.names.clone();
        self.package = x.settings.package;
        self.compat = x.settings.backwards_compatible() || x.settings.forwards_compatible();
        self.collation = x.settings.default_collation.clone();
        self.base_uri.clone_from(&x.settings.base_uri);
        let content = |g: &mut Self| {
            // The content of a node constructor is copied into it.
            let raw = if matches!(&*x.name, "element" | "copy" | "document") {
                std::mem::replace(&mut g.raw_result, false)
            } else {
                g.raw_result
            };
            let c = g.constructor(&body(x));
            g.raw_result = raw;
            c
        };
        Ok(match x.name {
            "text" => {
                // Plain text, or a text value template with
                // `expand-text="yes"`.
                let mut parts = Vec::new();
                for c in &x.children {
                    match c {
                        Instr::Text(t, _) => parts.push(string(t)),
                        Instr::TextTemplate(p, _) => parts.push(self.tvt(p)),
                        _ => {}
                    }
                }
                let value = match parts.len() {
                    0 => string(""),
                    1 => parts.pop().unwrap_or_else(|| string("")),
                    _ => fn_("string-join", vec![seq(parts), string("")]),
                };
                self.text_node(x, value)
            }
            "source-document" => {
                // The document `href` names is the context item of the
                // body (section 18.1); read whole, not streamed. A fixed
                // `href` is resolved now, so a host that reads the
                // documents a stylesheet names beforehand sees it.
                // A fragment identifier names the element of the document
                // with that ID, which is then the context item.
                let mut computed = None;
                let (href, fragment) = match avt_text(x, "href") {
                    Some(h) => {
                        let h = h.trim().to_owned();
                        let resolved = if self.base_uri.is_empty() {
                            h
                        } else {
                            urdr_xml_parse::uri::resolve_reference(&h, &self.base_uri).unwrap_or(h)
                        };
                        match resolved.split_once('#') {
                            Some((d, f)) => (string(d), Some(string(f))),
                            None => (string(&resolved), None),
                        }
                    }
                    None => {
                        let h = self.avt_attr(x, "href")?.unwrap_or_else(|| string(""));
                        let h = if self.base_uri.is_empty() {
                            h
                        } else {
                            // An `href` that is not a URI reference is
                            // the error it is for `fn:doc`.
                            parse_template(
                                &format!(
                                    "try {{ resolve-uri($Q{{{GEN_NS}}}_h, {}) }} \
                                     catch err:FORG0002 {{ \
                                       error(QName('{}', 'err:FODC0005'), $err:description) }}",
                                    quote(&self.base_uri),
                                    crate::names::ERR_NS
                                ),
                                vec![("_h", h)],
                            )?
                        };
                        let v = self.fresh("href");
                        computed = Some((v.clone(), h));
                        (
                            if_(
                                fn_("contains", vec![var(v.clone()), string("#")]),
                                fn_("substring-before", vec![var(v.clone()), string("#")]),
                                var(v.clone()),
                            ),
                            Some(fn_("substring-after", vec![var(v), string("#")])),
                        )
                    }
                };
                let b: Vec<&Instr> = body(x)
                    .into_iter()
                    .filter(|c| !matches!(c, Instr::Xsl(f) if f.name == "fallback"))
                    .collect();
                // Read with the whitespace rules of the package the
                // instruction is in.
                self.package = x.settings.package;
                let read = self.with_documents(fn_("doc", vec![href]));
                let doc = self.validate_sources(x, read)?;
                let doc = self.use_accumulators(doc, Some(x));
                let doc = match fragment {
                    Some(f) => {
                        let d = self.fresh("doc");
                        let fv = self.fresh("fragment");
                        let_(
                            d.clone(),
                            doc,
                            let_(
                                fv.clone(),
                                f,
                                if_(
                                    fn_("string-length", vec![var(fv.clone())]),
                                    fn_("id", vec![var(fv), var(d.clone())]),
                                    var(d),
                                ),
                            ),
                        )
                    }
                    None => doc,
                };
                let each = self.for_each(doc, &b)?;
                match computed {
                    Some((v, h)) => let_(v, h, each),
                    None => each,
                }
            }
            // The results of its children, in order: this processor runs
            // them one after another (section 20.2).
            "fork" => content(self)?,
            "value-of" => {
                let sep = self.avt_attr(x, "separator")?;
                let value = match self.x(x, "select")? {
                    Some(sel) => {
                        // With XSLT 1.0 behaviour and no separator, only
                        // the first item counts (section 11.4.2).
                        let sel = if x.settings.backwards_compatible() && sep.is_none() {
                            fn_("subsequence", vec![sel, integer(1), integer(1)])
                        } else {
                            sel
                        };
                        string_join_sep(sel, sep.unwrap_or_else(|| string(" ")))
                    }
                    None => {
                        let c = content(self)?;
                        let c = self.lift_content(c);
                        string_join_sep(c, sep.unwrap_or_else(|| string("")))
                    }
                };
                self.text_node(x, value)
            }
            "sequence" | "copy-of" => {
                let items = match self.x(x, "select")? {
                    Some(sel) => sel,
                    None => content(self)?,
                };
                // A copy loses the accumulator values of the original,
                // so with `copy-accumulators="yes"` the nodes stay as they
                // are, and keep their namespaces.
                let validation = if x.name == "copy-of" {
                    self.validation(x)?
                } else {
                    Validation::Strip
                };
                if validation != Validation::Strip && yes(x, "copy-accumulators") {
                    // The validated copies keep the accumulator values of
                    // the originals.
                    let o = self.fresh("originals");
                    let copied = copy_nodes(
                        validation.content(var(o.clone())),
                        !no(x, "copy-namespaces"),
                    )?;
                    let_(
                        o.clone(),
                        items,
                        call(
                            urdr_xq_functions::URDR_NAMESPACE,
                            "copy-accumulators",
                            vec![validation.apply(copied)?, var(o)],
                        ),
                    )
                } else if validation != Validation::Strip {
                    let copied = copy_nodes(validation.content(items), !no(x, "copy-namespaces"))?;
                    validation.apply(copied)?
                } else if x.name != "copy-of" || yes(x, "copy-accumulators") {
                    items
                } else if self.temporary
                    || x.settings.default_validation.as_deref() == Some("preserve")
                {
                    // The enclosing constructor may keep types (that of a
                    // temporary tree does), so the copies lose theirs here.
                    construction(true, copy_nodes(items, !no(x, "copy-namespaces"))?)
                } else if no(x, "copy-namespaces") {
                    copy_nodes(items, false)?
                } else if self.raw_result {
                    // Delivered as they are, the nodes must be copies:
                    // new nodes without a parent (section 11.9.1).
                    copy_nodes(items, true)?
                } else if self.in_template {
                    // The constructor the nodes go into copies them,
                    // unless the template was called where its result
                    // is kept as it is.
                    if_(delivers_nodes(), copy_nodes(items.clone(), true)?, items)
                } else {
                    items
                }
            }
            "fallback" | "message" if x.name == "fallback" => empty(),
            "where-populated" => {
                // The items not deemed empty (section 8.4.1).
                let c = content(self)?;
                parse_template(
                    "for $x in $Q{urn:urdr:xslt}_r return \
                     if (every $y in (if ($x instance of array(*)) then array:flatten($x) else $x) \
                         satisfies (typeswitch ($y) \
                           case document-node() return empty($y/node()) \
                           case element() return empty($y/node()) \
                           case node() return string($y) eq '' \
                           case xs:anyAtomicType return string($y) eq '' \
                           case map(*) return map:size($y) eq 0 \
                           default return false())) \
                     then () else $x",
                    vec![("_r", c)],
                )?
            }
            // Handled by `conditional_constructor`; alone, as the whole
            // sequence constructor, `xsl:on-empty` is always evaluated.
            "on-empty" | "on-non-empty" => match self.x(x, "select")? {
                Some(s) => s,
                None => content(self)?,
            },
            "message" => {
                let terminate = self.avt_attr(x, "terminate")?;
                self.message(x, "XTMM9000", terminate)?
            }
            "assert" => {
                // Checked only when assertions are enabled (a run
                // option); a test that fails or raises an error ends the
                // transformation as `xsl:message terminate="yes"` would,
                // with XTMM9001 by default (section 23.2).
                let test = self.x(x, "test")?.unwrap_or_else(false_);
                let failed = self.message(x, "XTMM9001", Some(string("yes")))?;
                if_(
                    gvar(ASSERTIONS_VAR),
                    if_(try_(fn_("boolean", vec![test]), false_()), empty(), failed),
                    empty(),
                )
            }
            "if" => {
                let test = self.x(x, "test")?.unwrap_or_else(false_);
                let then = content(self)?;
                if_(test, then, empty())
            }
            "choose" => {
                let mut result = empty();
                let branches: Vec<&XslElement> = x
                    .children
                    .iter()
                    .filter_map(|c| match c {
                        Instr::Xsl(b) => Some(b),
                        _ => None,
                    })
                    .collect();
                for b in branches.into_iter().rev() {
                    let c = self.constructor(&body(b))?;
                    result = match b.name {
                        "when" => {
                            let test = self.x(b, "test")?.unwrap_or_else(false_);
                            if_(test, c, result)
                        }
                        _ => c,
                    };
                }
                result
            }
            "for-each-group" => self.for_each_group(x)?,
            "merge" => self.merge(x)?,
            "for-each" => {
                let sel = self.x(x, "select")?.unwrap_or_else(empty);
                let sel = self.sorted(x, sel)?;
                self.for_each(sel, &body(x))?
            }
            "perform-sort" => {
                let sel = match self.x(x, "select")? {
                    Some(s) => s,
                    None => content(self)?,
                };
                self.sorted(x, sel)?
            }
            "apply-templates" => {
                // Without select, the children of the context node; a
                // context item that is not a node is XTTE0510.
                let sel = self.x(x, "select")?.unwrap_or_else(|| {
                    if_(
                        instance_of(ex(ExprKind::ContextItem), KindTest::AnyKind),
                        ex(ExprKind::Path {
                            root: PathRoot::Relative,
                            steps: vec![axis_step(
                                urdr_xq_syntax::ast::Axis::Child,
                                kind(KindTest::AnyKind),
                                Vec::new(),
                            )],
                        }),
                        error_call(
                            "XTTE0510",
                            "xsl:apply-templates without select needs a context node",
                        ),
                    )
                });
                let sel = self.sorted(x, sel)?;
                if x.text("mode") == Some("#current") && self.in_named_template() {
                    // A named template runs in its caller's mode, which
                    // the caller passes along as a function.
                    let d = x
                        .settings
                        .default_mode
                        .as_ref()
                        .map(|n| (n.uri.clone(), n.local.clone()));
                    let d = self.mode_index(d);
                    let params = self.params_map(x, false)?;
                    let tunnel = self.params_map(x, true)?;
                    let f = gname("mode-fn");
                    let args = vec![sel, params, tunnel];
                    let dynamic = ex(ExprKind::DynamicCall {
                        base: Box::new(var(f.clone())),
                        args: args.iter().cloned().map(Argument::Expr).collect(),
                    });
                    return Ok(let_(
                        f.clone(),
                        call(MAP_NS, "get", vec![gvar("tunnel"), string(MODE_KEY)]),
                        if_(
                            fn_("exists", vec![var(f)]),
                            dynamic,
                            call(GEN_NS, &format!("m{d}"), args),
                        ),
                    ));
                }
                let mode = match x.text("mode") {
                    Some("#current") => match self.current_mode {
                        Some(m) => m,
                        None => {
                            let d = x
                                .settings
                                .default_mode
                                .as_ref()
                                .map(|n| (n.uri.clone(), n.local.clone()));
                            self.mode_index(d)
                        }
                    },
                    Some("#unnamed") => self.mode_index(None),
                    Some("#default") | None => {
                        let d = x
                            .settings
                            .default_mode
                            .as_ref()
                            .map(|n| (n.uri.clone(), n.local.clone()));
                        self.mode_index(d)
                    }
                    Some(_) => {
                        let m = qname_of(x, "mode");
                        self.mode_index(m)
                    }
                };
                let params = self.params_map(x, false)?;
                let tunnel = self.params_map(x, true)?;
                let applied = call(GEN_NS, &format!("m{mode}"), vec![sel, params, tunnel]);
                match holeable(x) {
                    Some(f)
                        if self.stream.is_some() && self.in_template && !self.in_attribute_set =>
                    {
                        if_(
                            on_spine(ex(ExprKind::ContextItem)),
                            stream_hole(mode, f),
                            applied,
                        )
                    }
                    _ => applied,
                }
            }
            "call-template" => {
                let n = qname_of(x, "name").unwrap_or_default();
                let Some(&t) = self.named.get(&n) else {
                    return Err(err("XTSE0650", format!("no template is named {}", n.1)));
                };
                let params = self.params_map(x, false)?;
                let tunnel = self.params_map(x, true)?;
                let tunnel = if self.reads_caller_state(t) {
                    self.with_caller_state(tunnel)
                } else {
                    tunnel
                };
                call(
                    GEN_NS,
                    &template_fn(t, None),
                    vec![
                        try_(ex(ExprKind::ContextItem), empty()),
                        try_(fn_("position", Vec::new()), integer(1)),
                        try_(fn_("last", Vec::new()), integer(1)),
                        params,
                        tunnel,
                    ],
                )
            }
            "element" => {
                let n = self.avt_attr(x, "name")?.unwrap_or_else(|| string(""));
                let ns = self.avt_attr(x, "namespace")?;
                let q = self.computed_name(x, n, ns, true);
                let validation = self.validation(x)?;
                let sets = self.use_attribute_sets(x, x.text("use-attribute-sets"))?;
                let c = attributes_first(seq(vec![sets, content(self)?]));
                let c = validation.content(c);
                let v = self.fresh("content");
                validation.apply(inheriting(v, !no(x, "inherit-namespaces"), c, |c| {
                    ex(ExprKind::CompElement(
                        CompName::Expr(Box::new(q)),
                        Some(Box::new(c)),
                    ))
                }))?
            }
            "attribute" => {
                let n = self.avt_attr(x, "name")?.unwrap_or_else(|| string(""));
                let ns = self.avt_attr(x, "namespace")?;
                let q = self.computed_name(x, n, ns, false);
                let sep = self.avt_attr(x, "separator")?;
                let value = match self.x(x, "select")? {
                    Some(sel) => string_join_sep(sel, sep.unwrap_or_else(|| string(" "))),
                    None => {
                        let c = content(self)?;
                        let c = self.lift_content(c);
                        string_join_sep(c, sep.unwrap_or_else(|| string("")))
                    }
                };
                let validation = self.validation(x)?;
                if validation.is_complex_type(self.s.schema.as_ref()) {
                    return Err(XsltError::new(
                        "XTSE1530",
                        "the type of an xsl:attribute must be a simple type",
                    ));
                }
                validation.apply(ex(ExprKind::CompAttribute(
                    CompName::Expr(Box::new(q)),
                    Some(Box::new(value)),
                )))?
            }
            "number" => self.number(x)?,
            "result-document" => {
                // A marker item that rises to the top of the result, where
                // `transform` takes it out. It rises out of elements by
                // itself: the plan is lowered with the marker's key as
                // `LowerOptions::rising_maps`, so an element constructor
                // gives the markers of its content after the element.
                let href = self.avt_attr(x, "href")?.unwrap_or_else(|| string(""));
                // The output definition: `format`, then the serialization
                // attributes, evaluated here; `names` points to the
                // namespaces that resolve the names in them.
                // A fixed format no `xsl:output` declares is reported
                // statically, as section 25.1 allows (`XTDE1460`).
                if let Some(f) = avt_text(x, "format") {
                    let q = crate::xpath::resolve_qname(f.trim(), &x.settings.names, None)
                        .map_err(|e| XsltError::new("XTDE1460", e.to_string()))?;
                    crate::output::output_settings(self.s, Some(&(q.uri, q.local)))?;
                }
                let format = self.avt_attr(x, "format")?.unwrap_or_else(|| string(""));
                let mut settings = Vec::new();
                for a in ["method", "output-version", "use-character-maps"]
                    .into_iter()
                    .chain(crate::output::SERIALIZATION_ATTRIBUTES.iter().copied())
                {
                    if let Some(v) = self.avt_attr(x, a)? {
                        settings.push((a.to_owned(), fn_("string", vec![v])));
                    }
                }
                // The parameter document, read when the instruction runs,
                // its URI resolved against the instruction's base URI.
                if let Some(v) = self.avt_attr(x, "parameter-document")? {
                    let doc = parse_template(
                        &format!(
                            "doc(resolve-uri($Q{{{GEN_NS}}}_u, '{}'))",
                            x.settings.base_uri.replace('\'', "''")
                        ),
                        vec![("_u", fn_("string", vec![v]))],
                    )?;
                    settings.push(("parameter-document".to_owned(), doc));
                }
                // `validation` or `type`: `strict`, `lax` or a type
                // `Q{uri}local` for the result tree, which `transform`
                // builds (section 25.4.4); empty for none.
                let validated = self.validation(x)?;
                let validation = match &validated {
                    Validation::Strict => "strict".to_owned(),
                    Validation::Lax => "lax".to_owned(),
                    Validation::Type(t) => t.clone(),
                    Validation::Strip | Validation::Preserve | Validation::UntypedAtomic => {
                        String::new()
                    }
                };
                self.result_document_names.push(x.settings.names.clone());
                // In the content, `current-output-uri()` is `href`
                // resolved against the base output URI.
                let h = self.fresh("href");
                let c = content(self)?;
                let c = if self.in_template && !self.temporary {
                    let out = parse_template(
                        &format!(
                            "let $Q{{{GEN_NS}}}b := $Q{{{GEN_NS}}}{BASE_OUTPUT_VAR} return \
                             if (exists($Q{{{GEN_NS}}}b)) then resolve-uri($Q{{{GEN_NS}}}_h, $Q{{{GEN_NS}}}b) \
                             else if ($Q{{{GEN_NS}}}_h eq '') then () else Q{{http://www.w3.org/2001/XMLSchema}}anyURI($Q{{{GEN_NS}}}_h)"
                        ),
                        vec![("_h", var(h.clone()))],
                    )?;
                    let_(
                        gname("tunnel"),
                        call(MAP_NS, "put", vec![gvar("tunnel"), string(OUTPUT_KEY), out]),
                        c,
                    )
                } else {
                    c
                };
                // A validated result is also validated here, where the
                // instruction is, so that an `xsl:try` around it catches
                // an invalid one; `transform` validates the tree it
                // builds, which is the one that keeps the annotations.
                let (c, check) = if validation.is_empty() {
                    (c, None)
                } else {
                    let v = self.fresh("result");
                    let nodes = parse_template(
                        &format!(
                            "$Q{{{GEN_NS}}}_v[not(. instance of map(*) \
                             and map:contains(., '{RESULT_DOCUMENT_KEY}'))]"
                        ),
                        vec![("_v", var(v.clone()))],
                    )?;
                    let checked =
                        validated.apply(ex(ExprKind::CompDocument(Some(Box::new(nodes)))))?;
                    (var(v.clone()), Some((v, c, checked)))
                };
                let mut entries = vec![
                    (RESULT_DOCUMENT_KEY.into(), var(h.clone())),
                    ("format".into(), fn_("string", vec![format])),
                    ("settings".into(), map_of(settings)),
                    (
                        "names".into(),
                        integer(self.result_document_names.len() - 1),
                    ),
                    // Wrapped in a document node in `transform` when the
                    // output builds a tree.
                    ("value".into(), c),
                    // How `transform` validates that document.
                    ("validation".into(), string(&validation)),
                ];
                // With `xsl:try` in the stylesheet, the finished result
                // document is noted for the run under its URI: a second
                // one with that URI fails here (`XTDE1490`), where an
                // `xsl:catch` sees it, and a caught error later on does
                // not undo this one (decision `result-documents-in-try`).
                // The content is evaluated first, as an argument of the
                // map, so a result document whose content fails is never
                // noted.
                let marker = if self.keep_finished {
                    let u = self.fresh("uri");
                    entries.push((TAKEN_URI_KEY.into(), var(u.clone())));
                    let uri = parse_template(
                        &format!(
                            "let $Q{{{GEN_NS}}}b := $Q{{{GEN_NS}}}{BASE_OUTPUT_VAR} return \
                             if (exists($Q{{{GEN_NS}}}b)) then string(resolve-uri($Q{{{GEN_NS}}}_h, $Q{{{GEN_NS}}}b)) \
                             else $Q{{{GEN_NS}}}_h"
                        ),
                        vec![("_h", var(h.clone()))],
                    )?;
                    let_(
                        u.clone(),
                        // An `href` that cannot be resolved names the
                        // result as it is written.
                        try_(uri, var(h.clone())),
                        call(
                            urdr_xq_functions::URDR_NAMESPACE,
                            "result-document",
                            vec![var(u), map_of(entries)],
                        ),
                    )
                } else {
                    map_of(entries)
                };
                let marker = match check {
                    Some((v, c, checked)) => {
                        let_(v, c, if_(fn_("empty", vec![checked]), empty(), marker))
                    }
                    None => marker,
                };
                let marker = let_(h, fn_("string", vec![href]), marker);
                // In temporary output state `xsl:result-document` is
                // XTDE1480 (section 25.2): known here inside variables and
                // functions, and from the tunnel map in a template.
                let message = "xsl:result-document is evaluated in temporary output state";
                if self.temporary || !self.in_template {
                    error_call("XTDE1480", message)
                } else {
                    if_(
                        call(
                            MAP_NS,
                            "contains",
                            vec![gvar("tunnel"), string(TEMPORARY_KEY)],
                        ),
                        error_call("XTDE1480", message),
                        marker,
                    )
                }
            }
            "iterate" => self.iterate(x)?,
            // The expression is compiled when the instruction runs, and
            // reads the documents of the package the instruction is in.
            "evaluate" => {
                let e = self.evaluate(x)?;
                self.package = x.settings.package;
                self.with_documents(e)
            }
            "analyze-string" => self.analyze_string(x)?,
            "next-iteration" | "break" => {
                let Some(key) = self.iterations.last().cloned() else {
                    return Err(err(
                        "XTSE0010",
                        format!("xsl:{} is outside xsl:iterate", x.name),
                    ));
                };
                if x.name == "break" {
                    let out = match self.x(x, "select")? {
                        Some(s) => s,
                        None => content(self)?,
                    };
                    seq(vec![out, map_of(vec![(key, string("break"))])])
                } else {
                    let params = self.params_map(x, false)?;
                    map_of(vec![(key, string("next")), ("params".into(), params)])
                }
            }
            "comment" => {
                // A space goes after a `-` that another `-` follows or that
                // ends the comment (section 11.6).
                let v = self.string_value(x)?;
                let v = parse_template(
                    "let $Q{urn:urdr:xslt}c := replace(replace(string($Q{urn:urdr:xslt}_v), '--', '- -'), '--', '- -') \
                     return if (ends-with($Q{urn:urdr:xslt}c, '-')) then $Q{urn:urdr:xslt}c || ' ' else $Q{urn:urdr:xslt}c",
                    vec![("_v", v)],
                )?;
                ex(ExprKind::CompComment(Some(Box::new(v))))
            }
            "processing-instruction" => {
                let n = self.avt_attr(x, "name")?.unwrap_or_else(|| string(""));
                let v = self.string_value(x)?;
                let text = "let $Q{urn:urdr:xslt}n := normalize-space($Q{urn:urdr:xslt}_name) \
                     return if ($Q{urn:urdr:xslt}n castable as Q{http://www.w3.org/2001/XMLSchema}NCName \
                                and lower-case($Q{urn:urdr:xslt}n) ne 'xml') then $Q{urn:urdr:xslt}n \
                     else error(QName('http://www.w3.org/2005/xqt-errors', 'err:XTDE0890'), \
                                '''' || $Q{urn:urdr:xslt}n || ''' is not a valid processing-instruction name')";
                let name = parse_template(text, vec![("_name", n)])?;
                // A space goes between the `?` and `>` of `?>` (section
                // 11.7).
                let v = parse_template(
                    "replace(string($Q{urn:urdr:xslt}_v), '\\?>', '? >')",
                    vec![("_v", v)],
                )?;
                ex(ExprKind::CompPi(
                    CompName::Expr(Box::new(name)),
                    Some(Box::new(v)),
                ))
            }
            "namespace" => {
                let n = self.avt_attr(x, "name")?.unwrap_or_else(|| string(""));
                let v = self.string_value(x)?;
                // XTDE0920: not a prefix, or xmlns; XTDE0925: the xml
                // prefix and namespace not together; XTDE0930: an empty
                // namespace for a prefix; XTDE0905: the xmlns namespace,
                // or a value outside the lexical space of xs:anyURI, which
                // in XSD 1.1 holds nearly every string (decision
                // `xsd-version`), so `####` is a namespace.
                let text = "let $Q{urn:urdr:xslt}n := normalize-space($Q{urn:urdr:xslt}_name) \
                     let $Q{urn:urdr:xslt}v := string($Q{urn:urdr:xslt}_value) \
                     let $Q{urn:urdr:xslt}x := 'http://www.w3.org/XML/1998/namespace' \
                     let $Q{urn:urdr:xslt}c := \
                       if (not($Q{urn:urdr:xslt}n eq '' or $Q{urn:urdr:xslt}n castable as Q{http://www.w3.org/2001/XMLSchema}NCName) \
                           or $Q{urn:urdr:xslt}n eq 'xmlns') then 'XTDE0920' \
                       else if (($Q{urn:urdr:xslt}n eq 'xml') ne ($Q{urn:urdr:xslt}v eq $Q{urn:urdr:xslt}x)) then 'XTDE0925' \
                       else if ($Q{urn:urdr:xslt}v eq '') then 'XTDE0930' \
                       else if ($Q{urn:urdr:xslt}v eq 'http://www.w3.org/2000/xmlns/' \
                         or not($Q{urn:urdr:xslt}v castable as Q{http://www.w3.org/2001/XMLSchema}anyURI)) then 'XTDE0905' \
                       else () \
                     return if (exists($Q{urn:urdr:xslt}c)) \
                       then error(QName('http://www.w3.org/2005/xqt-errors', 'err:' || $Q{urn:urdr:xslt}c), \
                                  'xsl:namespace cannot bind ''' || $Q{urn:urdr:xslt}n || ''' to ''' || $Q{urn:urdr:xslt}v || '''') \
                     else $Q{urn:urdr:xslt}n";
                let value = self.fresh("nsvalue");
                let name =
                    parse_template(text, vec![("_name", n), ("_value", var(value.clone()))])?;
                let_(
                    value.clone(),
                    v,
                    ex(ExprKind::CompNamespace(
                        CompName::Expr(Box::new(name)),
                        Some(Box::new(var(value))),
                    )),
                )
            }
            "document" => {
                let validation = self.validation(x)?;
                let c = validation.content(content(self)?);
                validation.apply(ex(ExprKind::CompDocument(Some(Box::new(c)))))?
            }
            "copy" => {
                let sel = self.x(x, "select")?;
                let validation = self.validation(x)?;
                let sets = self.use_attribute_sets(x, x.text("use-attribute-sets"))?;
                // A `select` changes the focus, which clears the current
                // template rule.
                let absent = self.rule_absent;
                self.rule_absent |= sel.is_some();
                let body = content(self);
                self.rule_absent = absent;
                let c = validation.content(attributes_first(seq(vec![sets, body?])));
                let dot = || ex(ExprKind::ContextItem);
                // `copy-namespaces="no"` leaves out the element's own
                // namespaces; namespace fixup adds those its names use.
                let own = if no(x, "copy-namespaces") {
                    empty()
                } else {
                    copy_namespaces(dot())
                };
                let v = self.fresh("content");
                let element = inheriting(
                    v,
                    !no(x, "inherit-namespaces"),
                    seq(vec![own, c.clone()]),
                    |c| {
                        copy_base(
                            dot(),
                            ex(ExprKind::CompElement(
                                CompName::Expr(Box::new(fn_("node-name", vec![dot()]))),
                                Some(Box::new(c)),
                            )),
                        )
                    },
                );
                let copy = if_(
                    instance_of(
                        dot(),
                        KindTest::Element {
                            name: None,
                            ty: None,
                        },
                    ),
                    element,
                    if_(
                        instance_of(dot(), KindTest::Document(None)),
                        copy_base(dot(), ex(ExprKind::CompDocument(Some(Box::new(c))))),
                        // Any other node is copied whole, and an atomic
                        // value or function stays as it is.
                        self.copied_item(x, &validation)?,
                    ),
                );
                // The copy validated as `validation` or `type` says
                // (section 25.4).
                let copy = validation.apply(copy)?;
                match sel {
                    // More than one item selected is XTTE3180.
                    Some(s) => parse_template(
                        &format!(
                            "let $Q{{{GEN_NS}}}copied := $Q{{{GEN_NS}}}_select \
                             return if (count($Q{{{GEN_NS}}}copied) gt 1) \
                               then error(QName('{ERR_NS}', 'err:XTTE3180'), 'the select expression of xsl:copy gives more than one item') \
                               else $Q{{{GEN_NS}}}copied ! $Q{{{GEN_NS}}}_copy"
                        ),
                        vec![("_select", s), ("_copy", copy)],
                    )?,
                    // Without a context item it is a type error.
                    None => {
                        let item = ex(ExprKind::TryCatch {
                            body: Some(Box::new(dot())),
                            catches: vec![urdr_xq_syntax::ast::CatchClause {
                                tests: vec![NameTest::Name(name(crate::names::ERR_NS, "XPDY0002"))],
                                body: error_call(
                                    "XTTE0945",
                                    "xsl:copy has no context item to copy",
                                ),
                            }],
                        });
                        // The focus does not change: position() stays.
                        if_(fn_("exists", vec![item]), copy, empty())
                    }
                }
            }
            "try" => {
                let b: Vec<&Instr> = body(x)
                    .into_iter()
                    .filter(|c| !matches!(c, Instr::Xsl(c) if c.name == "catch"))
                    .collect();
                let clauses: Vec<(&XslElement, Vec<NameTest>)> = children(x, "catch")
                    .map(|c| {
                        let tests = match c.text("errors") {
                            None => vec![NameTest::Any],
                            Some(list) => list
                                .split_whitespace()
                                .map(|t| {
                                    if t == "*" {
                                        NameTest::Any
                                    } else if let Some(local) = t.strip_prefix("*:") {
                                        NameTest::Local(local.to_owned())
                                    } else {
                                        match resolve_qname(t, &c.settings.names, None) {
                                            Ok(n) => NameTest::Name(name(&n.uri, &n.local)),
                                            Err(_) => NameTest::Any,
                                        }
                                    }
                                })
                                .collect(),
                        };
                        (c, tests)
                    })
                    .collect();
                // With `rollback-output="no"` what an instruction of the
                // `xsl:try` has written is not taken back (decision
                // `try-without-rollback`). Only in final output state,
                // which a template knows from its tunnel map, and only
                // for a sequence constructor that is delivered piece by
                // piece: one with `xsl:on-empty` or `xsl:on-non-empty`
                // is known whole.
                let committed = no(x, "rollback-output")
                    && x.text("select").is_none()
                    && self.in_template
                    && !self.temporary
                    && !b.iter().any(|i| conditional(i).is_some());
                let main = match self.x(x, "select")? {
                    Some(s) => s,
                    None if committed => {
                        let caught: Vec<NameTest> =
                            clauses.iter().flat_map(|(_, t)| t.clone()).collect();
                        let fin = self.fresh("final");
                        let main = self.committed_constructor(&b, None, &fin, &caught)?;
                        let temporary = call(
                            MAP_NS,
                            "contains",
                            vec![gvar("tunnel"), string(TEMPORARY_KEY)],
                        );
                        let_(fin, fn_("not", vec![temporary]), main)
                    }
                    None => self.constructor(&b)?,
                };
                let mut catches = Vec::new();
                if committed {
                    // The error [`uncaught_after`] raised: no `xsl:catch`
                    // of this `xsl:try` sees it.
                    let mut raise = parse_template(
                        &format!(
                            "error(QName('{}', 'err:XTDE3530'), $err:description, $err:value)",
                            crate::names::ERR_NS
                        ),
                        Vec::new(),
                    )?;
                    no_place(&mut raise);
                    catches.push(urdr_xq_syntax::ast::CatchClause {
                        tests: vec![NameTest::Name(gname(NO_ROLLBACK))],
                        body: raise,
                    });
                }
                for (c, tests) in clauses {
                    let value = match self.x(c, "select")? {
                        Some(s) => s,
                        None => self.constructor(&body(c))?,
                    };
                    catches.push(urdr_xq_syntax::ast::CatchClause { tests, body: value });
                }
                ex(ExprKind::TryCatch {
                    body: Some(Box::new(xslt_error_codes(main))),
                    catches,
                })
            }
            "map" => map_constructor(content(self)?)?,
            "map-entry" => {
                let key = self.x(x, "key")?.unwrap_or_else(empty);
                let value = match self.x(x, "select")? {
                    Some(s) => s,
                    None => content(self)?,
                };
                ex(ExprKind::Map(vec![(key, value)]))
            }
            "next-match" | "apply-imports" => {
                let key = if x.name == "next-match" {
                    NEXT_KEY
                } else {
                    IMPORTS_KEY
                };
                if self.in_named_template() {
                    // The current template rule is the caller's; it
                    // passes the continuation along as a function.
                    let params = self.params_map(x, false)?;
                    let tunnel = self.params_map(x, true)?;
                    let f = gname("next-fn");
                    return Ok(let_(
                        f.clone(),
                        call(MAP_NS, "get", vec![gvar("tunnel"), string(key)]),
                        if_(
                            fn_("exists", vec![var(f.clone())]),
                            ex(ExprKind::DynamicCall {
                                base: Box::new(var(f)),
                                args: vec![Argument::Expr(params), Argument::Expr(tunnel)],
                            }),
                            error_call(
                                "XTDE0560",
                                &format!(
                                    "xsl:{} is used where there is no current template rule",
                                    x.name
                                ),
                            ),
                        ),
                    ));
                }
                let (Some(m), Some(k), false) =
                    (self.current_mode, self.current_rule, self.rule_absent)
                else {
                    return Ok(error_call(
                        "XTDE0560",
                        &format!(
                            "xsl:{} is used where there is no current template rule",
                            x.name
                        ),
                    ));
                };
                let chain = self.chain_after(m, k, x.name == "next-match");
                let params = self.params_map(x, false)?;
                let tunnel = self.params_map(x, true)?;
                call(
                    GEN_NS,
                    &chain,
                    vec![
                        try_(ex(ExprKind::ContextItem), empty()),
                        try_(fn_("position", Vec::new()), integer(1)),
                        try_(fn_("last", Vec::new()), integer(1)),
                        params,
                        tunnel,
                    ],
                )
            }
            other => return Err(nimp(format!("xsl:{other}"))),
        })
    }

    /// Replaces `accumulator-before($name)` and `accumulator-after($name)`
    /// by calls of `gen:accumulator($name, ., $after)`, with a literal
    /// name resolved here and a computed one when the call runs.
    fn bind_accumulators(&self, e: &mut Expr) {
        let names = self.names.clone();
        let namespaces = map_of(
            names
                .namespaces
                .iter()
                .map(|(p, u)| (p.clone(), string(u)))
                .collect(),
        );
        let _ = walk_exprs(e, &mut |x| {
            let ExprKind::FunctionCall { name, args } = &x.kind else {
                return Ok(());
            };
            let after = if is_fn(name, "accumulator-after") {
                true
            } else if is_fn(name, "accumulator-before") {
                false
            } else {
                return Ok(());
            };
            let [Argument::Expr(a)] = args.as_slice() else {
                return Ok(());
            };
            let key = match &a.kind {
                ExprKind::Literal(Literal::String(t)) => match resolve_qname(t, &names, None) {
                    Ok(q) => string(&format!("Q{{{}}}{}", q.uri, q.local)),
                    Err(_) => string(t),
                },
                _ => match parse_template(
                    "let $c := normalize-space($Q{urn:urdr:xslt}_a) return \
                     if (starts-with($c, 'Q{')) then $c \
                     else if (contains($c, ':')) then \
                       'Q{' || $Q{urn:urdr:xslt}_ns(substring-before($c, ':')) || '}' || substring-after($c, ':') \
                     else 'Q{}' || $c",
                    vec![("_a", a.clone()), ("_ns", namespaces.clone())],
                ) {
                    Ok(k) => k,
                    Err(_) => return Ok(()),
                },
            };
            // Without a context item the call is XTDE3350.
            let Ok(context) = parse_template(
                &format!(
                    "try {{ . }} catch err:XPDY0002 {{ \
                       error(QName('{}', 'err:XTDE3350'), \
                             'accumulator-before and accumulator-after need a context item') }}",
                    crate::names::ERR_NS
                ),
                Vec::new(),
            ) else {
                return Ok(());
            };
            *x = call(
                GEN_NS,
                "accumulator",
                vec![
                    key,
                    context,
                    if after {
                        fn_("true", Vec::new())
                    } else {
                        false_()
                    },
                ],
            );
            Ok(())
        });
    }

    /// `gen:accumulator($name, $node, $after)`: the value of the
    /// accumulator named `$name` (`Q{uri}local`) before or after the
    /// descendants of `$node` (section 18.2).
    fn accumulator_dispatcher(&mut self) -> Result<PrologDecl> {
        let mut body = error_call("XTDE3340", "there is no accumulator with this name");
        for i in (0..self.accumulators.len()).rev() {
            body = if_(
                binary(
                    BinaryOp::ValEq,
                    gvar("name"),
                    string(&self.accumulators[i].0),
                ),
                if_(
                    call(
                        urdr_xq_functions::URDR_NAMESPACE,
                        "accumulator-applicable",
                        vec![gvar("node"), gvar("name")],
                    ),
                    // An accumulator rule that needs its own
                    // accumulator's value at the same node is XTDE3400.
                    // A value that is known already, such as the value
                    // before a node in a rule of its end phase, is no
                    // circularity.
                    guarded(
                        fn_(
                            "string-join",
                            vec![
                                seq(vec![
                                    string(&format!("accumulator {}", self.accumulators[i].0)),
                                    fn_("generate-id", vec![gvar("node")]),
                                    fn_("string", vec![gvar("after")]),
                                ]),
                                string(" "),
                            ],
                        ),
                        "XTDE3400",
                        call(
                            GEN_NS,
                            &format!("acc{i}"),
                            vec![gvar("node"), gvar("after")],
                        ),
                    )?,
                    error_call(
                        "XTDE3362",
                        "the accumulator does not apply to the tree of the context node",
                    ),
                ),
                body,
            );
        }
        // A node of a copy made by `fn:copy-of` or `fn:snapshot` has the
        // values of the node it was copied from ("Copying Accumulator
        // Values").
        let body = let_(
            gname("node"),
            call(
                urdr_xq_functions::URDR_NAMESPACE,
                "accumulator-original",
                vec![gvar("node")],
            ),
            body,
        );
        let body = if_(
            instance_of(gvar("node"), KindTest::AnyKind),
            if_(
                parse_template(
                    "$Q{urn:urdr:xslt}node instance of attribute() or $Q{urn:urdr:xslt}node instance of namespace-node()",
                    Vec::new(),
                )?,
                error_call(
                    "XTTE3360",
                    "accumulator-before and accumulator-after need a node other than an attribute or namespace node",
                ),
                body,
            ),
            error_call(
                "XTTE3360",
                "accumulator-before and accumulator-after need a context node",
            ),
        );
        Ok(PrologDecl::Function {
            annotations: Vec::new(),
            name: gname("accumulator"),
            params: ["name", "node", "after"]
                .into_iter()
                .map(|n| Param {
                    name: gname(n),
                    ty: None,
                })
                .collect(),
            ret: None,
            external: false,
            body: Some(body),
            span: sp(),
        })
    }

    /// The functions of accumulator `i`: `acc{i}($node, $after)`, which
    /// walks the tree of `$node` from its root, and `acc{i}-start` and
    /// `acc{i}-end`, which apply the rules of a phase to one node.
    fn accumulator_functions(&mut self, i: usize) -> Result<Vec<PrologDecl>> {
        let a = self.accumulators[i].1;
        let ty = type_attr(a);
        let mut out = Vec::new();
        // The rules of each phase, best first: higher default priority,
        // then later in the declaration.
        for phase in ["start", "end"] {
            let mut rules: Vec<(f64, usize, Expr, &XslElement)> = Vec::new();
            for (k, r) in children(a, "accumulator-rule").enumerate() {
                let p = r.text("phase").map_or("start", str::trim);
                if p != phase {
                    continue;
                }
                let Some(pattern) = pattern_attr(r, "match") else {
                    continue;
                };
                for alt in alternatives(pattern) {
                    rules.push((default_priority(&alt), k, alt, r));
                }
            }
            rules.sort_by(|x, y| {
                y.0.partial_cmp(&x.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(y.1.cmp(&x.1))
            });
            let mut chain = gvar("v");
            for (_, _, pattern, r) in rules.into_iter().rev() {
                self.names = r.settings.names.clone();
                self.package = r.settings.package;
                self.compat = r.settings.backwards_compatible() || r.settings.forwards_compatible();
                self.collation = r.settings.default_collation.clone();
                self.base_uri.clone_from(&r.settings.base_uri);
                let test = self.matches(&pattern, gvar("n"));
                // A rule that always asks for the value it is computing
                // is a cycle whenever it fires, which is reported here
                // (section 18.2.1 allows a cycle to be reported
                // statically). The value before a node is known in a rule
                // of the end phase.
                if let Some(select) = expr_attr(r, "select")?
                    && needs_own_value(
                        &select,
                        &r.settings.names,
                        &self.accumulators[i].0,
                        phase == "end",
                    )
                {
                    return Err(XsltError::new(
                        "XTDE3400",
                        format!(
                            "a rule of the accumulator {} needs the accumulator's own value at the node it matches",
                            self.accumulators[i].0
                        ),
                    ));
                }
                let value = match self.x(r, "select")? {
                    Some(s) => s,
                    None => {
                        let absent = std::mem::replace(&mut self.rule_absent, true);
                        let c = self.constructor(&body(r));
                        self.rule_absent = absent;
                        c?
                    }
                };
                // `$value` is the accumulator's value so far.
                let value = let_(name("", "value"), gvar("v"), map_op(gvar("n"), value));
                let value = coerce(value, ty.as_ref(), "XPTY0004");
                chain = if_(pattern_try(test), value, chain);
            }
            out.push(PrologDecl::Function {
                annotations: Vec::new(),
                name: gname(&format!("acc{i}-{phase}")),
                params: ["n", "v"]
                    .into_iter()
                    .map(|n| Param {
                        name: gname(n),
                        ty: None,
                    })
                    .collect(),
                ret: None,
                external: false,
                body: Some(chain),
                span: sp(),
            });
        }
        // The walk: the value at `$t` is found by visiting the tree in
        // document order, each node before and after its descendants;
        // attributes and namespace nodes are not visited.
        let walk = parse_template(
            &format!(
                "let $v1 := Q{{{GEN_NS}}}acc{i}-start($Q{{{GEN_NS}}}n, $Q{{{GEN_NS}}}v) return \
                 if ($Q{{{GEN_NS}}}n is $Q{{{GEN_NS}}}t and not($Q{{{GEN_NS}}}after)) then map {{ 'v': $v1, 'found': true() }} \
                 else let $r := fold-left($Q{{{GEN_NS}}}n/node(), map {{ 'v': $v1, 'found': false() }}, \
                   function($acc, $c) {{ if ($acc?found) then $acc \
                     else Q{{{GEN_NS}}}acc{i}-walk($c, $acc?v, $Q{{{GEN_NS}}}t, $Q{{{GEN_NS}}}after) }}) \
                 return if ($r?found) then $r \
                 else map {{ 'v': Q{{{GEN_NS}}}acc{i}-end($Q{{{GEN_NS}}}n, $r?v), 'found': $Q{{{GEN_NS}}}n is $Q{{{GEN_NS}}}t }}"
            ),
            Vec::new(),
        )?;
        out.push(PrologDecl::Function {
            annotations: Vec::new(),
            name: gname(&format!("acc{i}-walk")),
            params: ["n", "v", "t", "after"]
                .into_iter()
                .map(|n| Param {
                    name: gname(n),
                    ty: None,
                })
                .collect(),
            ret: None,
            external: false,
            body: Some(walk),
            span: sp(),
        });
        self.names = a.settings.names.clone();
        self.package = a.settings.package;
        self.compat = a.settings.backwards_compatible() || a.settings.forwards_compatible();
        self.collation = a.settings.default_collation.clone();
        self.base_uri.clone_from(&a.settings.base_uri);
        let initial = self.x(a, "initial-value")?.unwrap_or_else(empty);
        let initial = coerce(map_op(gvar("root"), initial), ty.as_ref(), "XPTY0004");
        // Every value of a tree, found in one visit and kept for the run:
        // `acc{i}-all($root)` is a map from `generate-id` of each node to
        // `[before, after]`. Without it each call would walk the tree
        // from its root again.
        let g = |n: &str| format!("Q{{{GEN_NS}}}{n}");
        let fill = parse_template(
            &format!(
                "let $before := {start}(${n}, ${s}?v) \
                 let $r := fold-left(${n}/node(), map {{ 'v': $before, 'm': ${s}?m }}, \
                   function($acc, $c) {{ {fill}($c, $acc) }}) \
                 let $after := {end}(${n}, $r?v) \
                 return map {{ 'v': $after, 'm': map:put($r?m, generate-id(${n}), [$before, $after]) }}",
                start = g(&format!("acc{i}-start")),
                end = g(&format!("acc{i}-end")),
                fill = g(&format!("acc{i}-fill")),
                n = g("n"),
                s = g("s"),
            ),
            Vec::new(),
        )?;
        out.push(PrologDecl::Function {
            annotations: Vec::new(),
            name: gname(&format!("acc{i}-fill")),
            params: ["n", "s"]
                .into_iter()
                .map(|n| Param {
                    name: gname(n),
                    ty: None,
                })
                .collect(),
            ret: None,
            external: false,
            body: Some(fill),
            span: sp(),
        });
        let all = guarded(
            parse_template(
                &format!("'accumulator tree {i} ' || generate-id(${})", g("root")),
                Vec::new(),
            )?,
            "XTDE3400",
            parse_template(
                &format!(
                    "{}(${root}, map {{ 'v': ${init}, 'm': map {{}} }})?m",
                    g(&format!("acc{i}-fill")),
                    root = g("root"),
                    init = g("_initial"),
                ),
                vec![("_initial", initial.clone())],
            )?,
        )?;
        out.push(PrologDecl::Function {
            annotations: vec![urdr_xq_syntax::ast::Annotation {
                name: name(
                    urdr_xq_plan::MEMO_ANNOTATION.0,
                    urdr_xq_plan::MEMO_ANNOTATION.1,
                ),
                values: Vec::new(),
            }],
            name: gname(&format!("acc{i}-all")),
            params: vec![Param {
                name: gname("root"),
                ty: None,
            }],
            ret: None,
            external: false,
            body: Some(all),
            span: sp(),
        });
        // A rule that fails, or that asks for a value of its own
        // accumulator while the tree is being visited, leaves the walk as
        // far as the node: it finds the values before the failure and
        // raises the error at the node that has it.
        let entry = parse_template(
            &format!(
                "let ${root} := root(${node}) \
                 let $all := try {{ {all}(${root}) }} catch * {{ () }} \
                 let $e := if (exists($all)) then $all(generate-id(${node})) else () \
                 return if (exists($e)) then $e(if (${after}) then 2 else 1) \
                 else {walk}(${root}, ${init}, ${node}, ${after})?v",
                root = g("root"),
                node = g("node"),
                after = g("after"),
                init = g("_initial"),
                all = g(&format!("acc{i}-all")),
                walk = g(&format!("acc{i}-walk")),
            ),
            vec![("_initial", initial)],
        )?;
        out.push(PrologDecl::Function {
            annotations: Vec::new(),
            name: gname(&format!("acc{i}")),
            params: ["node", "after"]
                .into_iter()
                .map(|n| Param {
                    name: gname(n),
                    ty: None,
                })
                .collect(),
            ret: None,
            external: false,
            body: Some(entry),
            span: sp(),
        });
        Ok(out)
    }

    /// `xsl:merge` (section 15). Each item of each merge input sequence
    /// becomes a record `map { 's': source, 'p': position, 'item': item,
    /// 'k1': key 1, ... }`; an input not sorted by its keys is XTDE2220
    /// unless `sort-before-merge` sorts it. The records of all sources,
    /// in source order, are sorted stably by key and cut into groups of
    /// equal keys, and the action runs once per group with the group's
    /// first item as the context item.
    fn merge(&mut self, x: &XslElement) -> Result<Expr> {
        let sources: Vec<&XslElement> = children(x, "merge-source").collect();
        let Some(action) = children(x, "merge-action").next() else {
            return Err(err("XTSE0010", "xsl:merge needs an xsl:merge-action"));
        };
        let key_count = sources
            .first()
            .map_or(0, |s| children(s, "merge-key").count());
        if sources
            .iter()
            .any(|s| children(s, "merge-key").count() != key_count)
        {
            return Err(err(
                "XTSE2200",
                "every xsl:merge-source of an xsl:merge needs the same number of xsl:merge-key elements",
            ));
        }
        // Names of the sources, for `current-merge-group($name)`.
        let mut names = Vec::new();
        for (i, src) in sources.iter().enumerate() {
            let n = src
                .text("name")
                .map_or_else(|| format!("#{i}"), |n| n.trim().to_owned());
            if names.contains(&n) {
                return Err(err(
                    "XTSE3190",
                    "two xsl:merge-source elements of an xsl:merge have the same name",
                ));
            }
            names.push(n);
        }
        let mut lets = Vec::new();
        // The attributes of corresponding keys must be the same in every
        // source (XTDE2210): fixed ones are compared now, computed ones
        // when the merge runs.
        const KEY_ATTRS: [&str; 5] = ["order", "collation", "lang", "case-order", "data-type"];
        let mut dynamic_checks = Vec::new();
        for j in 0..key_count {
            for attr in KEY_ATTRS {
                let mut values = Vec::new();
                let mut fixed = true;
                for src in &sources {
                    let k = children(src, "merge-key").nth(j);
                    let Some(k) = k else { continue };
                    match (k.attr(attr), avt_text(k, attr)) {
                        (None, _) => values.push(string("#absent")),
                        (Some(_), Some(t)) => values.push(string(t.trim())),
                        (Some(_), None) => {
                            fixed = false;
                            let v = self.avt_attr(k, attr)?.unwrap_or_else(|| string(""));
                            values.push(fn_("normalize-space", vec![v]));
                        }
                    }
                }
                if fixed {
                    let texts: Vec<Option<String>> = sources
                        .iter()
                        .filter_map(|src| children(src, "merge-key").nth(j))
                        .map(|k| {
                            k.attr(attr)
                                .map(|_| avt_text(k, attr).unwrap_or_default().trim().to_owned())
                        })
                        .collect();
                    if texts.windows(2).any(|w| w[0] != w[1]) {
                        return Err(err(
                            "XTDE2210",
                            format!("the merge keys of xsl:merge differ in their {attr} attribute"),
                        ));
                    }
                } else if values.len() > 1 {
                    let first = values[0].clone();
                    for v in &values[1..] {
                        dynamic_checks.push(binary(BinaryOp::ValNe, first.clone(), v.clone()));
                    }
                }
            }
        }
        // How keys compare: ascending or descending, from the first
        // source's keys, fixed or decided when the merge runs; and the
        // collation, fixed.
        enum Order {
            Fixed(bool),
            Computed(Name),
        }
        let mut orders = Vec::new();
        let mut collations = Vec::new();
        // A computed collation is evaluated once; keys are then sorted
        // and compared by their collation keys, `c1`, `c2`... in each
        // record, beside the keys themselves.
        let mut computed_collations: Vec<Option<Name>> = Vec::new();
        if let Some(first) = sources.first() {
            for k in children(first, "merge-key") {
                orders.push(match k.attr("order") {
                    None => Order::Fixed(false),
                    Some(_) => match avt_text(k, "order") {
                        Some(t) => Order::Fixed(t.trim() == "descending"),
                        None => {
                            let v = self.fresh("descending");
                            let o = self.avt_attr(k, "order")?.unwrap_or_else(|| string(""));
                            lets.push(LetBinding {
                                var: v.clone(),
                                ty: None,
                                expr: binary(
                                    BinaryOp::ValEq,
                                    fn_("normalize-space", vec![o]),
                                    string("descending"),
                                ),
                            });
                            Order::Computed(v)
                        }
                    },
                });
                let mut computed_collation = None;
                collations.push(match k.attr("collation") {
                    Some(_) => match avt_text(k, "collation") {
                        Some(c) => Some(c),
                        None => {
                            let v = self.fresh("collation");
                            let c = self.avt_attr(k, "collation")?.unwrap_or_else(|| string(""));
                            lets.push(LetBinding {
                                var: v.clone(),
                                ty: None,
                                expr: fn_("string", vec![c]),
                            });
                            computed_collation = Some(v);
                            None
                        }
                    },
                    None => lang_collation(k),
                });
                computed_collations.push(computed_collation);
            }
        }
        let computed: Vec<Name> = orders
            .iter()
            .filter_map(|o| match o {
                Order::Computed(v) => Some(v.clone()),
                Order::Fixed(_) => None,
            })
            .collect();
        if computed.len() > 3 {
            return Err(nimp("more than three computed merge key orders"));
        }
        // `input` sorted by key, for each choice of the computed orders.
        let key_field = |j: usize| {
            if computed_collations.get(j).is_some_and(Option::is_some) {
                format!("c{}", j + 1)
            } else {
                format!("k{}", j + 1)
            }
        };
        let sort = |input: &Expr, r: &Name, ret: Expr| -> Expr {
            let one = |choice: &[bool]| {
                let mut c = choice.iter();
                let specs = orders
                    .iter()
                    .zip(&collations)
                    .enumerate()
                    .map(|(j, (o, collation))| OrderSpec {
                        expr: call(MAP_NS, "get", vec![var(r.clone()), string(&key_field(j))]),
                        descending: Some(match o {
                            Order::Fixed(d) => *d,
                            Order::Computed(_) => c.next().copied().unwrap_or(false),
                        }),
                        empty_greatest: Some(false),
                        collation: collation.clone(),
                    })
                    .collect();
                ex(ExprKind::Flwor {
                    clauses: vec![
                        Clause::For(vec![ForBinding {
                            var: r.clone(),
                            ty: None,
                            allowing_empty: false,
                            position: None,
                            expr: input.clone(),
                        }]),
                        Clause::OrderBy {
                            stable: true,
                            specs,
                        },
                    ],
                    ret: Box::new(ret.clone()),
                })
            };
            fn choose(
                k: usize,
                computed: &[Name],
                choice: &mut Vec<bool>,
                one: &dyn Fn(&[bool]) -> Expr,
            ) -> Expr {
                if k == computed.len() {
                    return one(choice);
                }
                choice.push(true);
                let desc = choose(k + 1, computed, choice, one);
                choice.pop();
                choice.push(false);
                let asc = choose(k + 1, computed, choice, one);
                choice.pop();
                if_(var(computed[k].clone()), desc, asc)
            }
            choose(0, &computed, &mut Vec::new(), &one)
        };
        let mut all = Vec::new();
        for (i, src) in sources.iter().enumerate() {
            // A source declared streamable merges snapshots of the
            // selected nodes, whether or not it is streamed (section
            // 15.4).
            let snapshots = src.attr("for-each-source").is_some()
                && src
                    .text("streamable")
                    .is_some_and(|v| matches!(v.trim(), "yes" | "true" | "1"));
            let sel = if snapshots {
                let _ = self.x(src, "select")?;
                expr_attr(src, "select")?.map(|x| {
                    let x = self.prepare(fn_("snapshot", vec![x]));
                    self.compat(&src.settings, x)
                })
            } else {
                self.x(src, "select")?
            }
            .unwrap_or_else(empty);
            // The merge input sequences, each as a one-member array.
            let arr = |e: Expr| ex(ExprKind::SquareArray(vec![e]));
            if src.attr("for-each-item").is_some() && src.attr("for-each-source").is_some() {
                return Err(err(
                    "XTSE3195",
                    "an xsl:merge-source cannot have both for-each-item and for-each-source",
                ));
            }
            // `validation` and `type` apply to the documents
            // `for-each-source` reads (section 15.3).
            if src.attr("for-each-source").is_none()
                && (src.attr("validation").is_some() || src.attr("type").is_some())
            {
                return Err(err(
                    "XTSE0020",
                    "validation and type are allowed on an xsl:merge-source only with for-each-source",
                ));
            }
            let inputs = if let Some(each) = self.x(src, "for-each-item")? {
                map_op(each, arr(sel))
            } else if let Some(uris) = self.x(src, "for-each-source")? {
                let base = src.settings.base_uri.clone();
                let docs = parse_template(
                    "for $u in (function($s as xs:string*) as xs:string* { $s })($Q{urn:urdr:xslt}_u) return doc(resolve-uri($u, $Q{urn:urdr:xslt}_b))",
                    vec![("_u", uris), ("_b", string(&base))],
                )?;
                // Read with the whitespace rules of the package the
                // `xsl:merge-source` is in.
                self.package = src.settings.package;
                let docs = self.with_documents(docs);
                let docs = self.validate_sources(src, docs)?;
                let docs = self.use_accumulators(docs, Some(src));
                map_op(docs, arr(sel))
            } else {
                arr(sel)
            };
            let item = self.fresh("item");
            let p = self.fresh("p");
            let mut entries = vec![
                ("s".to_owned(), integer(i + 1)),
                ("p".to_owned(), var(p.clone())),
                ("item".to_owned(), var(item.clone())),
            ];
            for (j, k) in children(src, "merge-key").enumerate() {
                let key = match self.x(k, "select")? {
                    Some(sel) => sel,
                    None => self.temporary_constructor(&body(k))?,
                };
                let key = map_op(var(item.clone()), key);
                let data_type = match k.attr("data-type") {
                    None => string(""),
                    Some(_) => match avt_text(k, "data-type") {
                        Some(t) => string(t.trim()),
                        None => {
                            let v = self.avt_attr(k, "data-type")?.unwrap_or_else(|| string(""));
                            fn_("normalize-space", vec![v])
                        }
                    },
                };
                // A key is one atomic value at most (XTTE1020).
                let key = parse_template(
                    "let $k := data($Q{urn:urdr:xslt}_k) ! (if (. instance of xs:untypedAtomic) then string(.) else .) \
                     return if (count($k) gt 1) \
                       then error(QName('http://www.w3.org/2005/xqt-errors', 'err:XTTE1020'), 'a merge key has more than one item') \
                     else let $t := $Q{urn:urdr:xslt}_t return \
                       if ($t eq 'number') then number($k) \
                       else if ($t eq 'text') then string($k) else $k",
                    vec![("_k", key), ("_t", data_type)],
                )?;
                if let Some(c) = computed_collations.get(j).cloned().flatten() {
                    let collated = parse_template(
                        "let $k := $Q{urn:urdr:xslt}_k return \
                         if ($k instance of xs:string or $k instance of xs:anyURI) \
                         then collation-key(string($k), $Q{urn:urdr:xslt}_c) else $k",
                        vec![("_k", key.clone()), ("_c", var(c))],
                    )?;
                    entries.push((format!("c{}", j + 1), collated));
                }
                entries.push((format!("k{}", j + 1), key));
            }
            let (input, keyed, r) = (self.fresh("input"), self.fresh("keyed"), self.fresh("r"));
            // The records of one input sequence.
            let records = ex(ExprKind::Flwor {
                clauses: vec![Clause::For(vec![ForBinding {
                    var: item.clone(),
                    ty: None,
                    allowing_empty: false,
                    position: Some(p),
                    expr: call(
                        "http://www.w3.org/2005/xpath-functions/array",
                        "get",
                        vec![var(input.clone()), integer(1)],
                    ),
                }])],
                ret: Box::new(map_of(entries)),
            });
            let checked = if src
                .text("sort-before-merge")
                .is_some_and(|v| matches!(v.trim(), "yes" | "true" | "1"))
            {
                sort(&var(keyed.clone()), &r, var(r.clone()))
            } else {
                let positions = sort(
                    &var(keyed.clone()),
                    &r,
                    call(MAP_NS, "get", vec![var(r.clone()), string("p")]),
                );
                // An input out of order is an error where the merge
                // reaches it: the groups before it are processed first,
                // so the records stop at the last one in order, and a
                // marker with its keys follows (XTDE2220).
                let i = self.fresh("i");
                let pair = parse_template(
                    "subsequence($Q{urn:urdr:xslt}_keyed, $Q{urn:urdr:xslt}_i - 1, 2)",
                    vec![("_keyed", var(keyed.clone())), ("_i", var(i.clone()))],
                )?;
                let first = sort(
                    &pair,
                    &r,
                    call(MAP_NS, "get", vec![var(r.clone()), string("p")]),
                );
                let bad = ex(ExprKind::Flwor {
                    clauses: vec![
                        Clause::For(vec![ForBinding {
                            var: i.clone(),
                            ty: None,
                            allowing_empty: false,
                            position: None,
                            expr: parse_template(
                                "2 to count($Q{urn:urdr:xslt}_keyed)",
                                vec![("_keyed", var(keyed.clone()))],
                            )?,
                        }]),
                        Clause::Where(parse_template(
                            "head($Q{urn:urdr:xslt}_first) eq $Q{urn:urdr:xslt}_i",
                            vec![("_first", first), ("_i", var(i.clone()))],
                        )?),
                    ],
                    ret: Box::new(var(i)),
                });
                parse_template(
                    "if (deep-equal($Q{urn:urdr:xslt}_sorted, 1 to count($Q{urn:urdr:xslt}_keyed))) then $Q{urn:urdr:xslt}_keyed \
                     else let $bad := head($Q{urn:urdr:xslt}_bad) return \
                       if (empty($bad)) \
                       then error(QName('http://www.w3.org/2005/xqt-errors', 'err:XTDE2220'), 'an input of xsl:merge is not sorted by its merge keys') \
                       else (subsequence($Q{urn:urdr:xslt}_keyed, 1, $bad - 1), \
                             map:put($Q{urn:urdr:xslt}_keyed[$bad - 1], 'bad', true()))",
                    vec![
                        ("_sorted", positions),
                        ("_bad", bad),
                        ("_keyed", var(keyed.clone())),
                    ],
                )?
            };
            all.push(ex(ExprKind::Flwor {
                clauses: vec![
                    Clause::For(vec![ForBinding {
                        var: input,
                        ty: None,
                        allowing_empty: false,
                        position: None,
                        expr: inputs,
                    }]),
                    Clause::Let(vec![LetBinding {
                        var: keyed,
                        ty: None,
                        expr: records,
                    }]),
                ],
                ret: Box::new(checked),
            }));
        }
        let record = self.fresh("rec");
        // Keys that cannot be compared are XTTE2230.
        // The inputs are read before that, so a type error in reading
        // them keeps its own code.
        let records = self.fresh("records");
        let sorted = parse_template(
            "try { $Q{urn:urdr:xslt}_s } catch err:XPTY0004 { \
               error(QName('http://www.w3.org/2005/xqt-errors', 'err:XTTE2230'), \
                 'merge keys cannot be compared: ' || $err:description) }",
            vec![(
                "_s",
                sort(&var(records.clone()), &record, var(record.clone())),
            )],
        )?;
        let sorted = ex(ExprKind::Flwor {
            clauses: vec![Clause::Let(vec![LetBinding {
                var: records,
                ty: None,
                expr: seq(all),
            }])],
            ret: Box::new(sorted),
        });
        // Groups of equal keys: `map { 'all': items, 'by': map { source
        // name: items }, 'key': keys }`.
        let (start, next) = (self.fresh("start"), self.fresh("next"));
        let mut same = Vec::new();
        for (j, collation) in collations.iter().enumerate() {
            let k = |v: &Name| call(MAP_NS, "get", vec![var(v.clone()), string(&key_field(j))]);
            let mut args = vec![k(&start), k(&next)];
            if let Some(c) = collation {
                args.push(string(c));
            }
            same.push(fn_("deep-equal", args));
        }
        let same = same
            .into_iter()
            .reduce(and)
            .unwrap_or_else(|| fn_("true", Vec::new()));
        let w = self.fresh("w");
        let items_of = |filter: Option<usize>| {
            let src = match filter {
                Some(i) => format!("[?s eq {i}]"),
                None => String::new(),
            };
            parse_template(
                &format!("$Q{{urn:urdr:xslt}}_w{src} ! ?item"),
                vec![("_w", var(w.clone()))],
            )
        };
        let mut by = Vec::new();
        for (i, n) in names.iter().enumerate() {
            by.push((n.clone(), items_of(Some(i + 1))?));
        }
        let first_keys = seq((1..=key_count)
            .map(|j| {
                call(
                    MAP_NS,
                    "get",
                    vec![fn_("head", vec![var(w.clone())]), string(&format!("k{j}"))],
                )
            })
            .collect());
        let group = map_of(vec![
            ("all".to_owned(), items_of(None)?),
            ("by".to_owned(), map_of(by)),
            ("key".to_owned(), first_keys),
            (
                "bad".to_owned(),
                parse_template(
                    "exists($Q{urn:urdr:xslt}_w ! ?bad)",
                    vec![("_w", var(w.clone()))],
                )?,
            ),
        ]);
        let groups = ex(ExprKind::Flwor {
            clauses: vec![Clause::Window(Box::new(
                urdr_xq_syntax::ast::WindowClause {
                    tumbling: true,
                    var: w.clone(),
                    ty: None,
                    expr: sorted,
                    start: urdr_xq_syntax::ast::WindowCondition {
                        current: Some(start.clone()),
                        position: None,
                        previous: None,
                        next: None,
                        when: fn_("true", Vec::new()),
                    },
                    end: Some((
                        false,
                        urdr_xq_syntax::ast::WindowCondition {
                            current: None,
                            position: None,
                            previous: None,
                            next: Some(next.clone()),
                            when: if_(
                                fn_("empty", vec![var(next.clone())]),
                                fn_("true", Vec::new()),
                                fn_("not", vec![same]),
                            ),
                        },
                    )),
                },
            ))],
            ret: Box::new(group),
        });
        // The action, once per group.
        let (gs, g, pos, last) = (
            self.fresh("groups"),
            self.fresh("g"),
            self.fresh("pos"),
            self.fresh("last"),
        );
        let absent = std::mem::replace(&mut self.rule_absent, true);
        let b = self.constructor(&body(action));
        self.rule_absent = absent;
        let mut b = b?;
        bind_focus(&mut b, &pos, &last);
        bind_merge(&mut b, &g);
        let get = |k: &str| call(MAP_NS, "get", vec![var(g.clone()), string(k)]);
        let mut clauses = Vec::new();
        if !lets.is_empty() {
            clauses.push(Clause::Let(lets));
        }
        let run = ex(ExprKind::Flwor {
            clauses: vec![
                Clause::Let(vec![
                    LetBinding {
                        var: gs.clone(),
                        ty: None,
                        expr: groups,
                    },
                    LetBinding {
                        var: last,
                        ty: None,
                        expr: fn_("count", vec![var(gs.clone())]),
                    },
                ]),
                Clause::For(vec![ForBinding {
                    var: g.clone(),
                    ty: None,
                    allowing_empty: false,
                    position: Some(pos),
                    expr: var(gs),
                }]),
            ],
            ret: Box::new(if_(
                get("bad"),
                error_call(
                    "XTDE2220",
                    "an input of xsl:merge is not sorted by its merge keys",
                ),
                map_op(fn_("head", vec![get("all")]), b),
            )),
        });
        let run = match dynamic_checks
            .into_iter()
            .reduce(|a, b| binary(BinaryOp::Or, a, b))
        {
            Some(differ) => if_(
                differ,
                error_call(
                    "XTDE2210",
                    "the merge keys of xsl:merge differ in their attributes",
                ),
                run,
            ),
            None => run,
        };
        if clauses.is_empty() {
            return Ok(run);
        }
        Ok(ex(ExprKind::Flwor {
            clauses,
            ret: Box::new(run),
        }))
    }

    /// `xsl:message` (section 23.1), and a failed `xsl:assert`: the
    /// message, a document node, goes to `fn:trace` with the label
    /// [`MESSAGE_LABEL`], where the run collects it; an error while making
    /// it gives a message saying so instead of failing the
    /// transformation. When `terminate` is `yes` (or `true`, `1`), the
    /// error `error-code` names follows, `default_code` without one.
    fn message(
        &mut self,
        x: &XslElement,
        default_code: &str,
        terminate: Option<Expr>,
    ) -> Result<Expr> {
        let mut parts = Vec::new();
        if let Some(sel) = self.x(x, "select")? {
            parts.push(sel);
        }
        let b: Vec<&Instr> = body(x)
            .into_iter()
            .filter(|c| !matches!(c, Instr::Xsl(f) if f.name == "fallback"))
            .collect();
        parts.push(self.constructor(&b)?);
        let doc = ex(ExprKind::CompDocument(Some(Box::new(seq(parts)))));
        let doc = try_(
            doc,
            ex(ExprKind::CompDocument(Some(Box::new(ex(
                ExprKind::CompText(Some(Box::new(string("the message could not be made")))),
            ))))),
        );
        let m = self.fresh("message");
        let code = self.error_code(x, default_code)?;
        let send = parse_template(
            "for $x in fn:trace($Q{urn:urdr:xslt}_doc, $Q{urn:urdr:xslt}_label) return ()",
            vec![("_doc", var(m.clone())), ("_label", string(MESSAGE_LABEL))],
        )?;
        let stop = match terminate {
            None => empty(),
            Some(t) => if_(
                // Any other value than yes or no is XTDE0030.
                parse_template(
                    &format!(
                        "let $Q{{{GEN_NS}}}t := normalize-space($Q{{{GEN_NS}}}_t) return \
                         if ($Q{{{GEN_NS}}}t = ('yes', 'true', '1')) then true() \
                         else if ($Q{{{GEN_NS}}}t = ('no', 'false', '0')) then false() \
                         else error(QName('{ERR_NS}', 'err:XTDE0030'), \
                           'terminate=''' || $Q{{{GEN_NS}}}t || ''' is neither yes nor no')"
                    ),
                    vec![("_t", t)],
                )?,
                // The message is the error's value, `$err:value` in a
                // catch.
                fn_(
                    "error",
                    vec![code, fn_("string", vec![var(m.clone())]), var(m.clone())],
                ),
                empty(),
            ),
        };
        Ok(let_(m, doc, seq(vec![send, stop])))
    }

    /// The error code of `xsl:message` or `xsl:assert`: the EQName its
    /// `error-code` gives, resolved with the namespaces in scope, or
    /// `err:default` without one or when it is not a valid EQName.
    fn error_code(&mut self, x: &XslElement, default: &str) -> Result<Expr> {
        let fallback = || {
            fn_(
                "QName",
                vec![
                    string(crate::names::ERR_NS),
                    string(&format!("err:{default}")),
                ],
            )
        };
        if let Some(text) = avt_text(x, "error-code") {
            return Ok(match resolve_qname(&text, &x.settings.names, None) {
                Ok(n) if !n.local.is_empty() => {
                    let lexical = if n.uri == crate::names::ERR_NS {
                        format!("err:{}", n.local)
                    } else {
                        n.local.clone()
                    };
                    fn_("QName", vec![string(&n.uri), string(&lexical)])
                }
                _ => fallback(),
            });
        }
        let Some(code) = self.avt_attr(x, "error-code")? else {
            return Ok(fallback());
        };
        // Computed: `Q{uri}local`, or `prefix:local` with the namespaces
        // in scope here.
        let namespaces = map_of(
            x.settings
                .names
                .namespaces
                .iter()
                .map(|(p, u)| (p.clone(), string(u)))
                .collect(),
        );
        parse_template(
            "let $c := normalize-space($Q{urn:urdr:xslt}_code) return \
             try { \
               if (starts-with($c, 'Q{')) then \
                 QName(substring-before(substring($c, 3), '}'), substring-after($c, '}')) \
               else if ($c castable as xs:NCName) then QName('', $c) \
               else let $p := substring-before($c, ':') return \
                 if (map:contains($Q{urn:urdr:xslt}_ns, $p)) \
                 then QName($Q{urn:urdr:xslt}_ns($p), $c) else $Q{urn:urdr:xslt}_default \
             } catch * { $Q{urn:urdr:xslt}_default }",
            vec![
                ("_code", code),
                ("_ns", namespaces),
                ("_default", fallback()),
            ],
        )
    }

    /// `xsl:evaluate` (section 10.4): the target expression is compiled
    /// and run by `xpath:evaluate` (decision `xsl-evaluate`), with the
    /// namespaces of the element or of the `namespace-context` node, its
    /// base URI and default collation, the parameters as variables and
    /// the public stylesheet functions. A static error in the target
    /// expression is `XTDE3160`.
    fn evaluate(&mut self, x: &XslElement) -> Result<Expr> {
        let xpath = self.x(x, "xpath")?.unwrap_or_else(empty);
        let names = self.names.clone();
        let static_base = self.base_uri.clone();
        let collation = self.collation.clone();
        let context = self.x(x, "context-item")?;
        let namespace_context = self.x(x, "namespace-context")?;
        let with_params = self.x(x, "with-params")?;
        let base = self.avt_attr(x, "base-uri")?;
        let schema_aware = self.avt_attr(x, "schema-aware")?;
        let mut params = Vec::new();
        for w in children(x, "with-param") {
            let n = qname_of(w, "name").unwrap_or_default();
            let v = self.variable_value(w)?;
            params.push((
                fn_("QName", vec![string(&n.0), string(&n.1)]),
                coerce(v, type_attr(w).as_ref(), "XTTE0590"),
            ));
        }
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        let (xv, cv, nv, wv, sv) = (g("evx"), g("evc"), g("evn"), g("evw"), g("evs"));
        // The namespaces: of the node, or of the element with
        // `xpath-default-namespace` as the default (the "" entry).
        let namespaces = if namespace_context.is_some() {
            parse_template(
                &format!(
                    "if ({nv} instance of element()) \
                     then Q{{{MAP_NS}}}merge(for $Q{{{GEN_NS}}}p in in-scope-prefixes({nv}) \
                       return map {{ $Q{{{GEN_NS}}}p: namespace-uri-for-prefix($Q{{{GEN_NS}}}p, {nv}) }}) \
                     else map {{}}"
                ),
                Vec::new(),
            )?
        } else {
            let mut entries: Vec<(String, String)> = Vec::new();
            for (p, u) in names.namespaces.iter() {
                if p.is_empty() {
                    continue;
                }
                entries.retain(|(q, _)| q != p);
                if !u.is_empty() {
                    entries.push((p.clone(), u.clone()));
                }
            }
            if !names.default_element_namespace.is_empty() {
                entries.push((String::new(), names.default_element_namespace.clone()));
            }
            ex(ExprKind::Map(
                entries
                    .iter()
                    .map(|(p, u)| (string(p), string(u)))
                    .collect(),
            ))
        };
        let base = match base {
            Some(b) if static_base.is_empty() => b,
            Some(b) => fn_("resolve-uri", vec![b, string(&static_base)]),
            None => string(&static_base),
        };
        let functions = seq(self
            .public_functions
            .iter()
            .map(|(n, arity)| {
                ex(ExprKind::NamedFunctionRef {
                    name: name(&n.0, &n.1),
                    arity: arity.to_string(),
                })
            })
            .collect());
        let variables = call(
            MAP_NS,
            "merge",
            vec![
                // A name in both: the `with-params` entry wins.
                seq(vec![
                    ex(ExprKind::Map(params)),
                    parse_template(&wv, Vec::new())?,
                ]),
                ex(ExprKind::Map(vec![(
                    string("duplicates"),
                    string("use-last"),
                )])),
            ],
        );
        let lookup = {
            let (n, a) = (format!("$Q{{{GEN_NS}}}n"), format!("$Q{{{GEN_NS}}}a"));
            let cases: String = XSLT_FUNCTION_REFS
                .iter()
                .map(|(f, arity)| format!("case '{f}#{arity}' return {f}#{arity} "))
                .collect();
            let e = parse_template(
                &format!(
                    "function({n}, {a}) {{ \
                       if ({n} instance of Q{{{xs}}}QName \
                           and namespace-uri-from-QName({n}) eq '{FN_NS}') \
                       then switch (local-name-from-QName({n}) || '#' || {a}) \
                         {cases} default return () \
                       else () }}",
                    xs = crate::names::XS_NS
                ),
                Vec::new(),
            )?;
            self.prepare(e)
        };
        let mut options = vec![
            (string("namespaces"), namespaces),
            (string("base-uri"), base),
            (string("variables"), variables),
            (string("functions"), functions),
            (string("function-lookup"), lookup),
        ];
        if let Some(c) = &collation {
            options.push((string("default-collation"), string(c)));
        }
        if context.is_some() {
            options.push((string("context-item"), parse_template(&cv, Vec::new())?));
        }
        // With `schema-aware="yes"` the expression sees the stylesheet's
        // schema components (section 10.4.1).
        if self.s.schema.is_some() {
            options.push((
                string("schema-aware"),
                parse_template(&format!("{sv} = ('yes', 'true', '1')"), Vec::new())?,
            ));
        }
        let ns_check = if namespace_context.is_some() {
            format!(
                "else if (count({nv}) ne 1 or not({nv} instance of node())) \
                 then error(QName('{ERR_NS}', 'err:XTTE3170'), 'the namespace-context of xsl:evaluate must be one node') "
            )
        } else {
            String::new()
        };
        let err = |n: &str| format!("$Q{{{ERR_NS}}}{n}");
        let (code, description, value) = (err("code"), err("description"), err("value"));
        let text = format!(
            "let {xv} := data($Q{{{GEN_NS}}}_xpath) \
             let {cv} := $Q{{{GEN_NS}}}_context \
             let {nv} := $Q{{{GEN_NS}}}_namespace_context \
             let {wv} := $Q{{{GEN_NS}}}_with_params \
             let {sv} := normalize-space($Q{{{GEN_NS}}}_schema_aware) \
             return \
             if (count({xv}) ne 1 or not({xv} instance of Q{{{XS_NS}}}string or {xv} instance of Q{{{XS_NS}}}untypedAtomic)) \
             then error(QName('{ERR_NS}', 'err:XPTY0004'), 'the xpath attribute of xsl:evaluate must give one string') \
             else if (count({cv}) gt 1) \
             then error(QName('{ERR_NS}', 'err:XTTE3210'), 'the context-item of xsl:evaluate must be at most one item') \
             {ns_check}\
             else if (not({wv} instance of map(Q{{{XS_NS}}}QName, item()*))) \
             then error(QName('{ERR_NS}', 'err:XTTE3165'), 'the with-params map of xsl:evaluate must have QName keys') \
             else if (not({sv} = ('yes', 'no', 'true', 'false', '1', '0'))) \
             then error(QName('{ERR_NS}', 'err:XTDE0030'), 'schema-aware must be yes or no') \
             else try {{ Q{{{XPATH_NS}}}evaluate(string({xv}), $Q{{{GEN_NS}}}_options) }} \
             catch * {{ \
               if (namespace-uri-from-QName({code}) eq '{ERR_NS}' \
                   and matches(local-name-from-QName({code}), '^X[PQ]ST')) \
               then error(QName('{ERR_NS}', 'err:XTDE3160'), 'the target expression of xsl:evaluate is not valid: ' || {description}) \
               else error({code}, {description}, {value}) }}"
        );
        let e = parse_template(
            &text,
            vec![
                ("_xpath", xpath),
                ("_context", context.unwrap_or_else(empty)),
                (
                    "_namespace_context",
                    namespace_context.unwrap_or_else(empty),
                ),
                (
                    "_with_params",
                    with_params.unwrap_or_else(|| ex(ExprKind::Map(Vec::new()))),
                ),
                (
                    "_schema_aware",
                    schema_aware.unwrap_or_else(|| string("no")),
                ),
                ("_options", ex(ExprKind::Map(options))),
            ],
        )?;
        Ok(coerce(e, type_attr(x).as_ref(), "XPTY0004"))
    }

    /// `xsl:iterate` (section 7.4), as a `fold-left` over the positions of
    /// the selected items. The state is a map of the parameters, the
    /// output so far and whether `xsl:break` ended the iteration. The body
    /// ends, in its tail position, with a marker map that
    /// `xsl:next-iteration` or `xsl:break` leave.
    fn iterate(&mut self, x: &XslElement) -> Result<Expr> {
        let sel = self.x(x, "select")?.unwrap_or_else(empty);
        self.fresh += 1;
        let key = format!("#iterate{}", self.fresh);
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        let id = self.fresh;
        let (sv, lastv, acc, i, r, m) = (
            g(&format!("is{id}")),
            g(&format!("ilast{id}")),
            g(&format!("iacc{id}")),
            g(&format!("ii{id}")),
            g(&format!("ir{id}")),
            g(&format!("im{id}")),
        );
        // Parameters: their initial values, and how the body sees them.
        let mut init = Vec::new();
        let mut bind = Vec::new();
        for p in children(x, "param") {
            let n = qname_of(p, "name").unwrap_or_default();
            let v = self.variable_value(p)?;
            init.push((param_key(&n), coerce(v, type_attr(p).as_ref(), "XTTE0590")));
            bind.push(LetBinding {
                var: name(&n.0, &n.1),
                ty: None,
                expr: coerce(
                    parse_template(
                        &format!("{acc}?params?(\"{}\")", param_key(&n).replace('"', "\"\"")),
                        Vec::new(),
                    )?,
                    type_attr(p).as_ref(),
                    "XTTE0590",
                ),
            });
        }
        let items: Vec<&Instr> = body(x)
            .into_iter()
            .filter(|c| !matches!(c, Instr::Xsl(c) if c.name == "on-completion"))
            .collect();
        self.iterations.push(key.clone());
        let absent = std::mem::replace(&mut self.rule_absent, true);
        let b = self.constructor(&items);
        self.rule_absent = absent;
        self.iterations.pop();
        let mut b = b?;
        let (pos, last) = (gname(&format!("ii{id}")), gname(&format!("ilast{id}")));
        bind_focus(&mut b, &pos, &last);
        let step = if bind.is_empty() {
            b
        } else {
            ex(ExprKind::Flwor {
                clauses: vec![Clause::Let(bind.clone())],
                ret: Box::new(b),
            })
        };
        let completion = match children(x, "on-completion").next() {
            Some(c) => {
                let v = match self.x(c, "select")? {
                    Some(s) => s,
                    None => self.constructor(&body(c))?,
                };
                let v = if bind.is_empty() {
                    v
                } else {
                    ex(ExprKind::Flwor {
                        clauses: vec![Clause::Let(bind)],
                        ret: Box::new(v),
                    })
                };
                // The focus is absent in xsl:on-completion (section 7.3),
                // as in the body of an inline function.
                ex(ExprKind::DynamicCall {
                    base: Box::new(inline_fn(Vec::new(), v)),
                    args: Vec::new(),
                })
            }
            None => empty(),
        };
        let k = key.replace('"', "\"\"");
        let text = format!(
            "let {sv} := $Q{{{GEN_NS}}}_sel, {lastv} := count({sv}) \
             let {acc} := fold-left(1 to {lastv}, map {{ 'params': $Q{{{GEN_NS}}}_init, 'out': (), 'done': false() }}, \
               function({acc}, {i}) {{ \
                 if ({acc}?done) then {acc} else \
                 let {r} := {sv}[{i}] ! ($Q{{{GEN_NS}}}_body) \
                 let {m} := {r}[last()] \
                 return if ({m} instance of map(*) and map:contains({m}, \"{k}\")) then \
                   if ({m}(\"{k}\") eq 'break') \
                   then map {{ 'params': {acc}?params, 'out': ({acc}?out, {r}[position() lt last()]), 'done': true() }} \
                   else map {{ 'params': map:merge(({acc}?params, {m}?params), map {{ 'duplicates': 'use-last' }}), 'out': ({acc}?out, {r}[position() lt last()]), 'done': false() }} \
                 else map {{ 'params': {acc}?params, 'out': ({acc}?out, {r}), 'done': false() }} \
               }}) \
             return ({acc}?out, if ({acc}?done) then () else $Q{{{GEN_NS}}}_completion)"
        );
        parse_template(
            &text,
            vec![
                ("_sel", sel),
                ("_init", map_of(init)),
                ("_body", step),
                ("_completion", completion),
            ],
        )
    }

    /// `xsl:analyze-string` (section 17.1): the matching and non-matching
    /// parts of the input, each the context item of its branch.
    fn analyze_string(&mut self, x: &XslElement) -> Result<Expr> {
        let input = self.x(x, "select")?.unwrap_or_else(|| string(""));
        let regex = self.avt_attr(x, "regex")?.unwrap_or_else(|| string(""));
        let flags = self.avt_attr(x, "flags")?.unwrap_or_else(|| string(""));
        self.fresh += 1;
        let id = self.fresh;
        let (seg, pos, last) = (
            gname(&format!("aseg{id}")),
            gname(&format!("apos{id}")),
            gname(&format!("alast{id}")),
        );
        let absent = std::mem::replace(&mut self.rule_absent, true);
        let branch = |g: &mut Self, local: &str| -> Result<Expr> {
            match children(x, local).next() {
                Some(c) => {
                    let mut b = g.constructor(&body(c))?;
                    bind_focus(&mut b, &pos, &last);
                    Ok(b)
                }
                None => Ok(empty()),
            }
        };
        let matching = branch(self, "matching-substring");
        let non_matching = branch(self, "non-matching-substring");
        self.rule_absent = absent;
        let mut matching = matching?;
        let mut non_matching = non_matching?;
        let q = |n: &Name| format!("$Q{{{GEN_NS}}}{}", n.local);
        let (segv, posv, lastv) = (q(&seg), q(&pos), q(&last));
        bind_regex_group(&mut matching, Some(&segv));
        bind_regex_group(&mut non_matching, None);
        // Templates called in the branches see the captured substrings
        // of the match, or none, through the tunnel map (section 5.4.4).
        if self.in_template {
            let put = |c: Expr, value: Option<Expr>| {
                let tunnel = match value {
                    Some(v) => call(MAP_NS, "put", vec![gvar("tunnel"), string(REGEX_KEY), v]),
                    None => call(MAP_NS, "remove", vec![gvar("tunnel"), string(REGEX_KEY)]),
                };
                let_(gname("tunnel"), tunnel, c)
            };
            matching = put(matching, Some(var(seg.clone())));
            non_matching = put(non_matching, None);
        }
        let text = format!(
            "let {lastv} := 0 \
             let $Q{{{GEN_NS}}}asegs := try {{ Q{{{urdr}}}analyze-string($Q{{{GEN_NS}}}_input, $Q{{{GEN_NS}}}_regex, $Q{{{GEN_NS}}}_flags)/* }} \
               catch err:FORX0002 {{ error(QName('{err}', 'err:XTDE1140'), 'the regex of xsl:analyze-string is not valid') }} \
               catch err:FORX0001 {{ error(QName('{err}', 'err:XTDE1145'), 'the flags of xsl:analyze-string are not valid') }} \
             let {lastv} := count($Q{{{GEN_NS}}}asegs) \
             for {segv} at {posv} in $Q{{{GEN_NS}}}asegs \
             return string({segv}) ! (if ({segv} instance of element(fn:match)) then $Q{{{GEN_NS}}}_matching else $Q{{{GEN_NS}}}_non)",
            err = crate::names::ERR_NS,
            urdr = urdr_xq_functions::URDR_NAMESPACE,
        );
        parse_template(
            &text,
            vec![
                ("_input", input),
                ("_regex", regex),
                ("_flags", flags),
                ("_matching", matching),
                ("_non", non_matching),
            ],
        )
    }

    /// `xsl:number` (section 12): the place numbers of a node, or the
    /// numbers `value` gives, formatted by `format`.
    /// For `xsl:number level="any"` without `from`: the nodes it may
    /// count are listed once per tree, in document order, in an array (one
    /// item, so binding it copies nothing), by a function the evaluator
    /// keeps the result of (`%Q{urn:urdr:internal}memo`),
    /// and the number is found by a binary search for the numbered node
    /// in that list, instead of reading every node before it on each
    /// call (quadratic over a document). With a `count` pattern, the
    /// list holds the nodes the pattern matches. A pattern that refers to
    /// any variable keeps the walk, as its matches could change from call
    /// to call. With the default `count`, the nodes are listed by kind
    /// and name, and the place of a node is looked up among those of its
    /// own name ([`Gen::default_count_index`]).
    ///
    /// Gives the text that computes the count, reading the hole
    /// `_nindex` (the list of a `count` pattern; empty and not read with
    /// the default count), and that hole; `None` to walk.
    fn number_index(
        &mut self,
        explicit_count: bool,
        holes: &[(&str, Expr)],
    ) -> Result<Option<(String, Expr)>> {
        let Some(count) = self.own_count(explicit_count, holes) else {
            return Ok(None);
        };
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        let i = self.number_indexes.len();
        let n = g("nn");
        if !explicit_count {
            let f = format!("nx{i}");
            self.default_count_index(&f, "descendant-or-self")?;
            return Ok(Some((class_place(&f, "descendant-or-self", &n), empty())));
        }
        self.ensure_nbefore()?;
        self.number_list(&format!("nx{i}"), count, "descendant-or-self")?;
        let index = parse_template(&format!("Q{{{GEN_NS}}}nx{i}(root({n}))"), Vec::new())?;
        Ok(Some((
            place_in(&format!("$Q{{{GEN_NS}}}_nindex"), &n),
            index,
        )))
    }

    /// For `xsl:number level="single"` and `"multiple"`: the text giving
    /// the place of `$a` among its siblings that `count` matches, found
    /// in the list of the parent's counted children, built once per
    /// parent (`ns{i}`, kept with `memo`) instead of counting the
    /// siblings before it on each call. `None` when the count pattern
    /// refers to variables; the caller then counts.
    fn sibling_index(
        &mut self,
        explicit_count: bool,
        holes: &[(&str, Expr)],
        a: &str,
    ) -> Result<Option<String>> {
        let Some(count) = self.own_count(explicit_count, holes) else {
            return Ok(None);
        };
        let i = self.number_indexes.len();
        let place = if explicit_count {
            self.ensure_nbefore()?;
            self.number_list(&format!("ns{i}"), count, "child")?;
            place_in(&format!("Q{{{GEN_NS}}}ns{i}({a}/..)"), a)
        } else {
            let f = format!("ns{i}");
            self.default_count_index(&f, "child")?;
            class_place(&f, "child", a)
        };
        Ok(Some(format!(
            "(if ({a} instance of attribute() or {a} instance of namespace-node() or empty({a}/..)) then 1 \
             else {place})"
        )))
    }

    /// The count pattern of an `xsl:number` when indexing its matches is
    /// safe: the default (same kind and name), or a pattern whose only
    /// variables are the node tested and `current()`.
    fn own_count(&self, explicit_count: bool, holes: &[(&str, Expr)]) -> Option<Expr> {
        let count = holes
            .iter()
            .find(|(k, _)| *k == "_count")
            .map(|(_, e)| e.clone())?;
        if explicit_count {
            let mut own = true;
            var_refs(&count, &mut |n| {
                own &= *n == gname("nc")
                    || (n.uri.as_deref() == Some(GEN_NS) && n.local.starts_with("current"));
            });
            if !own {
                return None;
            }
        }
        Some(count)
    }

    /// Declares the memo function `name($nroot)`: the nodes on `axis`
    /// from `$nroot` that the pattern `count` matches, in document order.
    fn number_list(&mut self, function: &str, count: Expr, axis: &str) -> Result<()> {
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        let (c, r) = (g("nc"), g("nroot"));
        // A map from each node's `generate-id` to its place, and the
        // array of the nodes, to search for a node the pattern does not
        // match.
        let body = parse_template(
            &format!(
                "let {l} := {r}/{axis}::node()[let {c} := . return $Q{{{GEN_NS}}}_count] \
                 return (map:merge(for {c} at {p} in {l} return map:entry(generate-id({c}), {p})), \
                   array {{ {l} }})",
                l = g("nl"),
                p = g("np"),
            ),
            vec![("_count", count)],
        )?;
        self.memo_function(function, "nroot", body);
        Ok(())
    }

    /// Declares the index `function` of an `xsl:number` with the default
    /// count (nodes of the same kind and name as the node numbered), over
    /// the nodes on `axis` from a node, as three memo functions:
    ///
    /// - `{function}e($nroot)`: a map from each element name to the
    ///   elements of that name, an array in document order;
    /// - `{function}o($nroot)`: the same for the other nodes, by kind and
    ///   name ([`number_key`]);
    /// - `{function}p($nfirst)`: a map from the `generate-id` of each
    ///   node of the kind and name of `$nfirst`, the first of them, to
    ///   its place among them.
    ///
    /// So one pass lists the elements, and places are worked out only
    /// for the names that are numbered ([`class_place`]), not for every
    /// node of the tree.
    fn default_count_index(&mut self, function: &str, axis: &str) -> Result<()> {
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        let (c, r, m, l, p, first) = (g("nc"), g("nroot"), g("nm"), g("nl"), g("np"), g("nfirst"));
        let by = |nodes: &str, key: &str| {
            parse_template(
                &format!(
                    "let {m} := map:merge(for {c} in {r}/{axis}::{nodes} return map:entry({key}, {c}), \
                       map {{ 'duplicates': 'combine' }}) \
                     return map:merge(for {l} in map:keys({m}) return map:entry({l}, array {{ {m}({l}) }}))"
                ),
                Vec::new(),
            )
        };
        let elements = by("*", &format!("node-name({c})"))?;
        let others = by("node()[not(. instance of element())]", &number_key(&c))?;
        let places = parse_template(
            &format!(
                "map:merge(for {c} at {p} in {class}?* return map:entry(generate-id({c}), {p}))",
                class = number_class(function, axis, &first)
            ),
            Vec::new(),
        )?;
        self.memo_function(&format!("{function}e"), "nroot", elements);
        self.memo_function(&format!("{function}o"), "nroot", others);
        self.memo_function(&format!("{function}p"), "nfirst", places);
        Ok(())
    }

    /// Declares the function that gives the numbers of node `$nroot`
    /// for an `xsl:number` with a count pattern and no `from`, and gives
    /// its name. `place` is the text for the place of `$na` among its
    /// counted siblings ([`Gen::sibling_index`]).
    ///
    /// - For `level="multiple"`: the numbers of the parent, then the
    ///   place of the node if the pattern matches it. The evaluator keeps
    ///   each node's numbers (`memo`), so the ancestors of the nodes
    ///   numbered are tested once, not once for each node below them.
    /// - For `level="single"`: the place of the node if the pattern
    ///   matches it, otherwise the number of its parent. So the nearest
    ///   counted ancestor is found from the node upwards, and the
    ///   ancestors above it are not tested.
    fn number_climb(
        &mut self,
        multiple: bool,
        place: &str,
        holes: &[(&str, Expr)],
    ) -> Result<String> {
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        let (r, a, c, up) = (g("nroot"), g("na"), g("nc"), g("np"));
        let count = holes
            .iter()
            .find(|(k, _)| *k == "_count")
            .map_or_else(false_, |(_, e)| e.clone());
        let counted = format!("let {c} := {r} return $Q{{{GEN_NS}}}_count");
        let function = format!("nm{}", self.number_indexes.len());
        let text = if multiple {
            format!(
                "(for {up} in {r}/.. return Q{{{GEN_NS}}}{function}({up})), \
                 (if ({counted}) then (let {a} := {r} return {place}) else ())"
            )
        } else {
            format!(
                "if ({counted}) then (let {a} := {r} return {place}) \
                 else for {up} in {r}/.. return Q{{{GEN_NS}}}{function}({up})"
            )
        };
        let body = parse_template(&text, vec![("_count", count)])?;
        if multiple {
            self.memo_function(&function, "nroot", body);
        } else {
            self.number_function(Vec::new(), &function, "nroot", body);
        }
        Ok(function)
    }

    /// Declares `name($param)` with `body`, a function the evaluator
    /// keeps the results of (`%Q{urn:urdr:internal}memo`).
    fn memo_function(&mut self, function: &str, param: &str, body: Expr) {
        let memo = urdr_xq_syntax::ast::Annotation {
            name: name(
                urdr_xq_plan::MEMO_ANNOTATION.0,
                urdr_xq_plan::MEMO_ANNOTATION.1,
            ),
            values: Vec::new(),
        };
        self.number_function(vec![memo], function, param, body);
    }

    /// Declares `name($param)` with `body` among the functions of the
    /// `xsl:number` instructions.
    fn number_function(
        &mut self,
        annotations: Vec<urdr_xq_syntax::ast::Annotation>,
        function: &str,
        param: &str,
        body: Expr,
    ) {
        self.number_indexes.push(PrologDecl::Function {
            annotations,
            name: gname(function),
            params: vec![Param {
                name: gname(param),
                ty: None,
            }],
            ret: None,
            external: false,
            body: Some(body),
            span: sp(),
        });
    }

    /// Declares `nbefore`, the binary search the `xsl:number` indexes
    /// share, once.
    fn ensure_nbefore(&mut self) -> Result<()> {
        if self.nbefore_declared {
            return Ok(());
        }
        self.nbefore_declared = true;
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        {
            // How many members of array `$s` (nodes in document order)
            // are `$n` or before it, between positions `$lo` and `$hi`.
            let body = parse_template(
                &format!(
                    "if ({lo} gt {hi}) then {lo} - 1 \
                     else let {m} := ({lo} + {hi}) idiv 2 \
                     return if ({s}({m}) is {n} or {s}({m}) << {n}) \
                       then Q{{{GEN_NS}}}nbefore({s}, {n}, {m} + 1, {hi}) \
                       else Q{{{GEN_NS}}}nbefore({s}, {n}, {lo}, {m} - 1)",
                    s = g("bs"),
                    n = g("bn"),
                    lo = g("blo"),
                    hi = g("bhi"),
                    m = g("bm"),
                ),
                Vec::new(),
            )?;
            self.number_indexes.push(PrologDecl::Function {
                annotations: Vec::new(),
                name: gname("nbefore"),
                params: ["bs", "bn", "blo", "bhi"]
                    .iter()
                    .map(|p| Param {
                        name: gname(p),
                        ty: None,
                    })
                    .collect(),
                ret: None,
                external: false,
                body: Some(body),
                span: sp(),
            });
        }
        Ok(())
    }

    fn number(&mut self, x: &XslElement) -> Result<Expr> {
        let g = |n: &str| format!("$Q{{{GEN_NS}}}{n}");
        let mut holes: Vec<(&str, Expr)> = Vec::new();
        // With XSLT 1.0 behaviour (section 12.6) only the first value
        // counts, as a number; NaN, an infinity or a negative number is
        // written as its string value, unformatted.
        let compat_value = x.attr("value").is_some() && x.settings.backwards_compatible();
        let raw = if compat_value {
            let value = self.x(x, "value")?.unwrap_or_else(empty);
            holes.push(("_value", value));
            format!("xs:integer(round({d}))", d = g("nd1"))
        } else if let Some(value) = self.x(x, "value")? {
            holes.push(("_value", value));
            // `xs:integer(round(number($V)))` (section 12.1), but an
            // integer or decimal is rounded as it is: as a double, a
            // value past 2^53 would lose its last digits.
            format!(
                "for {v} in data({value}) return \
                 if ({v} instance of xs:decimal and {v} ge 0) \
                 then (if ({v} instance of xs:integer) then {v} else xs:integer(round({v}))) \
                 else let {d} := number({v}) return \
                 if ({d} ne {d} or {d} lt 0 or {d} = xs:double('INF')) \
                 then error(QName('{err}', 'err:XTDE0980'), 'xsl:number value ' || string({v}) || ' is not a non-negative integer') \
                 else xs:integer(round({d}))",
                v = g("nv"),
                d = g("nd"),
                value = g("_value"),
                err = crate::names::ERR_NS
            )
        } else {
            // `select` must give exactly one node (XTTE1000); without it
            // the context item must be a node (XTTE0990).
            let (n, c) = (g("nn"), g("nc"));
            let (node, test, code, message) = match self.x(x, "select")? {
                Some(sel) => (
                    sel,
                    format!("count({n}) ne 1 or not({n} instance of node())"),
                    "XTTE1000",
                    "the select attribute of xsl:number must give one node",
                ),
                None => (
                    try_(ex(ExprKind::ContextItem), empty()),
                    format!("not({n} instance of node())"),
                    "XTTE0990",
                    "xsl:number needs a node to number",
                ),
            };
            holes.push(("_node", node));
            // The count pattern, by default nodes of the same kind and
            // name as the node numbered.
            let count = match pattern_attr(x, "count") {
                Some(p) => {
                    let p = self.prepare_pattern(p.clone());
                    self.matches(&p, gvar("nc"))
                }
                None => {
                    let kinds = [
                        "element()",
                        "attribute()",
                        "text()",
                        "comment()",
                        "processing-instruction()",
                        "document-node()",
                        "namespace-node()",
                    ]
                    .iter()
                    .map(|k| format!("({c} instance of {k} and {n} instance of {k})"))
                    .collect::<Vec<_>>()
                    .join(" or ");
                    parse_template(
                        &format!("({kinds}) and deep-equal(node-name({c}), node-name({n}))"),
                        Vec::new(),
                    )?
                }
            };
            holes.push(("_count", count));
            let from = match pattern_attr(x, "from") {
                Some(p) => {
                    let p = self.prepare_pattern(p.clone());
                    self.matches(&p, gvar("nc"))
                }
                None => false_(),
            };
            holes.push(("_from", from));
            let (f, a) = (g("nf"), g("na"));
            let counted = format!("[let {c} := . return {cnt}]", cnt = g("_count"));
            // Without `from` every node is in the range that is numbered:
            // no start of the range is looked for, and no node is tested
            // against it.
            let has_from = pattern_attr(x, "from").is_some();
            let default_count = pattern_attr(x, "count").is_none();
            let start = |nodes: &str| {
                if has_from {
                    format!(
                        "let {f} := ({n}/{nodes}[let {c} := . return {fr}])[last()] ",
                        fr = g("_from")
                    )
                } else {
                    String::new()
                }
            };
            let within = if has_from {
                format!("[empty({f}) or . is {f} or . >> {f}]")
            } else {
                String::new()
            };
            let level = x.text("level").unwrap_or("single");
            let indexed_any = if level == "any" && !has_from {
                self.number_index(!default_count, &holes)?
            } else {
                None
            };
            // The place of `$na` among its counted siblings.
            let indexed_place = match level {
                "any" => None,
                _ => self.sibling_index(!default_count, &holes, &a)?,
            };
            // With a count pattern that can be indexed and no `from`,
            // the numbers come from a function over the ancestors.
            let climbed = match &indexed_place {
                Some(place) if level != "any" && !default_count && !has_from => {
                    Some(self.number_climb(level == "multiple", place, &holes)?)
                }
                _ => None,
            };
            let place = indexed_place
                .unwrap_or_else(|| format!("1 + count({a}/preceding-sibling::node(){counted})"));
            let before = "(preceding::node() | ancestor-or-self::node())";
            let up = "ancestor-or-self::node()";
            let numbers = match (level, indexed_any, climbed) {
                (_, _, Some(function)) => format!("Q{{{GEN_NS}}}{function}({n})"),
                ("any", Some((lookup, index)), _) => {
                    holes.push(("_nindex", index));
                    format!(
                        "if ({n} instance of attribute() or {n} instance of namespace-node()) then (\
                         {start}let {a} := count({n}/{before}{counted}{within}) \
                         return if ({a} eq 0) then () else {a}) \
                         else let {a} := {lookup} return if ({a} eq 0) then () else {a}",
                        start = start(before)
                    )
                }
                ("any", None, _) => format!(
                    "{start}let {a} := count({n}/{before}{counted}{within}) \
                     return if ({a} eq 0) then () else {a}",
                    start = start(before)
                ),
                // With the default count and no `from`, the nodes counted
                // are known without testing each ancestor: the ancestors
                // of an element with its name and the element itself,
                // and any other node alone, as no ancestor is of its
                // kind.
                ("multiple", _, _) if default_count && !has_from => format!(
                    "if ({n} instance of element()) \
                     then (let {q} := node-name({n}) \
                       for {a} in {n}/ancestor-or-self::*[node-name(.) eq {q}] return {place}) \
                     else (let {a} := {n} return {place})",
                    q = g("nq")
                ),
                ("multiple", _, _) => format!(
                    "{start}for {a} in {n}/{up}{counted}{within} return {place}",
                    start = start(up)
                ),
                // The node itself is the nearest node of its kind and
                // name.
                _ if default_count && !has_from => format!("let {a} := {n} return {place}"),
                _ => format!(
                    "{start}let {a} := ({n}/{up}{counted}{within})[last()] \
                     return if (exists({a})) then {place} else ()",
                    start = start(up)
                ),
            };
            format!(
                "let {n} := {node} return \
                 if ({test}) \
                 then error(QName('{err}', 'err:{code}'), '{message}') \
                 else ({numbers})",
                node = g("_node"),
                err = crate::names::ERR_NS
            )
        };
        let raw = match self.avt_attr(x, "start-at")? {
            Some(sa) => {
                holes.push(("_start", sa));
                format!(
                    "let {sa} := tokenize(normalize-space({start}), ' ') ! xs:integer(.) \
                     for {n} at {p} in ({raw}) return {n} + ({sa}[{p}], {sa}[last()], 1)[1] - 1",
                    sa = g("nsa"),
                    start = g("_start"),
                    n = g("nr"),
                    p = g("np")
                )
            }
            _ => raw,
        };
        let format = self.avt_attr(x, "format")?.unwrap_or_else(|| string("1"));
        holes.push(("_format", format));
        let lang = self.avt_attr(x, "lang")?.unwrap_or_else(empty);
        holes.push(("_lang", lang));
        let ordinal = self.avt_attr(x, "ordinal")?.unwrap_or_else(|| string(""));
        holes.push(("_ordinal", ordinal));
        let gsep = self
            .avt_attr(x, "grouping-separator")?
            .unwrap_or_else(empty);
        holes.push(("_gsep", gsep));
        let gsize = self.avt_attr(x, "grouping-size")?.unwrap_or_else(empty);
        holes.push(("_gsize", gsize));
        // The numbers are written by `urdr:format-numbers` (section
        // 12.4), which reads the format on each call. A `grouping-size`
        // or `lang` that is not valid is an error before the numbers are
        // worked out, so it is the error reported when they fail too.
        let mut checks = String::new();
        let size = if x.attr("grouping-size").is_some() {
            let v = g("fsize");
            checks.push_str(&format!(
                "let {v} := normalize-space(string({gsize})) \
                 let {v} := if ({v} eq '') then '' else string(xs:integer({v})) ",
                gsize = g("_gsize")
            ));
            v
        } else {
            "()".to_owned()
        };
        let lang = if x.attr("lang").is_some() {
            let v = g("flang");
            checks.push_str(&format!(
                "let {v} := string({lang}) \
                 let {v} := if ({v} eq '' or {v} castable as xs:language) then {v} \
                   else error(QName('{err}', 'err:XTDE0030'), 'xsl:number lang ' || {v} || ' is not a language code') ",
                lang = g("_lang"),
                err = crate::names::ERR_NS
            ));
            v
        } else {
            "()".to_owned()
        };
        if !checks.is_empty() {
            checks.push_str("return ");
        }
        let text = format!(
            "{checks}text {{ Q{{{urdr}}}format-numbers(({raw}), {format}, {lang}, {ordinal}, {gsep}, {size}) }}",
            urdr = urdr_xq_functions::URDR_NAMESPACE,
            format = g("_format"),
            ordinal = g("_ordinal"),
            gsep = g("_gsep"),
        );
        let text = if compat_value {
            format!(
                "let {d} := number(data({value})[1]) return \
                 if ({d} ne {d} or {d} lt 0 or {d} = xs:double('INF')) then text {{ string({d}) }} else {text}",
                d = g("nd1"),
                value = g("_value")
            )
        } else {
            text
        };
        let mut all = holes;
        all.push(("_unused", empty()));
        parse_template(&text, all)
    }

    /// The string value of an instruction's `select` or content as simple
    /// content (section 5.7.2): adjacent text nodes merged, then the
    /// items joined with spaces.
    fn string_value(&mut self, x: &XslElement) -> Result<Expr> {
        Ok(match self.x(x, "select")? {
            Some(sel) => string_join_sep(sel, string(" ")),
            None => {
                let c = self.constructor(&body(x))?;
                let c = self.lift_content(c);
                string_join_sep(c, string(" "))
            }
        })
    }

    /// The content `c` of a node made from its string value, without the
    /// `xsl:result-document` markers in it, which [`Gen::xsl`] then puts
    /// beside the node (they are not part of its value).
    fn lift_content(&mut self, c: Expr) -> Expr {
        if !self.lift || !may_hold_markers(&c) {
            return c;
        }
        let v = self.fresh("content");
        self.pending_lift = Some((v.clone(), c));
        let kept = parse_template(
            &format!(
                "$Q{{{GEN_NS}}}{}[not(. instance of map(*) and map:contains(., '{RESULT_DOCUMENT_KEY}'))]",
                v.local
            ),
            Vec::new(),
        );
        kept.unwrap_or_else(|_| var(v))
    }
}

/// `Some("on-empty")` or `Some("on-non-empty")` for those instructions.
fn conditional(i: &Instr) -> Option<&'static str> {
    match i {
        Instr::Xsl(x) if x.name == "on-empty" => Some("on-empty"),
        Instr::Xsl(x) if x.name == "on-non-empty" => Some("on-non-empty"),
        _ => None,
    }
}

/// `string-join(for $x in e return string($x), sep)`, atomizing nodes.
fn string_join_sep(e: Expr, sep: Expr) -> Expr {
    simple_content(e, sep)
}

/// The string the items of `e` make as simple content (section 5.7.2):
/// zero-length text nodes are dropped and adjacent text nodes merged
/// before the items are atomized and joined with `sep`, by one call of
/// `urdr:simple-content`. Content that is plainly text nodes only
/// ([`text_content`]) is the string of those nodes, made without them.
fn simple_content(e: Expr, sep: Expr) -> Expr {
    if let Some(text) = text_content(&e) {
        return text;
    }
    call(
        urdr_xq_functions::URDR_NAMESPACE,
        "simple-content",
        vec![e, sep],
    )
}

/// The string value of the text nodes `e` constructs, when `e` can only
/// give text nodes, each made from one string ([`one_string`]): literal
/// text, `xsl:text` and `xsl:value-of`, in sequence or under conditions.
/// Such nodes are adjacent and merge into one, so no separator comes
/// between them and the nodes need not be made.
fn text_content(e: &Expr) -> Option<Expr> {
    match &e.kind {
        ExprKind::CompText(Some(value)) if one_string(value) => Some((**value).clone()),
        ExprKind::Sequence(items) => {
            let mut parts = items.iter().map(text_content).collect::<Option<Vec<_>>>()?;
            match parts.len() {
                0 => Some(string("")),
                1 => parts.pop(),
                _ => Some(fn_("concat", parts)),
            }
        }
        ExprKind::If {
            cond,
            then,
            otherwise,
        } => Some(if_(
            (**cond).clone(),
            text_content(then)?,
            text_content(otherwise)?,
        )),
        _ => None,
    }
}

/// Whether `e` is plainly one string: a string literal, a call of
/// `urdr:simple-content`, `fn:concat` or `fn:string-join` as the
/// generator writes them, or a choice between such.
fn one_string(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Literal(Literal::String(_)) => true,
        ExprKind::FunctionCall { name, .. } => {
            let is =
                |uri: &str, local: &str| name.uri.as_deref() == Some(uri) && name.local == local;
            is(urdr_xq_functions::URDR_NAMESPACE, "simple-content")
                || is(FN_NS, "concat")
                || is(FN_NS, "string-join")
        }
        ExprKind::If {
            then, otherwise, ..
        } => one_string(then) && one_string(otherwise),
        _ => false,
    }
}

/// The QName [`Gen::computed_name`] computes, worked out here when the
/// lexical name and the namespace (if given) are fixed strings and the
/// name is right: `fn:QName` of the URI and the name, as the computation
/// at run time ends. A name that is an error gives `None`, so the error
/// is still raised when, and only when, the instruction runs.
fn fixed_name(
    e: &XslElement,
    lexical: &Expr,
    namespace: Option<&Expr>,
    use_default: bool,
) -> Option<Expr> {
    let text = |x: &Expr| match &x.kind {
        ExprKind::Literal(Literal::String(t)) => Some(t.clone()),
        _ => None,
    };
    let lexical = text(lexical)?;
    // As `fn:normalize-space` does.
    let l = lexical
        .split([' ', '\t', '\r', '\n'])
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let (p, n) = l.split_once(':').unwrap_or(("", &l));
    // Names in ASCII only, where being an NCName is plain to see; any
    // other name is checked when the instruction runs.
    let plain = |t: &str| {
        t.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    if !plain(n) || !(p.is_empty() || plain(p)) || (l.contains(':') && p.is_empty()) {
        return None;
    }
    let u = match namespace {
        Some(ns) => Some(text(ns)?),
        None if !use_default && l == "xmlns" => return None,
        None => e
            .settings
            .names
            .namespaces
            .iter()
            .find(|(q, _)| (use_default || !q.is_empty()) && q.as_ref() as &str == p)
            .map(|(_, u)| u.to_string()),
    };
    if (u.is_none() && !p.is_empty()) || u.as_deref() == Some("http://www.w3.org/2000/xmlns/") {
        return None;
    }
    let local = if u.as_deref().unwrap_or("").is_empty() || p == "xmlns" {
        n
    } else {
        &l
    };
    Some(fn_(
        "QName",
        vec![u.as_deref().map_or_else(empty, string), string(local)],
    ))
}

/// The name of the function of template `i` in mode `mode`.
/// The function running the rules of mode `m` from index `k` on.
fn chain_fn(m: usize, k: usize, to: Option<usize>) -> String {
    match to {
        Some(to) => format!("m{m}-r{k}-{to}"),
        None => format!("m{m}-r{k}"),
    }
}

/// The function of template `i`: `t{i}` when called by name, `t{i}-{m}-{k}`
/// when it runs as rule `k` of mode `m`.
fn template_fn(i: usize, rule: Option<(usize, usize)>) -> String {
    match rule {
        Some((m, k)) => format!("t{i}-{m}-{k}"),
        None => format!("t{i}"),
    }
}

/// The collation of an `xsl:sort` or `xsl:merge-key` without a
/// `collation` attribute: a collation of the Unicode Collation Algorithm
/// when `lang` or `case-order` chooses one (section 13.1.3), else the
/// default collation.
fn lang_collation(s: &XslElement) -> Option<String> {
    let lang = avt_text(s, "lang").map(|l| l.trim().to_owned());
    let case = avt_text(s, "case-order").map(|c| c.trim().to_owned());
    let mut params = Vec::new();
    if let Some(l) = lang.filter(|l| is_language(l)) {
        params.push(format!("lang={l}"));
    }
    match case.as_deref() {
        Some("upper-first") => params.push("caseFirst=upper".to_owned()),
        Some("lower-first") => params.push("caseFirst=lower".to_owned()),
        _ => {}
    }
    if params.is_empty() {
        s.settings.default_collation.clone()
    } else {
        params.push("fallback=yes".to_owned());
        Some(format!(
            "http://www.w3.org/2013/collation/UCA?{}",
            params.join(";")
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const TEXT: &str = "($Q{urn:urdr:xslt}_a, 1 + $Q{urn:urdr:xslt}_a)";

    /// A variable of the stylesheet, written at bytes 3 to 5.
    fn var(local: &str) -> Expr {
        Expr::new(ExprKind::VarRef(name("", local)), Span { start: 3, end: 5 })
    }

    fn kept() -> Option<usize> {
        PARSED.with(|p| p.borrow().as_ref().map(HashMap::len))
    }

    #[test]
    fn a_text_parsed_once_gives_each_caller_its_own() {
        let x = parse_template(TEXT, vec![("_a", var("x"))]).unwrap();
        let y = parse_template(TEXT, vec![("_a", var("y"))]).unwrap();
        assert_ne!(x, y);
        assert_eq!(kept(), None);

        let _generation = ParsedTexts::open();
        let mut first = parse_template(TEXT, vec![("_a", var("x"))]).unwrap();
        assert_eq!(first, x);
        // What a caller does to its expression is not seen by the next.
        stamp(&mut first, Span { start: 7, end: 9 });
        assert_ne!(first, x);
        assert_eq!(parse_template(TEXT, vec![("_a", var("y"))]).unwrap(), y);
        assert_eq!(parse_template(TEXT, vec![("_a", var("x"))]).unwrap(), x);
        assert_eq!(kept(), Some(1));
    }

    #[test]
    fn nothing_is_kept_after_a_generation() {
        {
            let _outer = ParsedTexts::open();
            {
                let _inner = ParsedTexts::open();
                parse_template(TEXT, vec![("_a", var("x"))]).unwrap();
            }
            assert_eq!(kept(), Some(1));
            assert!(parse_template("1 +", Vec::new()).is_err());
            assert_eq!(kept(), Some(1));
        }
        assert_eq!(kept(), None);
    }
}
