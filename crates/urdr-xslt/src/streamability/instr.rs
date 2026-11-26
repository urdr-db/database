//! Streamability of instructions, sequence constructors and declarations
//! (sections 19.8.3 to 19.8.7, and the guarantees of section 19.10).

use std::collections::{HashMap, HashSet};

use urdr_xq_syntax::ast::{Axis, Expr, KindTest, NodeTest, SequenceType};

use super::expr::{calls, refers_to_streaming};
use super::{
    AccPlace, Binding, Ctx, Operand, Posture, Ps, Sweep, UType, Usage, general, general_ps,
    many_nodes, type_adjusted, type_usage,
};
use crate::compile::{Instr, Stylesheet, Value, XslElement};
use crate::error::{Result, XsltError};
use crate::generate::{StreamGen, holeable};
use crate::tree::Pos;
use crate::xpath::{AvtPart, resolve_qname};

/// An expanded name.
type Name = (String, String);

/// The streamability category of a stylesheet function (section 19.8.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Category {
    Unclassified,
    Absorbing,
    Inspection,
    Filter,
    ShallowDescent,
    DeepDescent,
    Ascent,
}

/// What the analysis needs of a stylesheet function.
pub(crate) struct Function<'s> {
    pub(crate) category: Category,
    /// The declared types of the parameters.
    pub(crate) params: Vec<Option<&'s SequenceType>>,
    /// The declared result type.
    pub(crate) ret: Option<&'s SequenceType>,
}

/// The streamability analysis of one stylesheet.
pub(crate) struct Analyzer<'s> {
    s: &'s Stylesheet,
    functions: HashMap<(String, String, usize), Function<'s>>,
    named: HashMap<Name, &'s XslElement>,
    /// Modes declared with `streamable="yes"`; the unnamed mode is
    /// `("", "#unnamed")`.
    modes: HashSet<Name>,
    /// Attribute sets and whether they are declared streamable.
    attribute_sets: HashMap<Name, bool>,
    /// Declared types of global variables and parameters.
    globals: HashMap<Name, Option<&'s SequenceType>>,
}

fn yes(e: &XslElement, attr: &str) -> bool {
    matches!(e.text(attr).map(str::trim), Some("yes" | "true" | "1"))
}

fn qname(e: &XslElement, text: &str) -> Option<Name> {
    resolve_qname(text.trim(), &e.settings.names, None)
        .ok()
        .map(|n| (n.uri, n.local))
}

fn name_of(e: &XslElement) -> Option<Name> {
    qname(e, e.text("name")?)
}

fn expr_attr<'a>(e: &'a XslElement, attr: &str) -> Option<&'a Expr> {
    match &e.attr(attr)?.value {
        Value::Expr(x) => Some(x),
        _ => None,
    }
}

fn pattern_attr<'a>(e: &'a XslElement, attr: &str) -> Option<&'a Expr> {
    match &e.attr(attr)?.value {
        Value::Pattern(x) => Some(x),
        _ => None,
    }
}

fn type_attr<'a>(e: &'a XslElement, attr: &str) -> Option<&'a SequenceType> {
    match &e.attr(attr)?.value {
        Value::Type(t) => Some(t),
        _ => None,
    }
}

fn xsl_children<'a>(e: &'a XslElement, local: &'a str) -> impl Iterator<Item = &'a XslElement> {
    e.children.iter().filter_map(move |c| match c {
        Instr::Xsl(x) if x.name == local => Some(x),
        _ => None,
    })
}

/// Children of an instruction that are not part of its sequence
/// constructor.
const NOT_CONTENT: &[&str] = &[
    "param",
    "sort",
    "with-param",
    "context-item",
    "fallback",
    "catch",
    "on-completion",
    "matching-substring",
    "non-matching-substring",
    "when",
    "otherwise",
    "merge-source",
    "merge-action",
    "merge-key",
    "accumulator-rule",
];

fn content(e: &XslElement) -> impl Iterator<Item = &Instr> {
    e.children
        .iter()
        .filter(|c| !matches!(c, Instr::Xsl(x) if NOT_CONTENT.contains(&x.name)))
}

fn category(e: &XslElement) -> Category {
    match e.text("streamability").map(str::trim) {
        Some("absorbing") => Category::Absorbing,
        Some("inspection") => Category::Inspection,
        Some("filter") => Category::Filter,
        Some("shallow-descent") => Category::ShallowDescent,
        Some("deep-descent") => Category::DeepDescent,
        Some("ascent") => Category::Ascent,
        _ => Category::Unclassified,
    }
}

/// The more restrictive type-determined usage of two declared types.
fn restrictive(a: Option<&SequenceType>, b: Option<&SequenceType>) -> Usage {
    let (x, y) = (type_usage(a), type_usage(b));
    if x == Usage::Absorption || y == Usage::Absorption {
        Usage::Absorption
    } else if x == Usage::Inspection || y == Usage::Inspection {
        Usage::Inspection
    } else {
        Usage::Navigation
    }
}

impl<'s> Analyzer<'s> {
    pub(crate) fn new(s: &'s Stylesheet) -> Analyzer<'s> {
        let mut a = Analyzer {
            s,
            functions: HashMap::new(),
            named: HashMap::new(),
            modes: HashSet::new(),
            attribute_sets: HashMap::new(),
            globals: HashMap::new(),
        };
        // Declarations come lowest precedence first, so later ones win.
        for d in &s.declarations {
            let e = &d.element;
            match e.name {
                "function" => {
                    if let Some((uri, local)) = name_of(e) {
                        let params: Vec<Option<&SequenceType>> = xsl_children(e, "param")
                            .map(|p| type_attr(p, "as"))
                            .collect();
                        a.functions.insert(
                            (uri, local, params.len()),
                            Function {
                                category: category(e),
                                params,
                                ret: type_attr(e, "as"),
                            },
                        );
                    }
                }
                "template" => {
                    if let Some(n) = name_of(e) {
                        a.named.insert(n, e);
                    }
                }
                "mode" => {
                    // A declaration of higher precedence wins.
                    let n = name_of(e).unwrap_or_else(|| (String::new(), "#unnamed".to_owned()));
                    if yes(e, "streamable") {
                        a.modes.insert(n);
                    } else if e.attr("streamable").is_some() {
                        a.modes.remove(&n);
                    }
                }
                "attribute-set" => {
                    if let Some(n) = name_of(e) {
                        let streamable = yes(e, "streamable");
                        let entry = a.attribute_sets.entry(n).or_insert(true);
                        *entry = *entry && streamable;
                    }
                }
                "variable" | "param" => {
                    if let Some(n) = name_of(e) {
                        a.globals.insert(n, type_attr(e, "as"));
                    }
                }
                _ => {}
            }
        }
        a
    }

    pub(super) fn function(&self, uri: &str, local: &str, arity: usize) -> Option<&Function<'s>> {
        self.functions
            .get(&(uri.to_owned(), local.to_owned(), arity))
    }

    pub(super) fn global_type(&self, uri: &str, local: &str) -> UType {
        self.global_decl_type(uri, local)
            .map_or(UType::ANY, |t| UType::of(&t))
    }

    pub(super) fn global_decl_type(&self, uri: &str, local: &str) -> Option<SequenceType> {
        self.globals
            .get(&(uri.to_owned(), local.to_owned()))
            .copied()
            .flatten()
            .cloned()
    }

    fn fail(&self, pos: Pos, what: String) -> XsltError {
        XsltError::new(
            "XTSE3430",
            format!("{what}, so it is not guaranteed streamable"),
        )
        .at(Some(self.s.sources.location(pos)))
    }

    /// Checks every declared-streamable construct.
    pub(crate) fn check(&self) -> Result<()> {
        for d in self.s.declarations.iter().filter(|d| d.package == 0) {
            let e = &d.element;
            match e.name {
                "function" => self.check_function(e)?,
                "template" => self.check_template(e)?,
                "attribute-set" if yes(e, "streamable") => self.check_attribute_set(e)?,
                "accumulator" if yes(e, "streamable") => self.check_accumulator(e)?,
                _ => {}
            }
            self.check_nested(&e.children, false)?;
        }
        Ok(())
    }

    /// Checks the streamable `xsl:source-document` and `xsl:merge-source`
    /// elements among `instrs`, at any depth.
    /// `in_group` says an `xsl:for-each-group` encloses them.
    fn check_nested(&self, instrs: &[Instr], in_group: bool) -> Result<()> {
        for i in instrs {
            match i {
                Instr::Xsl(x) => {
                    if x.name == "source-document" && yes(x, "streamable") {
                        let mut cx = Ctx::new(Posture::Striding, UType::DOCUMENT);
                        if in_group {
                            // A group of streamed nodes cannot reach here
                            // (the enclosing construct is free-ranging).
                            cx.group = Some(Ps::grounded(UType::ANY));
                        }
                        let body = self.seq_of(content(x), &self.in_sequence(&cx));
                        if !body.is_grounded() || body.is_free() {
                            return Err(self.fail(
                                x.pos,
                                "the content of this xsl:source-document is not grounded and motionless or consuming".to_owned(),
                            ));
                        }
                    }
                    if x.name == "merge-source" && yes(x, "streamable") {
                        self.check_merge_source(x)?;
                    }
                    self.check_nested(&x.children, in_group || x.name == "for-each-group")?;
                }
                Instr::Literal(l) => self.check_nested(&l.children, in_group)?,
                Instr::Unknown(u) => self.check_nested(&u.fallbacks, in_group)?,
                Instr::Text(..) | Instr::TextTemplate(..) => {}
            }
        }
        Ok(())
    }

    fn check_merge_source(&self, x: &XslElement) -> Result<()> {
        if x.attr("for-each-source").is_none() {
            return Err(self.fail(
                x.pos,
                "this streamable xsl:merge-source has no for-each-source".to_owned(),
            ));
        }
        if yes(x, "sort-before-merge") {
            return Err(self.fail(
                x.pos,
                "this streamable xsl:merge-source sorts before merging".to_owned(),
            ));
        }
        if let Some(sel) = expr_attr(x, "select") {
            let ps = self.top(sel, &Ctx::new(Posture::Striding, UType::DOCUMENT));
            if !matches!(ps.posture, Posture::Striding | Posture::Grounded) || ps.is_free() {
                return Err(self.fail(
                    x.pos,
                    "the select expression of this xsl:merge-source is not striding or grounded"
                        .to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// The modes a template rule applies to; `None` stands for `#all`.
    fn template_modes(&self, t: &XslElement) -> Vec<Option<Name>> {
        let default = t.settings.default_mode.as_ref().map_or_else(
            || (String::new(), "#unnamed".to_owned()),
            |n| (n.uri.clone(), n.local.clone()),
        );
        match t.text("mode") {
            None => vec![Some(default)],
            Some(list) => list
                .split_whitespace()
                .map(|m| match m {
                    "#all" => None,
                    "#default" => Some(default.clone()),
                    "#unnamed" => Some((String::new(), "#unnamed".to_owned())),
                    _ => qname(t, m),
                })
                .collect(),
        }
    }

    /// What the streaming executor needs to stream the stylesheet's
    /// streamable modes ([`StreamGen`]).
    pub(crate) fn stream_gen(&self) -> StreamGen {
        let modes = self
            .modes
            .iter()
            .map(|n| (!(n.0.is_empty() && n.1 == "#unnamed")).then(|| n.clone()))
            .collect();
        let bursts = self
            .s
            .declarations
            .iter()
            .map(|d| &d.element)
            .filter(|t| t.name == "template" && pattern_attr(t, "match").is_some())
            .filter(|t| {
                self.template_modes(t).into_iter().any(|m| match m {
                    None => !self.modes.is_empty(),
                    Some(m) => self.modes.contains(&m),
                })
            })
            .filter(|t| !self.hole_shaped(t))
            .map(|t| t.pos)
            .collect();
        let mut patterns = Vec::new();
        for t in self.s.declarations.iter().map(|d| &d.element) {
            let Some(p) = pattern_attr(t, "match").filter(|_| t.name == "template") else {
                continue;
            };
            for m in self.template_modes(t) {
                let m = m.map(|n| (!(n.0.is_empty() && n.1 == "#unnamed")).then_some(n));
                patterns.push((m, p.clone()));
            }
        }
        StreamGen {
            modes,
            bursts,
            patterns,
        }
    }

    /// Whether the executor can run template rule `t` on its node without
    /// the node's children: its body applies templates to the children
    /// once, in a streamable mode, outside any instruction that repeats or
    /// changes the focus ([`holeable`]), and is motionless apart from that.
    fn hole_shaped(&self, t: &XslElement) -> bool {
        fn walk(instrs: &[Instr], allowed: bool, found: &mut Vec<(bool, *const XslElement)>) {
            for i in instrs {
                match i {
                    Instr::Xsl(x) => {
                        if x.name == "apply-templates" && holeable(x).is_some() {
                            found.push((allowed, std::ptr::from_ref(x)));
                        }
                        let keeps =
                            matches!(x.name, "element" | "if" | "choose" | "when" | "otherwise")
                                || (x.name == "copy" && x.attr("select").is_none());
                        walk(&x.children, allowed && keeps, found);
                    }
                    Instr::Literal(l) => walk(&l.children, allowed, found),
                    Instr::Unknown(_) | Instr::Text(..) | Instr::TextTemplate(..) => {}
                }
            }
        }
        fn strip(instrs: &[Instr], hole: *const XslElement) -> Vec<Instr> {
            instrs
                .iter()
                .filter(|i| !matches!(i, Instr::Xsl(x) if std::ptr::eq(x, hole)))
                .map(|i| match i {
                    // The children are stripped before the element is
                    // copied: `hole` points into the original.
                    Instr::Xsl(x) => {
                        let children = strip(&x.children, hole);
                        let mut x = x.clone();
                        x.children = children;
                        Instr::Xsl(x)
                    }
                    Instr::Literal(l) => {
                        let children = strip(&l.children, hole);
                        let mut l = l.clone();
                        l.children = children;
                        Instr::Literal(l)
                    }
                    other => other.clone(),
                })
                .collect()
        }
        let Some(pattern) = pattern_attr(t, "match") else {
            return false;
        };
        let mut found = Vec::new();
        walk(&t.children, true, &mut found);
        let [(true, hole)] = found[..] else {
            return false;
        };
        // `hole` is only compared with the elements of the body.
        let target = t
            .children
            .iter()
            .find_map(|i| find_by_ptr(i, hole))
            .and_then(|at| at.text("mode").map(str::trim).map(str::to_owned));
        let default = || {
            t.settings.default_mode.as_ref().map_or_else(
                || (String::new(), "#unnamed".to_owned()),
                |n| (n.uri.clone(), n.local.clone()),
            )
        };
        let streamed = match target.as_deref() {
            Some("#current") => true,
            None | Some("#default") => self.modes.contains(&default()),
            Some("#unnamed") => self.modes.contains(&(String::new(), "#unnamed".to_owned())),
            Some(m) => qname(t, m).is_some_and(|n| self.modes.contains(&n)),
        };
        if !streamed {
            return false;
        }
        let rest = strip(&t.children, hole);
        let mut cx = Ctx::new(Posture::Striding, self.match_type(pattern));
        for p in rest.iter().filter_map(|i| match i {
            Instr::Xsl(x) if x.name == "param" => Some(x),
            _ => None,
        }) {
            let ps = self.select_or_content(p, &cx, Usage::Navigation);
            if !ps.is_motionless() || ps.is_free() {
                return false;
            }
            if let Some((uri, local)) = name_of(p) {
                let ty = type_attr(p, "as");
                cx.vars = cx.vars.bind(
                    &uri,
                    &local,
                    Binding::Plain(ty.map_or(UType::ANY, UType::of), ty.cloned()),
                );
            }
        }
        let body = self.seq_of(
            rest.iter()
                .filter(|c| !matches!(c, Instr::Xsl(x) if NOT_CONTENT.contains(&x.name))),
            &self.in_sequence(&cx),
        );
        body.is_still()
            && !content_any(&rest, false, &|e| {
                calls(e, &[("position", 0), ("last", 0)], false)
            })
    }

    fn check_template(&self, t: &XslElement) -> Result<()> {
        let Some(pattern) = pattern_attr(t, "match") else {
            return Ok(());
        };
        let streaming = self.template_modes(t).into_iter().any(|m| match m {
            None => !self.modes.is_empty(),
            Some(m) => self.modes.contains(&m),
        });
        if !streaming {
            return Ok(());
        }
        let base = Ctx::new(Posture::Striding, UType::ANY);
        if !self.pattern_motionless(pattern, &base) {
            return Err(self.fail(
                t.pos,
                "the match pattern of this template rule in a streamable mode is not motionless"
                    .to_owned(),
            ));
        }
        let mut cx = Ctx::new(Posture::Striding, self.match_type(pattern));
        for p in xsl_children(t, "param") {
            let ps = self.select_or_content(p, &cx, Usage::Navigation);
            if !ps.is_motionless() || ps.is_free() {
                return Err(self.fail(
                    p.pos,
                    "the default value of this parameter of a template rule in a streamable mode is not motionless".to_owned(),
                ));
            }
            if let Some((uri, local)) = name_of(p) {
                let ty = type_attr(p, "as");
                cx.vars = cx.vars.bind(
                    &uri,
                    &local,
                    Binding::Plain(ty.map_or(UType::ANY, UType::of), ty.cloned()),
                );
            }
        }
        let body = self.seq_of(content(t), &self.in_sequence(&cx));
        let adjusted = type_adjusted(body, type_attr(t, "as"));
        if body.is_free() || adjusted.is_free() {
            return Err(self.fail(
                t.pos,
                "the body of this template rule in a streamable mode is free-ranging".to_owned(),
            ));
        }
        if !adjusted.is_grounded() {
            return Err(self.fail(
                t.pos,
                "this template rule in a streamable mode returns streamed nodes".to_owned(),
            ));
        }
        Ok(())
    }

    fn check_function(&self, f: &XslElement) -> Result<()> {
        let category = category(f);
        if category == Category::Unclassified {
            return Ok(());
        }
        let params: Vec<&XslElement> = xsl_children(f, "param").collect();
        let Some(first) = params.first() else {
            return Err(XsltError::new(
                "XTSE3155",
                "a function without parameters cannot name a streamability category",
            )
            .at(Some(self.s.sources.location(f.pos))));
        };
        let t0 = type_attr(first, "as");
        let fail = |what: &str| Err(self.fail(f.pos, format!("this {what} function")));
        if category != Category::Absorbing && many_nodes(t0) {
            return fail("function's streaming parameter allows several nodes, so this");
        }
        let mut cx = Ctx::new(Posture::Roaming, UType::NONE);
        cx.acc = AccPlace::Sequence { after: false };
        let ty0 = t0.map_or(UType::ANY, UType::of);
        let streaming = match category {
            Category::Absorbing if many_nodes(t0) => {
                Binding::Streaming(Posture::Striding, Sweep::Consuming, ty0)
            }
            Category::Ascent => Binding::Streaming(Posture::Climbing, Sweep::Motionless, ty0),
            _ => Binding::Streaming(Posture::Striding, Sweep::Motionless, ty0),
        };
        for (i, p) in params.iter().enumerate() {
            if let Some((uri, local)) = name_of(p) {
                let ty = type_attr(p, "as");
                let b = if i == 0 {
                    streaming.clone()
                } else {
                    Binding::Plain(ty.map_or(UType::ANY, UType::of), ty.cloned())
                };
                cx.vars = cx.vars.bind(&uri, &local, b);
            }
        }
        let body = self.seq_of(content(f), &cx);
        let r = type_adjusted(body, type_attr(f, "as"));
        use Posture::*;
        use Sweep::*;
        let ok = !r.is_free()
            && match category {
                Category::Absorbing => r.posture == Grounded,
                Category::Inspection => r.posture == Grounded && r.sweep == Motionless,
                // As the rules of the categories say: a filter or
                // shallow-descent body must be striding, a deep-descent
                // body crawling, not grounded.
                Category::Filter => r.posture == Striding && r.sweep == Motionless,
                Category::ShallowDescent => r.posture == Striding,
                Category::DeepDescent => r.posture == Crawling,
                Category::Ascent => {
                    matches!(r.posture, Climbing | Grounded) && r.sweep == Motionless
                }
                Category::Unclassified => true,
            };
        if !ok {
            let name = f
                .text("streamability")
                .unwrap_or_default()
                .trim()
                .to_owned();
            return Err(self.fail(
                f.pos,
                format!("the body of this {name} function does not meet the rules of its category"),
            ));
        }
        Ok(())
    }

    fn check_attribute_set(&self, a: &XslElement) -> Result<()> {
        for n in a
            .text("use-attribute-sets")
            .unwrap_or_default()
            .split_whitespace()
        {
            if let Some(n) = qname(a, n)
                && self.attribute_sets.get(&n) != Some(&true)
            {
                // An error of its own (section 10.2.2).
                return Err(XsltError::new(
                    "XTSE0730",
                    format!(
                        "this streamable attribute set uses {}, which is not declared streamable",
                        n.1
                    ),
                )
                .at(Some(self.s.sources.location(a.pos))));
            }
        }
        let cx = self.in_sequence(&Ctx::new(Posture::Striding, UType::ELEMENT));
        for x in xsl_children(a, "attribute") {
            let ps = self.instr(&Instr::Xsl(x.clone()), &cx);
            if !ps.is_motionless() || ps.is_free() {
                return Err(self.fail(
                    x.pos,
                    "this attribute of a streamable attribute set is not motionless".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn check_accumulator(&self, a: &XslElement) -> Result<()> {
        if let Some(init) = expr_attr(a, "initial-value") {
            let ps = type_adjusted(
                self.top(init, &Ctx::new(Posture::Striding, UType::DOCUMENT)),
                type_attr(a, "as"),
            );
            if !ps.is_still() {
                return Err(self.fail(
                    a.pos,
                    "the initial value of this streamable accumulator is not grounded and motionless"
                        .to_owned(),
                ));
            }
        }
        let value = Binding::Plain(
            type_attr(a, "as").map_or(UType::ANY, UType::of),
            type_attr(a, "as").cloned(),
        );
        for r in xsl_children(a, "accumulator-rule") {
            let Some(pattern) = pattern_attr(r, "match") else {
                continue;
            };
            let base = Ctx::new(Posture::Striding, UType::ANY);
            if !self.pattern_motionless(pattern, &base) {
                return Err(self.fail(
                    r.pos,
                    "the match pattern of this rule of a streamable accumulator is not motionless"
                        .to_owned(),
                ));
            }
            let mut cx = Ctx::new(Posture::Striding, self.match_type(pattern));
            cx.vars = cx.vars.bind("", "value", value.clone());
            cx.acc = AccPlace::Rule {
                end: r.text("phase").map(str::trim) == Some("end"),
            };
            let ps = type_adjusted(
                self.select_or_content(r, &cx, Usage::Transmission),
                type_attr(a, "as"),
            );
            if !ps.is_still() {
                return Err(self.fail(
                    r.pos,
                    "this rule of a streamable accumulator is not grounded and motionless"
                        .to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// `cx` for the instructions of a sequence constructor.
    fn in_sequence(&self, cx: &Ctx) -> Ctx {
        let mut c = cx.clone();
        if !matches!(c.acc, AccPlace::Rule { .. } | AccPlace::Sequence { .. }) {
            c.acc = AccPlace::Sequence { after: false };
        }
        c
    }

    /// A sequence constructor (section 19.8.2).
    pub(super) fn seq_of<'a>(&self, instrs: impl Iterator<Item = &'a Instr>, cx: &Ctx) -> Ps {
        let mut cx = cx.clone();
        let mut after = matches!(cx.acc, AccPlace::Sequence { after: true });
        let mut ops = Vec::new();
        let mut ty = UType::NONE;
        for i in instrs {
            if matches!(i, Instr::Xsl(x) if NOT_CONTENT.contains(&x.name)) {
                continue;
            }
            if !matches!(cx.acc, AccPlace::Rule { .. }) {
                cx.acc = AccPlace::Sequence { after };
            }
            let ps = self.instr(i, &cx);
            if ps.sweep == Sweep::Consuming {
                after = true;
            }
            ty = ty.union(ps.ty);
            let usage = if matches!(i, Instr::TextTemplate(..)) {
                Usage::Absorption
            } else {
                Usage::Transmission
            };
            ops.push(Operand::new(ps, usage));
            if let Instr::Xsl(x) = i
                && x.name == "variable"
                && let Some((uri, local)) = name_of(x)
            {
                let t = type_attr(x, "as");
                cx.vars = cx.vars.bind(
                    &uri,
                    &local,
                    Binding::Plain(
                        t.map_or_else(|| self.variable_type(x), UType::of),
                        t.cloned(),
                    ),
                );
            }
        }
        general_ps(&ops, false, ty)
    }

    /// The static type of a variable without `as`: of its `select`, or a
    /// document node for content.
    fn variable_type(&self, x: &XslElement) -> UType {
        if x.attr("select").is_some() {
            UType::ANY
        } else if x.children.is_empty() {
            UType::STRING
        } else {
            UType::DOCUMENT
        }
    }

    fn body(&self, e: &XslElement, cx: &Ctx) -> Ps {
        self.seq_of(content(e), &self.in_sequence(cx))
    }

    /// The `select` expression of `e`, or else its content.
    fn select_or_content(&self, e: &XslElement, cx: &Ctx, _usage: Usage) -> Ps {
        match expr_attr(e, "select") {
            Some(s) => self.top(s, cx),
            None => self.body(e, cx),
        }
    }

    /// An attribute value template: its expressions are absorbed.
    fn avt(&self, parts: &[AvtPart], cx: &Ctx) -> Ps {
        let ops: Vec<Operand> = parts
            .iter()
            .filter_map(|p| match p {
                AvtPart::Expr(x) => Some(Operand::new(self.top(x, cx), Usage::Absorption)),
                AvtPart::Text(_) => None,
            })
            .collect();
        general_ps(&ops, false, UType::STRING)
    }

    /// Every attribute value template of `e`, as absorbed operands.
    fn avts(&self, e: &XslElement, cx: &Ctx, except: &[&str]) -> Vec<Operand> {
        e.attrs
            .iter()
            .filter(|a| !except.contains(&a.name))
            .filter_map(|a| match &a.value {
                Value::Avt(parts) => Some(Operand::new(self.avt(parts, cx), Usage::Absorption)),
                _ => None,
            })
            .collect()
    }

    /// An optional expression attribute as an operand.
    fn expr_op(&self, e: &XslElement, attr: &str, cx: &Ctx, usage: Usage) -> Option<Operand> {
        expr_attr(e, attr).map(|x| Operand::new(self.top(x, cx), usage))
    }

    /// The `select` or content of `e` as an operand.
    fn select_op(&self, e: &XslElement, cx: &Ctx, usage: Usage) -> Operand {
        Operand::new(self.select_or_content(e, cx, usage), usage)
    }

    /// Whether the attribute sets `names` (as written on `e`) are all
    /// declared streamable.
    fn streamable_sets(&self, e: &XslElement, names: Option<&str>) -> bool {
        names
            .unwrap_or_default()
            .split_whitespace()
            .all(|n| qname(e, n).is_none_or(|n| self.attribute_sets.get(&n) == Some(&true)))
    }

    /// The `xsl:with-param` children of `e`, with the usage their type
    /// (or the target's parameter type) determines.
    fn with_params(&self, e: &XslElement, cx: &Ctx, target: Option<&XslElement>) -> Vec<Operand> {
        xsl_children(e, "with-param")
            .map(|w| {
                let mine = type_attr(w, "as");
                let theirs = target.and_then(|t| {
                    let n = name_of(w)?;
                    xsl_children(t, "param")
                        .find(|p| name_of(p).as_ref() == Some(&n))
                        .and_then(|p| type_attr(p, "as"))
                });
                let u = restrictive(mine, theirs);
                Operand::new(self.select_or_content(w, cx, u), u)
            })
            .collect()
    }

    /// The operands of the `xsl:sort` children of `e`, evaluated with a
    /// grounded focus of type `ty`.
    fn sorts(&self, e: &XslElement, cx: &Ctx, posture: Posture, ty: UType) -> Vec<Operand> {
        let mut ops = Vec::new();
        for s in xsl_children(e, "sort") {
            ops.extend(self.avts(s, cx, &[]));
            let inner = cx.focus(posture, ty);
            ops.push(
                Operand::new(
                    self.select_or_content(s, &inner, Usage::Absorption),
                    Usage::Absorption,
                )
                .higher(),
            );
        }
        ops
    }

    /// The context item as an operand.
    fn dot(cx: &Ctx) -> Ps {
        Ps::new(cx.posture, Sweep::Motionless, cx.ty)
    }

    /// An instruction, literal result element or text node of a sequence
    /// constructor (section 19.8.4).
    pub(super) fn instr(&self, i: &Instr, cx: &Ctx) -> Ps {
        match i {
            Instr::Text(..) => Ps::grounded(UType::TEXT),
            Instr::TextTemplate(parts, _) => self.avt(parts, cx).with_ty(UType::TEXT),
            Instr::Unknown(u) => {
                let body = self.seq_of(u.fallbacks.iter(), cx);
                general_ps(&[Operand::new(body, Usage::Transmission)], false, body.ty)
            }
            Instr::Literal(l) => {
                let mut ops = vec![Operand::new(
                    self.seq_of(l.children.iter(), &self.in_sequence(cx)),
                    Usage::Absorption,
                )];
                for (_, parts, _) in &l.attrs {
                    ops.push(Operand::new(self.avt(parts, cx), Usage::Absorption));
                }
                let sets = l
                    .xsl_attrs
                    .iter()
                    .find(|(a, _)| a == "use-attribute-sets")
                    .map(|(_, v)| v.as_str());
                if let Some(sets) = sets {
                    let ok = sets.split_whitespace().all(|n| {
                        resolve_qname(n, &l.settings.names, None)
                            .ok()
                            .is_none_or(|n| {
                                self.attribute_sets.get(&(n.uri, n.local)) == Some(&true)
                            })
                    });
                    if !ok {
                        return Ps::roaming(UType::ELEMENT);
                    }
                }
                general_ps(&ops, false, UType::ELEMENT)
            }
            // An instruction processed with XSLT 1.0 behaviour is roaming
            // and free-ranging, whatever else is said of it (section 3.9.1).
            Instr::Xsl(x) if x.settings.backwards_compatible() => Ps::roaming(UType::ANY),
            Instr::Xsl(x) => self.xsl(x, cx),
        }
    }

    fn xsl(&self, x: &XslElement, cx: &Ctx) -> Ps {
        use Usage::*;
        let top = |a: &str| expr_attr(x, a).map(|e| self.top(e, cx));
        match x.name {
            "analyze-string" => {
                let mut ops: Vec<Operand> = self
                    .expr_op(x, "select", cx, Absorption)
                    .into_iter()
                    .collect();
                ops.extend(self.avts(x, cx, &[]));
                let inner = cx.focus(Posture::Grounded, UType::STRING);
                for c in ["matching-substring", "non-matching-substring"] {
                    for m in xsl_children(x, c) {
                        ops.push(Operand::new(self.body(m, &inner), Navigation));
                    }
                }
                general_ps(&ops, false, UType::ANY)
            }
            "apply-imports" | "next-match" => {
                let mut ops = vec![Operand::new(Self::dot(cx), Absorption)];
                ops.extend(self.with_params(x, cx, None));
                general_ps(&ops, false, UType::ANY)
            }
            "apply-templates" => self.apply_templates(x, cx),
            "assert" => {
                let mut ops: Vec<Operand> = self
                    .expr_op(x, "test", cx, Inspection)
                    .into_iter()
                    .collect();
                ops.push(self.select_op(x, cx, Absorption));
                ops.extend(self.avts(x, cx, &[]));
                general_ps(&ops, false, UType::NONE)
            }
            "attribute"
            | "comment"
            | "processing-instruction"
            | "namespace"
            | "value-of"
            | "message"
            | "result-document"
            | "document" => {
                let mut ops = self.avts(x, cx, &[]);
                ops.push(self.select_op(x, cx, Absorption));
                let ty = match x.name {
                    "attribute" => UType::ATTRIBUTE,
                    "comment" => UType::COMMENT,
                    "processing-instruction" => UType::PI,
                    "namespace" => UType::NAMESPACE,
                    "value-of" => UType::TEXT,
                    "document" => UType::DOCUMENT,
                    _ => UType::NONE,
                };
                general_ps(&ops, false, ty)
            }
            "element" => {
                if !self.streamable_sets(x, x.text("use-attribute-sets")) {
                    return Ps::roaming(UType::ELEMENT);
                }
                let mut ops = self.avts(x, cx, &[]);
                ops.push(Operand::new(self.body(x, cx), Absorption));
                general_ps(&ops, false, UType::ELEMENT)
            }
            "break" | "sequence" | "on-empty" | "on-non-empty" => {
                let s = self.select_or_content(x, cx, Transmission);
                general_ps(&[Operand::new(s, Transmission)], false, s.ty)
            }
            "call-template" => {
                let target = x
                    .text("name")
                    .and_then(|n| qname(x, n))
                    .and_then(|n| self.named.get(&n).copied());
                let mut ops = Vec::new();
                let context = target.and_then(|t| xsl_children(t, "context-item").next());
                let absent = context.is_some_and(|c| {
                    matches!(c.text("use").map(str::trim), Some("absent" | "prohibited"))
                });
                if !absent {
                    let u = type_usage(context.and_then(|c| type_attr(c, "as")));
                    ops.push(Operand::new(Self::dot(cx), u));
                }
                ops.extend(self.with_params(x, cx, target));
                let ty = target
                    .and_then(|t| type_attr(t, "as"))
                    .map_or(UType::ANY, UType::of);
                general_ps(&ops, false, ty)
            }
            "choose" => {
                let mut ops = Vec::new();
                let mut ty = UType::NONE;
                for w in xsl_children(x, "when") {
                    ops.extend(self.expr_op(w, "test", cx, Inspection));
                    let b = self.body(w, cx);
                    ty = ty.union(b.ty);
                    ops.push(Operand::new(b, Transmission).choice());
                }
                for o in xsl_children(x, "otherwise") {
                    let b = self.body(o, cx);
                    ty = ty.union(b.ty);
                    ops.push(Operand::new(b, Transmission).choice());
                }
                general_ps(&ops, false, ty)
            }
            "if" => {
                let b = self.body(x, cx);
                let ops: Vec<Operand> = self
                    .expr_op(x, "test", cx, Inspection)
                    .into_iter()
                    .chain([Operand::new(b, Transmission)])
                    .collect();
                general_ps(&ops, false, b.ty)
            }
            "copy" => {
                if !self.streamable_sets(x, x.text("use-attribute-sets")) {
                    return Ps::roaming(UType::NODES);
                }
                let select = top("select");
                let s = select.unwrap_or_else(|| Self::dot(cx));
                let ty =
                    s.ty.intersect(UType::NODES)
                        .union(if s.ty.meets(UType::ATOMIC) {
                            UType::ATOMIC
                        } else {
                            UType::NONE
                        });
                // The content runs once, for at most one selected item: a
                // streamed selection is taken as `xsl:for-each` takes it,
                // where the spec makes the content a higher-order operand
                // (a processor-specific extension, section 19.10).
                // Content that reads a streaming parameter again would
                // read it twice.
                if let Some(s) = select.filter(|s| !s.is_grounded() && !s.is_free())
                    && !content_any(&x.children, false, &|e| refers_to_streaming(e, cx))
                {
                    let body = self.body(x, &cx.focus(s.posture, s.ty));
                    let (p, sweep) = general(&[Operand::new(body, Absorption)], false);
                    let avts = general_ps(&self.avts(x, cx, &[]), false, UType::NONE);
                    if p == Posture::Roaming
                        || sweep == Sweep::FreeRanging
                        || (s.posture == Posture::Crawling && sweep == Sweep::Consuming)
                        || !avts.is_still()
                    {
                        return Ps::roaming(ty);
                    }
                    return Ps::new(Posture::Grounded, s.sweep.max(sweep), ty);
                }
                let mut ops = vec![Operand::new(s, Inspection)];
                let body = match select {
                    Some(s) => {
                        Operand::new(self.body(x, &cx.focus(s.posture, s.ty)), Absorption).higher()
                    }
                    None => Operand::new(self.body(x, cx), Absorption),
                };
                ops.push(body);
                ops.extend(self.avts(x, cx, &[]));
                general_ps(&ops, false, ty)
            }
            "copy-of" => {
                let s = top("select").unwrap_or_else(|| Ps::grounded(UType::NONE));
                general_ps(&[Operand::new(s, Absorption)], false, s.ty)
            }
            "evaluate" => {
                let mut ops: Vec<Operand> = [
                    ("xpath", Absorption),
                    ("context-item", Navigation),
                    ("with-params", Navigation),
                    ("namespace-context", Inspection),
                ]
                .into_iter()
                .filter_map(|(a, u)| self.expr_op(x, a, cx, u))
                .collect();
                ops.extend(self.avts(x, cx, &[]));
                ops.extend(self.with_params(x, cx, None));
                general_ps(&ops, false, UType::ANY)
            }
            "fallback" => Ps::grounded(UType::NONE),
            "for-each" => self.for_each(x, cx),
            "for-each-group" => self.for_each_group(x, cx, false),
            "fork" => {
                if let Some(g) = xsl_children(x, "for-each-group").next() {
                    return self.for_each_group(g, cx, true);
                }
                let branches: Vec<Ps> = xsl_children(x, "sequence")
                    .map(|s| self.xsl(s, &self.in_sequence(cx)))
                    .collect();
                if branches.iter().any(|b| b.is_free()) {
                    return Ps::roaming(UType::ANY);
                }
                let sweep = branches
                    .iter()
                    .map(|b| b.sweep)
                    .max()
                    .unwrap_or(Sweep::Motionless);
                let mut moving = branches.iter().filter(|b| !b.is_still());
                match (moving.next(), moving.next()) {
                    // One branch that returns streamed nodes, beside branches
                    // that read nothing, keeps them in order (an extension:
                    // the spec wants every branch grounded).
                    (Some(b), None) if !b.is_grounded() => Ps::new(b.posture, sweep, b.ty),
                    _ if branches.iter().all(|b| b.is_grounded()) => {
                        Ps::new(Posture::Grounded, sweep, UType::ANY)
                    }
                    _ => Ps::roaming(UType::ANY),
                }
            }
            "iterate" => self.iterate(x, cx),
            "next-iteration" => general_ps(&self.with_params(x, cx, None), false, UType::NONE),
            "map" => {
                let entries: Vec<&Instr> = x
                    .children
                    .iter()
                    .filter(|c| !matches!(c, Instr::Xsl(f) if f.name == "fallback"))
                    .collect();
                if entries
                    .iter()
                    .all(|c| matches!(c, Instr::Xsl(e) if e.name == "map-entry"))
                {
                    let mut sweep = Sweep::Motionless;
                    for c in entries {
                        let ps = self.instr(c, cx);
                        if ps.is_free() {
                            return Ps::roaming(UType::FUNCTION);
                        }
                        sweep = sweep.max(ps.sweep);
                    }
                    Ps::new(Posture::Grounded, sweep, UType::FUNCTION)
                } else {
                    self.body(x, cx).with_ty(UType::FUNCTION)
                }
            }
            "map-entry" => {
                let mut ops: Vec<Operand> =
                    self.expr_op(x, "key", cx, Absorption).into_iter().collect();
                ops.push(self.select_op(x, cx, Navigation));
                general_ps(&ops, false, UType::FUNCTION)
            }
            "merge" => {
                let ok = xsl_children(x, "merge-source").all(|m| {
                    let still =
                        |a: &str| expr_attr(m, a).is_none_or(|e| self.top(e, cx).is_still());
                    still("for-each-item")
                        && still("for-each-source")
                        && (m.attr("for-each-item").is_some()
                            || m.attr("for-each-source").is_some()
                            || still("select"))
                });
                if ok {
                    Ps::grounded(UType::ANY)
                } else {
                    Ps::roaming(UType::ANY)
                }
            }
            "number" => {
                let mut ops = Vec::new();
                match top("value") {
                    Some(v) => ops.push(Operand::new(v, Absorption)),
                    None => ops.push(Operand::new(
                        top("select").unwrap_or_else(|| Self::dot(cx)),
                        Navigation,
                    )),
                }
                ops.extend(self.avts(x, cx, &[]));
                general_ps(&ops, false, UType::TEXT)
            }
            "perform-sort" => {
                let s = self.select_or_content(x, cx, Navigation);
                let mut ops = vec![Operand::new(s, Navigation)];
                ops.extend(self.sorts(x, cx, s.posture, s.ty));
                general_ps(&ops, false, s.ty)
            }
            "source-document" => {
                let body_calls = |names: &[(&str, usize)]| self.content_calls(x, names);
                if (cx.in_group && body_calls(&[("current-group", 0)]))
                    || (cx.in_merge
                        && body_calls(&[("current-merge-group", 0), ("current-merge-group", 1)]))
                {
                    return Ps::roaming(UType::ANY);
                }
                let ops = self.avts(x, cx, &[]);
                general_ps(&ops, false, UType::ANY)
            }
            "text" => Ps::grounded(UType::TEXT),
            "try" => {
                let t = self.select_or_content(x, cx, Transmission);
                let mut ops = vec![Operand::new(t, Transmission)];
                let mut ty = t.ty;
                for c in xsl_children(x, "catch") {
                    let b = self.select_or_content(c, cx, Transmission);
                    ty = ty.union(b.ty);
                    ops.push(Operand::new(b, Transmission).choice());
                }
                general_ps(&ops, false, ty)
            }
            "variable" | "param" => {
                let t = type_attr(x, "as");
                let (sel, body) = match t {
                    Some(_) => (type_usage(t), type_usage(t)),
                    None => (Navigation, Absorption),
                };
                let op = match expr_attr(x, "select") {
                    Some(s) => Operand::new(self.top(s, cx), sel),
                    None => Operand::new(self.body(x, cx), body),
                };
                general_ps(&[op], false, UType::NONE)
            }
            "where-populated" => self.body(x, cx),
            // Other elements (of a later version of XSLT): their
            // expressions are absorbed and their content passed on.
            _ => {
                let mut ops = self.avts(x, cx, &[]);
                for a in &x.attrs {
                    if let Value::Expr(e) = &a.value {
                        ops.push(Operand::new(self.top(e, cx), Absorption));
                    }
                }
                ops.push(Operand::new(self.body(x, cx), Transmission));
                general_ps(&ops, false, UType::ANY)
            }
        }
    }

    /// Whether the content of `x` calls one of `names` outside a nested
    /// `xsl:for-each-group` or `xsl:merge`.
    fn content_calls(&self, x: &XslElement, names: &[(&str, usize)]) -> bool {
        content_any(&x.children, true, &|e| calls(e, names, false))
    }

    /// The mode `xsl:apply-templates` uses: `None` for `#current`.
    fn applied_mode(&self, x: &XslElement) -> Option<Name> {
        let default = || {
            x.settings.default_mode.as_ref().map_or_else(
                || (String::new(), "#unnamed".to_owned()),
                |n| (n.uri.clone(), n.local.clone()),
            )
        };
        match x.text("mode").map(str::trim) {
            None | Some("#default") => Some(default()),
            Some("#current") => None,
            Some("#unnamed") => Some((String::new(), "#unnamed".to_owned())),
            Some(m) => qname(x, m),
        }
    }

    fn apply_templates(&self, x: &XslElement, cx: &Ctx) -> Ps {
        use Usage::*;
        let select = match expr_attr(x, "select") {
            Some(s) => self.top(s, cx),
            None => self.axis_step(Axis::Child, &NodeTest::Kind(KindTest::AnyKind), &[], cx),
        };
        let mut ops = vec![Operand::new(select, Absorption)];
        ops.extend(self.with_params(x, cx, None));
        if select.is_grounded() {
            ops.extend(self.sorts(x, cx, Posture::Grounded, select.ty));
            return general_ps(&ops, false, UType::ANY);
        }
        if xsl_children(x, "sort").next().is_some() {
            return Ps::roaming(UType::ANY);
        }
        if let Some(m) = self.applied_mode(x)
            && !self.modes.contains(&m)
        {
            return Ps::roaming(UType::ANY);
        }
        if matches!(select.posture, Posture::Climbing | Posture::Crawling) {
            return Ps::roaming(UType::ANY);
        }
        general_ps(&ops, false, UType::ANY)
    }

    fn for_each(&self, x: &XslElement, cx: &Ctx) -> Ps {
        let Some(s) = expr_attr(x, "select") else {
            return Ps::grounded(UType::NONE);
        };
        let s = self.top(s, cx);
        if s.is_grounded() {
            let body = self.body(x, &cx.focus(Posture::Grounded, s.ty));
            let mut ops = vec![
                Operand::new(s, Usage::Inspection),
                Operand::new(body, Usage::Transmission).higher(),
            ];
            ops.extend(self.sorts(x, cx, Posture::Grounded, s.ty));
            return general_ps(&ops, false, body.ty);
        }
        if xsl_children(x, "sort").next().is_some() || s.is_free() {
            return Ps::roaming(UType::ANY);
        }
        let body = self.body(x, &cx.focus(s.posture, s.ty));
        if body.is_free() || (s.posture == Posture::Crawling && body.sweep == Sweep::Consuming) {
            return Ps::roaming(body.ty);
        }
        Ps::new(body.posture, s.sweep.max(body.sweep), body.ty)
    }

    fn for_each_group(&self, x: &XslElement, cx: &Ctx, in_fork: bool) -> Ps {
        use Usage::*;
        let Some(s) = expr_attr(x, "select") else {
            return Ps::grounded(UType::NONE);
        };
        let s = self.top(s, cx);
        let key = expr_attr(x, "group-by").or_else(|| expr_attr(x, "group-adjacent"));
        let patterns: Vec<&Expr> = ["group-starting-with", "group-ending-with"]
            .into_iter()
            .filter_map(|a| pattern_attr(x, a))
            .collect();
        let mut inner = cx.focus(s.posture, s.ty);
        // A grounded population is already read: its groups are too.
        inner.group = Some(if s.is_grounded() {
            Ps::grounded(s.ty)
        } else {
            s
        });
        inner.in_group = inner.in_group || !s.is_grounded();
        if s.is_grounded() {
            let mut ops = vec![Operand::new(s, Inspection)];
            ops.extend(self.avts(x, cx, &[]));
            if let Some(k) = key {
                let k = self.top(k, &cx.focus(Posture::Grounded, s.ty));
                ops.push(Operand::new(k, Absorption).higher());
            }
            ops.extend(self.sorts(x, cx, Posture::Grounded, s.ty));
            for p in &patterns {
                // Matching grounded nodes needs no streaming.
                let ps = if refers_to_streaming(p, cx) {
                    Ps::roaming(UType::BOOLEAN)
                } else {
                    Ps::grounded(UType::BOOLEAN)
                };
                ops.push(Operand::new(ps, Inspection).higher());
            }
            let body = self.body(x, &inner);
            ops.push(Operand::new(body, Transmission).higher());
            return general_ps(&ops, false, body.ty);
        }
        if s.is_free() {
            return Ps::roaming(UType::ANY);
        }
        if x.attr("group-by").is_some() && !in_fork {
            return Ps::roaming(UType::ANY);
        }
        if let Some(k) = key {
            let k = self.top(k, &cx.focus(s.posture, s.ty));
            if !k.is_motionless() || k.is_free() {
                return Ps::roaming(UType::ANY);
            }
        }
        if patterns.iter().any(|p| !self.pattern_motionless(p, cx)) {
            return Ps::roaming(UType::ANY);
        }
        if xsl_children(x, "sort").next().is_some() && !in_fork {
            return Ps::roaming(UType::ANY);
        }
        let body = self.body(x, &inner);
        if body.is_free() || (s.posture == Posture::Crawling && body.sweep == Sweep::Consuming) {
            return Ps::roaming(body.ty);
        }
        Ps::new(body.posture, s.sweep.max(body.sweep), body.ty)
    }

    fn iterate(&self, x: &XslElement, cx: &Ctx) -> Ps {
        use Usage::*;
        let Some(s) = expr_attr(x, "select") else {
            return Ps::grounded(UType::NONE);
        };
        let s = self.top(s, cx);
        let mut pcx = cx.clone();
        pcx.acc = AccPlace::Outside;
        let mut params = Vec::new();
        let mut vars = cx.vars.clone();
        for p in xsl_children(x, "param") {
            params.push(self.select_or_content(p, &pcx, Navigation));
            if let Some((uri, local)) = name_of(p) {
                let t = type_attr(p, "as");
                vars = vars.bind(
                    &uri,
                    &local,
                    Binding::Plain(t.map_or(UType::ANY, UType::of), t.cloned()),
                );
            }
        }
        let mut done_cx = cx.focus(Posture::Roaming, UType::NONE);
        done_cx.vars = vars.clone();
        let done: Vec<Ps> = xsl_children(x, "on-completion")
            .map(|c| self.select_or_content(c, &done_cx, Transmission))
            .collect();
        let mut inner = cx.focus(s.posture, s.ty);
        inner.vars = vars;
        if s.is_grounded() {
            let mut ops = vec![Operand::new(s, Inspection)];
            ops.extend(params.iter().map(|p| Operand::new(*p, Navigation)));
            let mut g = inner.clone();
            g.posture = Posture::Grounded;
            let body = self.body(x, &g);
            ops.push(Operand::new(body, Transmission));
            ops.extend(done.iter().map(|d| Operand::new(*d, Transmission)));
            return general_ps(&ops, false, body.ty);
        }
        if s.is_free() || params.iter().chain(&done).any(|p| !p.is_still()) {
            return Ps::roaming(UType::ANY);
        }
        let body = self.body(x, &inner);
        if body.is_free() || (s.posture == Posture::Crawling && body.sweep == Sweep::Consuming) {
            return Ps::roaming(body.ty);
        }
        Ps::new(body.posture, s.sweep.max(body.sweep), body.ty)
    }
}

/// Whether an expression in `instrs`, at any depth, satisfies `f`; not
/// looking into `xsl:for-each-group` and `xsl:merge` when `skip_groups`.
pub(super) fn content_any(instrs: &[Instr], skip_groups: bool, f: &dyn Fn(&Expr) -> bool) -> bool {
    let avt = |parts: &[AvtPart]| parts.iter().any(|p| matches!(p, AvtPart::Expr(e) if f(e)));
    instrs.iter().any(|i| match i {
        Instr::Xsl(x) => {
            if skip_groups && matches!(x.name, "for-each-group" | "merge") {
                return false;
            }
            x.attrs.iter().any(|a| match &a.value {
                Value::Expr(e) | Value::Pattern(e) => f(e),
                Value::Avt(parts) => avt(parts),
                _ => false,
            }) || content_any(&x.children, skip_groups, f)
        }
        Instr::Literal(l) => {
            l.attrs.iter().any(|(_, parts, _)| avt(parts))
                || content_any(&l.children, skip_groups, f)
        }
        Instr::Unknown(u) => content_any(&u.fallbacks, skip_groups, f),
        Instr::TextTemplate(parts, _) => avt(parts),
        Instr::Text(..) => false,
    })
}

/// The `xsl:apply-templates` element at `ptr` within `i`, if any.
fn find_by_ptr(i: &Instr, ptr: *const XslElement) -> Option<&XslElement> {
    match i {
        Instr::Xsl(x) if std::ptr::eq(x, ptr) => Some(x),
        Instr::Xsl(x) => x.children.iter().find_map(|c| find_by_ptr(c, ptr)),
        Instr::Literal(l) => l.children.iter().find_map(|c| find_by_ptr(c, ptr)),
        _ => None,
    }
}
