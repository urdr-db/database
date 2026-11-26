//! Stylesheet packages (section 3.5): `xsl:use-package`, `xsl:expose`,
//! `xsl:accept` and `xsl:override` (work package X-04).
//!
//! A used package is compiled on its own, then joined to the declarations
//! of the package that uses it ("linking"):
//!
//! - Each component of the used package gets a visibility in the using
//!   package, from `xsl:accept`, `xsl:override` or the default table.
//! - A component the using package cannot see (`hidden`) gets a name of
//!   its own, unique to this use of the package, and every reference to it
//!   inside the used package is renamed with it. It can then neither clash
//!   with the using package's components nor be reached from them, and two
//!   uses of one package stay apart. The unnamed mode is always hidden.
//!   Character maps and named output definitions are local to their
//!   package, so they are hidden too; a fixed `format` on the package's
//!   `xsl:result-document` is renamed with its output definition.
//! - An overridden component is renamed to a name only `xsl:original`
//!   reaches; references inside the used package keep the old name, so
//!   they now reach the overriding declaration.
//! - The used package's declarations come below the using package's in
//!   import precedence, so template rules declared in `xsl:override` win.
//!
//! The result is one stylesheet, which the template compiler reads like
//! any other.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use urdr_xq_syntax::ast::{Argument, Clause, Expr, ExprKind, Literal, Name, SequenceType};

use crate::compile::{
    Attribute, Declaration, Instr, LiteralElement, Settings, Stylesheet, Value, XslElement,
};
use crate::error::{Result, XsltError};
use crate::names::XSLT_NS;
use crate::tree::{Pos, XName};
use crate::xpath::{AvtPart, NameContext, for_each_operand, is_ncname, resolve_qname};

type QName = (String, String);

/// Finds the packages that `xsl:use-package` names.
pub trait PackageLoader {
    /// The versions of the package named `name` that can be loaded, as
    /// written in their `package-version` attributes (`"1"` when a package
    /// has none).
    fn versions(&self, name: &str) -> Vec<String>;

    /// Reads version `version` of the package named `name`: its base URI
    /// and its text.
    ///
    /// # Errors
    /// A message if the package cannot be read.
    fn load(&self, name: &str, version: &str) -> std::result::Result<(String, Vec<u8>), String>;
}

/// The kind of a component (section 3.5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    /// `xsl:function`.
    Function,
    /// A named `xsl:template`.
    Template,
    /// A global `xsl:variable` or `xsl:param`.
    Variable,
    /// `xsl:attribute-set`.
    AttributeSet,
    /// A named mode.
    Mode,
    /// `xsl:accumulator`.
    Accumulator,
    /// `xsl:key`.
    Key,
}

impl ComponentKind {
    fn of(element: &str) -> Option<Self> {
        Some(match element {
            "function" => Self::Function,
            "template" => Self::Template,
            "variable" | "param" => Self::Variable,
            "attribute-set" => Self::AttributeSet,
            "mode" => Self::Mode,
            "accumulator" => Self::Accumulator,
            "key" => Self::Key,
            _ => return None,
        })
    }

    /// The kinds an `xsl:expose` or `xsl:accept` `component` value selects.
    fn selected(value: &str) -> Vec<Self> {
        match value.trim() {
            "function" => vec![Self::Function],
            "template" => vec![Self::Template],
            "variable" => vec![Self::Variable],
            "attribute-set" => vec![Self::AttributeSet],
            "mode" => vec![Self::Mode],
            "accumulator" => vec![Self::Accumulator],
            _ => vec![
                Self::Function,
                Self::Template,
                Self::Variable,
                Self::AttributeSet,
                Self::Mode,
                Self::Accumulator,
            ],
        }
    }
}

/// The visibility of a component (section 3.5.3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// Usable and overridable from using packages.
    Public,
    /// Usable only inside its package.
    Private,
    /// Usable from using packages, not overridable.
    Final,
    /// Must be overridden before it can be invoked.
    Abstract,
    /// Not usable at all, not even inside the package.
    Hidden,
}

impl Visibility {
    fn parse(v: &str) -> Option<Self> {
        Some(match v.trim() {
            "public" => Self::Public,
            "private" => Self::Private,
            "final" => Self::Final,
            "abstract" => Self::Abstract,
            "hidden" => Self::Hidden,
            _ => return None,
        })
    }

    /// Whether a transformation may start at a component with this
    /// visibility.
    #[must_use]
    pub fn is_exposed(self) -> bool {
        matches!(self, Self::Public | Self::Final)
    }
}

/// The identity of a component: its kind, name and, for functions, arity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ComponentId {
    /// Its kind.
    pub kind: ComponentKind,
    /// Its expanded name.
    pub name: QName,
    /// The arity of a function; 0 for other kinds.
    pub arity: usize,
}

/// A component of a package with its visibility there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    /// What it is.
    pub id: ComponentId,
    /// Its visibility in the package.
    pub visibility: Visibility,
    /// Whether it is a global `xsl:param` (always public).
    pub is_param: bool,
}

// ---- versions (section 3.5.1) ----

#[derive(Debug, Clone, PartialEq, Eq)]
enum Portion {
    Int(u64),
    Name(String),
}

/// The portions of a version number, with trailing zero portions kept
/// (`normalize` false) or dropped.
fn version(v: &str, normalize: bool) -> Option<Vec<Portion>> {
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    let (num, name) = match v.split_once('-') {
        Some((a, b)) => (a, Some(b)),
        None => (v, None),
    };
    let mut out = Vec::new();
    for p in num.split('.') {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out.push(Portion::Int(p.parse().ok()?));
    }
    if normalize {
        while matches!(out.last(), Some(Portion::Int(0))) {
            out.pop();
        }
    }
    if let Some(n) = name {
        if !is_ncname(n) {
            return None;
        }
        out.push(Portion::Name(n.to_owned()));
    }
    Some(out)
}

fn compare(a: &[Portion], b: &[Portion]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        let o = match (x, y) {
            (Portion::Int(m), Portion::Int(n)) => m.cmp(n),
            (Portion::Name(m), Portion::Name(n)) => m.cmp(n),
            // A name comes before an integer.
            (Portion::Int(_), Portion::Name(_)) => Ordering::Greater,
            (Portion::Name(_), Portion::Int(_)) => Ordering::Less,
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    match a.len().cmp(&b.len()) {
        Ordering::Equal => Ordering::Equal,
        Ordering::Less => {
            if matches!(b[a.len()], Portion::Int(_)) {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
        Ordering::Greater => {
            if matches!(a[b.len()], Portion::Int(_)) {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        }
    }
}

/// A version being matched against a range: as written and normalized.
struct Candidate {
    raw: Vec<Portion>,
    norm: Vec<Portion>,
}

/// Whether `v` is at most some version that matches `x`, a version or a
/// version prefix (`1.3.*`).
fn up_to(x: &str, v: &Candidate) -> Option<bool> {
    if let Some(pre) = x.strip_suffix(".*") {
        let raw = version(pre, false)?;
        let norm = version(pre, true)?;
        return Some(v.raw.starts_with(&raw) || compare(&v.norm, &norm) != Ordering::Greater);
    }
    Some(compare(&v.norm, &version(x, true)?) != Ordering::Greater)
}

fn matches_one(range: &str, v: &Candidate) -> Option<bool> {
    let words: Vec<&str> = range.split_whitespace().collect();
    match words.as_slice() {
        ["to", x] => up_to(x, v),
        [from, "to", x] => {
            Some(compare(&v.norm, &version(from, true)?) != Ordering::Less && up_to(x, v)?)
        }
        [one] => {
            if let Some(pre) = one.strip_suffix(".*") {
                return Some(v.raw.starts_with(&version(pre, false)?));
            }
            if let Some(from) = one.strip_suffix('+') {
                return Some(compare(&v.norm, &version(from, true)?) != Ordering::Less);
            }
            Some(compare(&v.norm, &version(one, true)?) == Ordering::Equal)
        }
        _ => None,
    }
}

/// Whether version `v` is in `range` (a `PackageVersionRange`); `None` if
/// either is not well formed.
fn in_range(range: &str, v: &str) -> Option<bool> {
    let c = Candidate {
        raw: version(v, false)?,
        norm: version(v, true)?,
    };
    let range = range.trim();
    if range == "*" {
        return Some(true);
    }
    let mut any = false;
    for part in range.split(',') {
        any |= matches_one(part, &c)?;
    }
    Some(any)
}

/// Checks a `package-version` attribute of `xsl:package`.
pub(crate) fn valid_version(v: &str) -> bool {
    version(v, false).is_some()
}

/// Checks a `package-version` attribute of `xsl:use-package`.
pub(crate) fn valid_range(r: &str) -> bool {
    in_range(r, "1").is_some()
}

/// The highest version of package `name` in `range` that `loader` offers.
pub(crate) fn choose(loader: &dyn PackageLoader, name: &str, range: &str) -> Option<String> {
    let mut best: Option<(Vec<Portion>, String)> = None;
    for v in loader.versions(name) {
        if in_range(range, &v) != Some(true) {
            continue;
        }
        let Some(norm) = version(&v, true) else {
            continue;
        };
        if best
            .as_ref()
            .is_none_or(|(b, _)| compare(&norm, b) == Ordering::Greater)
        {
            best = Some((norm, v));
        }
    }
    best.map(|(_, v)| v)
}

// ---- components ----

fn err(code: &str, message: impl Into<String>) -> XsltError {
    XsltError::new(code, message)
}

fn eqname(n: &QName) -> String {
    format!("Q{{{}}}{}", n.0, n.1)
}

fn display(n: &QName) -> String {
    if n.0.is_empty() {
        n.1.clone()
    } else {
        eqname(n)
    }
}

fn qname(e: &XslElement, attr: &str) -> Option<QName> {
    let t = e.text(attr)?;
    resolve_qname(t, &e.settings.names, None)
        .ok()
        .map(|n| (n.uri, n.local))
}

fn xsl_children<'a>(e: &'a XslElement, local: &'a str) -> impl Iterator<Item = &'a XslElement> {
    e.children.iter().filter_map(move |c| match c {
        Instr::Xsl(x) if x.name == local => Some(x),
        _ => None,
    })
}

/// The component a top-level declaration declares, if any.
fn component_of(e: &XslElement) -> Option<ComponentId> {
    let kind = ComponentKind::of(e.name)?;
    let name = qname(e, "name")?;
    let arity = if kind == ComponentKind::Function {
        xsl_children(e, "param").count()
    } else {
        0
    };
    Some(ComponentId { kind, name, arity })
}

/// The mode names an element refers to in its `mode` attribute, and
/// `None` for the unnamed mode.
/// Whether `instrs` contain an `xsl:apply-imports`.
fn has_apply_imports(instrs: &[Instr]) -> bool {
    instrs.iter().any(|i| match i {
        Instr::Xsl(x) => x.name == "apply-imports" || has_apply_imports(&x.children),
        Instr::Literal(l) => has_apply_imports(&l.children),
        _ => false,
    })
}

fn mode_tokens(e: &XslElement) -> Vec<Option<QName>> {
    let mut out = Vec::new();
    let default = || {
        e.settings
            .default_mode
            .as_ref()
            .map(|n| (n.uri.clone(), n.local.clone()))
    };
    match e.text("mode") {
        None => {
            if e.name == "apply-templates" || (e.name == "template" && e.attr("match").is_some()) {
                out.push(default());
            }
        }
        Some(list) => {
            for t in list.split_whitespace() {
                match t {
                    "#all" | "#current" => {}
                    "#default" => out.push(default()),
                    "#unnamed" => out.push(None),
                    _ => {
                        if let Ok(n) = resolve_qname(t, &e.settings.names, None) {
                            out.push(Some((n.uri, n.local)));
                        }
                    }
                }
            }
        }
    }
    out
}

/// Every mode used or declared in `decls`, the unnamed mode as `None`.
fn modes_used(decls: &[Declaration]) -> Vec<Option<QName>> {
    let mut out: Vec<Option<QName>> = Vec::new();
    let mut add = |m: Option<QName>| {
        if !out.contains(&m) {
            out.push(m);
        }
    };
    fn walk(instrs: &[Instr], f: &mut dyn FnMut(&XslElement)) {
        for i in instrs {
            match i {
                Instr::Xsl(x) => {
                    f(x);
                    walk(&x.children, f);
                }
                Instr::Literal(l) => walk(&l.children, f),
                Instr::Unknown(u) => walk(&u.fallbacks, f),
                Instr::Text(..) | Instr::TextTemplate(..) => {}
            }
        }
    }
    for d in decls {
        let e = &d.element;
        if e.name == "mode" {
            add(qname(e, "name"));
        }
        for m in mode_tokens(e) {
            add(m);
        }
        walk(&e.children, &mut |x| {
            if x.name == "apply-templates" {
                for m in mode_tokens(x) {
                    add(m);
                }
            }
        });
    }
    out
}

/// One `xsl:expose` or `xsl:accept` rule.
struct Rule {
    kinds: Vec<ComponentKind>,
    tokens: Vec<Token>,
    visibility: Visibility,
    pos: Pos,
}

#[derive(Debug)]
enum Token {
    /// `*`
    All,
    /// `prefix:*` or `Q{uri}*`
    Namespace(String),
    /// `*:local`
    Local(String),
    /// A name, with an arity for functions (`f:name#2`).
    Name(QName, Option<usize>),
}

/// How well a rule matches a component: by an explicit name, by a
/// namespace or local wildcard, or by `*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Strength {
    All,
    Partial,
    Explicit,
}

impl Token {
    fn parse(t: &str, names: &NameContext) -> Result<Self> {
        if t == "*" {
            return Ok(Self::All);
        }
        if let Some(local) = t.strip_prefix("*:") {
            return Ok(Self::Local(local.to_owned()));
        }
        if let Some(rest) = t.strip_suffix(":*") {
            let uri = names
                .lookup(rest)
                .ok_or_else(|| err("XTSE0280", format!("the prefix {rest} is not declared")))?;
            return Ok(Self::Namespace(uri.to_owned()));
        }
        if let Some(rest) = t.strip_prefix("Q{").and_then(|r| r.strip_suffix("}*")) {
            return Ok(Self::Namespace(rest.to_owned()));
        }
        let (name, arity) = match t.rsplit_once('#') {
            Some((n, a)) if !n.ends_with('}') || n.starts_with("Q{") => {
                let a = a
                    .parse::<usize>()
                    .map_err(|_| err("XTSE0020", format!("'{t}' is not a valid name")))?;
                (n, Some(a))
            }
            _ => (t, None),
        };
        let n = resolve_qname(name, names, None)?;
        Ok(Self::Name((n.uri, n.local), arity))
    }

    fn matches(&self, id: &ComponentId) -> Option<Strength> {
        match self {
            Self::All => Some(Strength::All),
            Self::Namespace(uri) => (id.name.0 == *uri).then_some(Strength::Partial),
            Self::Local(local) => (id.name.1 == *local).then_some(Strength::Partial),
            // A function is named with its arity (erratum E36).
            Self::Name(n, arity) => (*n == id.name
                && match arity {
                    Some(a) => id.kind == ComponentKind::Function && *a == id.arity,
                    None => id.kind != ComponentKind::Function,
                })
            .then_some(Strength::Explicit),
        }
    }
}

/// Checks one token of the `names` attribute of `xsl:expose` or
/// `xsl:accept`.
pub(crate) fn check_token(t: &str, names: &NameContext) -> Result<()> {
    Token::parse(t, names)
        .map(|_| ())
        .map_err(|e| err("XTSE0020", e.message()))
}

fn rules(decls: &[&XslElement], star_code: &str) -> Result<Vec<Rule>> {
    let mut out = Vec::new();
    for e in decls {
        let component = e.text("component").unwrap_or("*");
        let tokens = e
            .text("names")
            .unwrap_or_default()
            .split_whitespace()
            .map(|t| Token::parse(t, &e.settings.names))
            .collect::<Result<Vec<_>>>()?;
        if component.trim() == "*" && tokens.iter().any(|t| matches!(t, Token::Name(..))) {
            return Err(err(
                star_code,
                format!(
                    "xsl:{} with component=\"*\" can name components only with wildcards",
                    e.name
                ),
            ));
        }
        let visibility = e
            .text("visibility")
            .and_then(Visibility::parse)
            .ok_or_else(|| err("XTSE0020", format!("xsl:{} needs a visibility", e.name)))?;
        out.push(Rule {
            kinds: ComponentKind::selected(component),
            tokens,
            visibility,
            pos: e.pos,
        });
    }
    Ok(out)
}

/// The last rule that matches `id` with each strength, with the matching
/// rule's visibility.
fn best(
    rules: &[Rule],
    id: &ComponentId,
    usable: &dyn Fn(Visibility) -> bool,
) -> [Option<(Visibility, Pos)>; 3] {
    let mut found = [None, None, None];
    for r in rules {
        if !r.kinds.contains(&id.kind) {
            continue;
        }
        let Some(s) = r.tokens.iter().filter_map(|t| t.matches(id)).max() else {
            continue;
        };
        if s != Strength::Explicit && !usable(r.visibility) {
            // A wildcard whose visibility does not fit does not match.
            continue;
        }
        found[s as usize] = Some((r.visibility, r.pos));
    }
    found
}

/// Checks that each name token in `rules` names some component.
fn every_name_matches(rules: &[Rule], comps: &[Component], code: &str, what: &str) -> Result<()> {
    for r in rules {
        for t in &r.tokens {
            if let Token::Name(n, _) = t {
                let hit = comps.iter().any(|c| {
                    !c.is_param
                        && c.visibility != Visibility::Hidden
                        && r.kinds.contains(&c.id.kind)
                        && t.matches(&c.id).is_some()
                });
                if !hit {
                    return Err(err(
                        code,
                        format!("{} names {what} that does not exist", display(n)),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Whether a declared visibility allows an explicitly exposed one
/// (section 3.5.3.1, table "Relationship of Exposed Visibility to
/// Potential Visibility").
fn expose_allowed(exposed: Visibility, declared: Visibility) -> bool {
    use Visibility::{Abstract, Final, Private, Public};
    matches!(
        (exposed, declared),
        (Public, Public)
            | (Private, Public | Private | Final)
            | (Final, Public | Final)
            | (Abstract, Abstract)
    )
}

/// The visibility in the using package given by `xsl:accept` (section
/// 3.5.3.2, "Relationship of the Visibility given in xsl:accept to
/// Visibility in the Used Package"); `None` where not permitted.
fn accept_visibility(accepted: Visibility, used: Visibility) -> Option<Visibility> {
    use Visibility::{Abstract, Final, Hidden, Private, Public};
    match (accepted, used) {
        (Public, Public) => Some(Public),
        (Private, Public | Final) => Some(Private),
        (Final, Public | Final) => Some(Final),
        (Abstract, Abstract) => Some(Abstract),
        (Hidden, Public | Final | Abstract) => Some(Hidden),
        _ => None,
    }
}

/// The default visibility in the using package of a component with
/// visibility `used` in the used package.
fn default_visibility(used: Visibility) -> Visibility {
    match used {
        Visibility::Public | Visibility::Final => Visibility::Private,
        _ => Visibility::Hidden,
    }
}

/// The package's `xsl:expose` rules; for a stylesheet that is not a
/// package, the rules that expose every named template and mode
/// (section 3.5).
fn expose_rules(s: &Stylesheet, decls: &[Declaration]) -> Result<Vec<Rule>> {
    let expose: Vec<&XslElement> = decls
        .iter()
        .map(|d| &d.element)
        .filter(|e| e.name == "expose")
        .collect();
    Ok(if s.is_package {
        rules(&expose, "XTSE3022")?
    } else {
        vec![
            Rule {
                kinds: vec![ComponentKind::Mode],
                tokens: vec![Token::All],
                visibility: Visibility::Public,
                pos: Pos::default(),
            },
            Rule {
                kinds: vec![ComponentKind::Template],
                tokens: vec![Token::All],
                visibility: Visibility::Public,
                pos: Pos::default(),
            },
        ]
    })
}

/// The visibility of a component declared in `xsl:override`: as for any
/// component of the package, an `xsl:expose` that names it, then its own
/// `visibility` attribute, then an `xsl:expose` with a wildcard, then
/// private (section 3.5.3.1; a parameter is always public).
fn overriding_visibility(
    s: &Stylesheet,
    own: &[Declaration],
    id: &ComponentId,
    declared: Option<Visibility>,
) -> Result<Visibility> {
    let rules = expose_rules(s, own)?;
    let [all, partial, explicit] = best(&rules, id, &|_| true);
    Ok(explicit
        .map(|(v, _)| v)
        .or(declared)
        .or(partial.map(|(v, _)| v))
        .or(all.map(|(v, _)| v))
        .unwrap_or(Visibility::Private))
}

/// The components a package declares itself, with the visibility that
/// its `xsl:expose` declarations and `visibility` attributes give them.
/// A stylesheet that is not a package exposes every named template and
/// mode (section 3.5).
fn own_components(s: &Stylesheet, decls: &[Declaration]) -> Result<Vec<Component>> {
    let rule_modes: Vec<Option<QName>> = decls
        .iter()
        .filter(|d| d.element.name == "template" && d.element.attr("match").is_some())
        .flat_map(|d| mode_tokens(&d.element))
        .collect();
    let mut comps: Vec<(Component, Option<Visibility>, bool)> = Vec::new();
    for d in decls {
        let e = &d.element;
        let Some(id) = component_of(e) else {
            continue;
        };
        let declared = e.text("visibility").and_then(Visibility::parse);
        let is_param = e.name == "param";
        match comps.iter_mut().find(|(c, _, _)| c.id == id) {
            // A later declaration has higher precedence.
            Some(c) => {
                c.1 = declared.or(c.1);
                c.0.is_param = is_param;
            }
            None => comps.push((
                Component {
                    id,
                    visibility: Visibility::Private,
                    is_param,
                },
                declared,
                true,
            )),
        }
    }
    // Modes used without an xsl:mode declaration.
    for m in modes_used(decls).into_iter().flatten() {
        let id = ComponentId {
            kind: ComponentKind::Mode,
            name: m,
            arity: 0,
        };
        if !comps.iter().any(|(c, _, _)| c.id == id) {
            comps.push((
                Component {
                    id,
                    visibility: Visibility::Private,
                    is_param: false,
                },
                None,
                false,
            ));
        }
    }
    let rules = expose_rules(s, decls)?;
    let plain: Vec<Component> = comps.iter().map(|(c, _, _)| c.clone()).collect();
    let mut out = Vec::new();
    for (mut c, declared, explicit_mode) in comps {
        c.visibility = if c.is_param {
            Visibility::Public
        } else if matches!(c.id.kind, ComponentKind::Key | ComponentKind::Accumulator) {
            Visibility::Private
        } else {
            let [all, partial, explicit] = best(&rules, &c.id, &|_| true);
            if let (Some((e, _)), Some(d)) = (explicit, declared) {
                if !expose_allowed(e, d) {
                    return Err(err(
                        "XTSE3010",
                        format!(
                            "xsl:expose cannot make {} {e:?} when it is declared {d:?}",
                            display(&c.id.name)
                        ),
                    ));
                }
            }
            let v = explicit
                .map(|(v, _)| v)
                .or(declared)
                .or(partial.map(|(v, _)| v))
                .or(all.map(|(v, _)| v));
            let v = match v {
                Some(v) => v,
                // A mode used without a declaration may start a
                // transformation unless an xsl:expose says otherwise. In
                // a package that holds only for a mode template rules
                // name (bug 29827); one only xsl:apply-templates names is
                // private.
                None if c.id.kind == ComponentKind::Mode
                    && !explicit_mode
                    && (!s.is_package || rule_modes.contains(&Some(c.id.name.clone()))) =>
                {
                    Visibility::Public
                }
                None => Visibility::Private,
            };
            if v == Visibility::Abstract && declared != Some(Visibility::Abstract) {
                return Err(err(
                    "XTSE3025",
                    format!("xsl:expose cannot make {} abstract", display(&c.id.name)),
                ));
            }
            if v == Visibility::Hidden {
                return Err(err("XTSE0020", "xsl:expose cannot make a component hidden"));
            }
            v
        };
        out.push(c);
    }
    every_name_matches(&rules, &plain, "XTSE3020", "no component of the package")?;
    Ok(out)
}

// ---- renaming ----

/// New names for the components of a used package.
#[derive(Default)]
struct Renames {
    vars: HashMap<QName, QName>,
    functions: HashMap<(QName, usize), QName>,
    templates: HashMap<QName, QName>,
    attribute_sets: HashMap<QName, QName>,
    /// `None` is the unnamed mode.
    modes: HashMap<Option<QName>, QName>,
    keys: HashMap<QName, QName>,
    accumulators: HashMap<QName, QName>,
    /// Character maps, which are local to their package too.
    character_maps: HashMap<QName, QName>,
    /// Named output definitions, local to their package as well.
    outputs: HashMap<QName, QName>,
    /// Named decimal formats, which are local to their package (section
    /// 3.5.5): a `format-number` call in the package finds only these. As
    /// with keys, a name computed at run time does not reach them.
    decimal_formats: HashMap<QName, QName>,
    /// The name the package's unnamed decimal format gets
    /// ([`unnamed_format`]); `None` leaves `format-number` calls alone.
    unnamed_format: Option<QName>,
    /// The use of the package whose elements are renamed, which they are
    /// marked with ([`Settings::package`]); 0 marks nothing.
    package: u32,
}

/// The name of the unnamed decimal format of the package used by use
/// number `n` ([`crate::compile::Declaration::package`]): what its
/// `format-number` calls without a format name refer to. The package may
/// declare no unnamed format, and the format then has the default
/// properties.
pub(crate) fn unnamed_format(n: u32) -> QName {
    (format!("urn:urdr:package:{n}:"), "unnamed-format".into())
}

impl Renames {
    fn add(&mut self, id: &ComponentId, to: QName) {
        let n = id.name.clone();
        match id.kind {
            ComponentKind::Variable => {
                self.vars.insert(n, to);
            }
            ComponentKind::Function => {
                self.functions.insert((n, id.arity), to);
            }
            ComponentKind::Template => {
                self.templates.insert(n, to);
            }
            ComponentKind::AttributeSet => {
                self.attribute_sets.insert(n, to);
            }
            ComponentKind::Mode => {
                self.modes.insert(Some(n), to);
            }
            ComponentKind::Accumulator => {
                self.accumulators.insert(n, to);
            }
            ComponentKind::Key => {
                self.keys.insert(n, to);
            }
        }
    }
}

/// Applies [`Renames`] to declarations: their names and the references
/// to them. Variable references are renamed only where no local variable
/// of the same name is in scope.
/// A function of a used package for `function-lookup`: its name and
/// arity, and the name it is reached by when that is another.
type Lookup = ((QName, usize), Option<QName>);

struct Renamer<'r> {
    r: &'r Renames,
    settings: HashMap<*const Settings, Arc<Settings>>,
    /// For `function-lookup` in a used package: the package's functions
    /// by name and arity, with the hidden name of a private one. `None`
    /// outside a used package.
    lookups: Option<Vec<Lookup>>,
}

impl Renamer<'_> {
    fn settings(&mut self, s: &mut Arc<Settings>) {
        // An element of a package this one uses keeps that package's mark.
        let mark = self.r.package != 0 && s.package == 0;
        if self.r.modes.is_empty() && !mark {
            return;
        }
        let key = Arc::as_ptr(s);
        if let Some(n) = self.settings.get(&key) {
            *s = Arc::clone(n);
            return;
        }
        let current = s
            .default_mode
            .as_ref()
            .map(|n| (n.uri.clone(), n.local.clone()));
        let to = self.r.modes.get(&current);
        let new = if to.is_some() || mark {
            let mut n = (**s).clone();
            if let Some(to) = to {
                n.default_mode = Some(XName {
                    uri: to.0.clone(),
                    local: to.1.clone(),
                    prefix: None,
                });
            }
            if mark {
                n.package = self.r.package;
            }
            Arc::new(n)
        } else {
            Arc::clone(s)
        };
        self.settings.insert(key, Arc::clone(&new));
        *s = new;
    }

    /// A fixed `format` of `xsl:result-document` that names an output
    /// definition of the used package. A computed one is left as it is.
    fn rename_format(&self, e: &mut XslElement) {
        let fixed = match e.attr("format").map(|a| &a.value) {
            Some(Value::Text(t)) => t.clone(),
            Some(Value::Avt(parts)) => {
                let mut t = String::new();
                for p in parts {
                    match p {
                        AvtPart::Text(s) => t.push_str(s),
                        AvtPart::Expr(_) => return,
                    }
                }
                t
            }
            _ => return,
        };
        let Ok(n) = resolve_qname(fixed.trim(), &e.settings.names, None) else {
            return;
        };
        if let Some(to) = self.r.outputs.get(&(n.uri, n.local)) {
            set_text(e, "format", eqname(to));
        }
    }

    fn rename_attr(e: &mut XslElement, attr: &str, map: &HashMap<QName, QName>) {
        let Some(n) = qname(e, attr) else {
            return;
        };
        if let Some(to) = map.get(&n) {
            set_text(e, attr, eqname(to));
        }
    }

    fn rename_list(
        &self,
        value: &str,
        names: &NameContext,
        map: &HashMap<QName, QName>,
    ) -> Option<String> {
        let mut changed = false;
        let out: Vec<String> = value
            .split_whitespace()
            .map(|t| {
                if let Ok(n) = resolve_qname(t, names, None) {
                    if let Some(to) = map.get(&(n.uri, n.local)) {
                        changed = true;
                        return eqname(to);
                    }
                }
                t.to_owned()
            })
            .collect();
        changed.then(|| out.join(" "))
    }

    fn modes_attr(&self, e: &mut XslElement) {
        let Some(list) = e.text("mode").map(str::to_owned) else {
            return;
        };
        let mut changed = false;
        let out: Vec<String> = list
            .split_whitespace()
            .map(|t| {
                let key = match t {
                    "#unnamed" => Some(None),
                    _ if t.starts_with('#') => None,
                    _ => resolve_qname(t, &e.settings.names, None)
                        .ok()
                        .map(|n| Some((n.uri, n.local))),
                };
                if let Some(to) = key.and_then(|k| self.r.modes.get(&k)) {
                    changed = true;
                    return eqname(to);
                }
                t.to_owned()
            })
            .collect();
        if changed {
            set_text(e, "mode", out.join(" "));
        }
    }

    /// Renames a declaration (`top`) or an instruction inside one, with
    /// `scope` the local variables in scope.
    fn element(&mut self, e: &mut XslElement, scope: &mut Vec<QName>, top: bool) {
        self.settings(&mut e.settings);
        if top {
            match e.name {
                "variable" | "param" => Self::rename_attr(e, "name", &self.r.vars),
                "template" => Self::rename_attr(e, "name", &self.r.templates),
                "attribute-set" => Self::rename_attr(e, "name", &self.r.attribute_sets),
                "key" => Self::rename_attr(e, "name", &self.r.keys),
                "accumulator" => Self::rename_attr(e, "name", &self.r.accumulators),
                "character-map" => Self::rename_attr(e, "name", &self.r.character_maps),
                "output" => Self::rename_attr(e, "name", &self.r.outputs),
                "decimal-format" => match (&self.r.unnamed_format, e.attr("name")) {
                    (Some(unnamed), None) => set_text(e, "name", eqname(unnamed)),
                    _ => Self::rename_attr(e, "name", &self.r.decimal_formats),
                },
                "function" => {
                    let arity = xsl_children(e, "param").count();
                    if let Some(n) = qname(e, "name") {
                        if let Some(to) = self.r.functions.get(&(n, arity)) {
                            set_text(e, "name", eqname(to));
                        }
                    }
                }
                "mode" => match qname(e, "name") {
                    Some(n) => {
                        if let Some(to) = self.r.modes.get(&Some(n)) {
                            set_text(e, "name", eqname(to));
                        }
                    }
                    None => {
                        if let Some(to) = self.r.modes.get(&None) {
                            set_text(e, "name", eqname(to));
                        }
                    }
                },
                _ => {}
            }
        }
        match e.name {
            "template" | "apply-templates" => self.modes_attr(e),
            "call-template" => Self::rename_attr(e, "name", &self.r.templates),
            "result-document" => self.rename_format(e),
            _ => {}
        }
        for (attr, map) in [
            ("use-attribute-sets", &self.r.attribute_sets),
            ("use-accumulators", &self.r.accumulators),
            ("use-character-maps", &self.r.character_maps),
        ] {
            if let Some(v) = e.text(attr).map(str::to_owned) {
                if let Some(new) = self.rename_list(&v, &e.settings.names, map) {
                    set_text(e, attr, new);
                }
            }
        }
        let names = e.settings.names.clone();
        let mark = scope.len();
        if e.name == "accumulator-rule" {
            scope.push((String::new(), "value".into()));
        }
        for a in &mut e.attrs {
            match &mut a.value {
                Value::Expr(x) | Value::Pattern(x) => self.expr(x, scope, &names),
                Value::Avt(parts) => self.avt(parts, scope, &names),
                _ => {}
            }
        }
        self.instrs(&mut e.children, scope);
        scope.truncate(mark);
    }

    fn instrs(&mut self, instrs: &mut [Instr], scope: &mut Vec<QName>) {
        let mark = scope.len();
        for i in instrs {
            match i {
                Instr::Xsl(x) => {
                    self.element(x, scope, false);
                    if matches!(x.name, "variable" | "param") {
                        if let Some(n) = qname(x, "name") {
                            scope.push(n);
                        }
                    }
                }
                Instr::Literal(l) => self.literal(l, scope),
                Instr::Unknown(u) => self.instrs(&mut u.fallbacks, scope),
                Instr::TextTemplate(parts, _) => {
                    // Text value templates use the names of the enclosing
                    // element, which the caller resolved already.
                    let names = NameContext::default();
                    self.avt(parts, scope, &names);
                }
                Instr::Text(..) => {}
            }
        }
        scope.truncate(mark);
    }

    fn literal(&mut self, l: &mut LiteralElement, scope: &mut Vec<QName>) {
        self.settings(&mut l.settings);
        let names = l.settings.names.clone();
        for (_, parts, _) in &mut l.attrs {
            self.avt(parts, scope, &names);
        }
        for (k, v) in &mut l.xsl_attrs {
            if k == "use-attribute-sets" {
                if let Some(new) = self.rename_list(v, &names, &self.r.attribute_sets) {
                    *v = new;
                }
            }
        }
        self.instrs(&mut l.children, scope);
    }

    fn avt(&mut self, parts: &mut [AvtPart], scope: &mut Vec<QName>, names: &NameContext) {
        for p in parts {
            if let AvtPart::Expr(x) = p {
                self.expr(x, scope, names);
            }
        }
    }

    fn rename_name(n: &mut Name, to: &QName) {
        n.prefix = None;
        n.uri = Some(to.0.clone());
        n.local.clone_from(&to.1);
    }

    fn expr(&self, e: &mut Expr, scope: &mut Vec<QName>, names: &NameContext) {
        if let Some(x) = self.function_lookup(e, scope, names) {
            *e = x;
            return;
        }
        match &mut e.kind {
            ExprKind::VarRef(n) => {
                let q = (n.uri.clone().unwrap_or_default(), n.local.clone());
                if !scope.contains(&q) {
                    if let Some(to) = self.r.vars.get(&q) {
                        Self::rename_name(n, to);
                    }
                }
            }
            ExprKind::FunctionCall { name, args } => {
                for a in args.iter_mut() {
                    if let Argument::Expr(x) = a {
                        self.expr(x, scope, names);
                    }
                }
                if let Some(uri) = &name.uri {
                    let key = ((uri.clone(), name.local.clone()), args.len());
                    if let Some(to) = self.r.functions.get(&key) {
                        Self::rename_name(name, to);
                        return;
                    }
                }
                let is_fn = name.prefix.is_none() && name.uri.is_none()
                    || name.uri.as_deref() == Some(crate::names::FN_NS);
                if is_fn && name.local == "format-number" {
                    self.format_number(args, names);
                    return;
                }
                let map = match name.local.as_str() {
                    "key" if is_fn => &self.r.keys,
                    "accumulator-before" | "accumulator-after" if is_fn => &self.r.accumulators,
                    _ => return,
                };
                if let Some(Argument::Expr(Expr {
                    kind: ExprKind::Literal(Literal::String(s)),
                    ..
                })) = args.first_mut()
                {
                    if let Ok(n) = resolve_qname(s, names, None) {
                        if let Some(to) = map.get(&(n.uri, n.local)) {
                            *s = eqname(to);
                        }
                    }
                }
            }
            ExprKind::NamedFunctionRef { name, arity } => {
                if let (Some(uri), Ok(a)) = (&name.uri, arity.parse::<usize>()) {
                    if let Some(to) = self
                        .r
                        .functions
                        .get(&((uri.clone(), name.local.clone()), a))
                    {
                        Self::rename_name(name, to);
                    }
                }
            }
            ExprKind::Flwor { clauses, ret } => {
                let mark = scope.len();
                for c in clauses {
                    match c {
                        Clause::For(bs) => {
                            for b in bs {
                                self.expr(&mut b.expr, scope, names);
                                scope.push(var_name(&b.var));
                                if let Some(p) = &b.position {
                                    scope.push(var_name(p));
                                }
                            }
                        }
                        Clause::Let(bs) => {
                            for b in bs {
                                self.expr(&mut b.expr, scope, names);
                                scope.push(var_name(&b.var));
                            }
                        }
                        Clause::Window(w) => {
                            self.expr(&mut w.expr, scope, names);
                            scope.push(var_name(&w.var));
                            let mut conds = vec![&mut w.start];
                            if let Some((_, end)) = &mut w.end {
                                conds.push(end);
                            }
                            for c in conds {
                                for v in [&c.current, &c.position, &c.previous, &c.next]
                                    .into_iter()
                                    .flatten()
                                {
                                    scope.push(var_name(v));
                                }
                                self.expr(&mut c.when, scope, names);
                            }
                        }
                        Clause::Where(x) => self.expr(x, scope, names),
                        Clause::GroupBy(specs) => {
                            for s in specs {
                                if let Some(x) = &mut s.expr {
                                    self.expr(x, scope, names);
                                }
                                scope.push(var_name(&s.var));
                            }
                        }
                        Clause::OrderBy { specs, .. } => {
                            for s in specs {
                                self.expr(&mut s.expr, scope, names);
                            }
                        }
                        Clause::Count(v) => scope.push(var_name(v)),
                        Clause::ForScore { binding: b, score } => {
                            self.expr(&mut b.expr, scope, names);
                            scope.push(var_name(&b.var));
                            if let Some(p) = &b.position {
                                scope.push(var_name(p));
                            }
                            scope.push(var_name(score));
                        }
                        Clause::LetScore { score, expr } => {
                            self.expr(expr, scope, names);
                            scope.push(var_name(score));
                        }
                    }
                }
                self.expr(ret, scope, names);
                scope.truncate(mark);
            }
            ExprKind::Quantified {
                bindings,
                satisfies,
                ..
            } => {
                let mark = scope.len();
                for (n, _, x) in bindings {
                    self.expr(x, scope, names);
                    scope.push(var_name(n));
                }
                self.expr(satisfies, scope, names);
                scope.truncate(mark);
            }
            ExprKind::InlineFunction { params, body, .. } => {
                let mark = scope.len();
                scope.extend(params.iter().map(|p| var_name(&p.name)));
                if let Some(b) = body {
                    self.expr(b, scope, names);
                }
                scope.truncate(mark);
            }
            ExprKind::Typeswitch {
                operand,
                cases,
                default_var,
                default,
            } => {
                self.expr(operand, scope, names);
                for c in cases {
                    let mark = scope.len();
                    if let Some(v) = &c.var {
                        scope.push(var_name(v));
                    }
                    self.expr(&mut c.ret, scope, names);
                    scope.truncate(mark);
                }
                let mark = scope.len();
                if let Some(v) = default_var {
                    scope.push(var_name(v));
                }
                self.expr(default, scope, names);
                scope.truncate(mark);
            }
            _ => for_each_operand(e, &mut |x| self.expr(x, scope, names)),
        }
    }
}

impl Renamer<'_> {
    /// A `format-number` call in a used package names the package's own
    /// decimal format: its unnamed one where the call names none.
    fn format_number(&self, args: &mut Vec<Argument>, names: &NameContext) {
        let Some(unnamed) = &self.r.unnamed_format else {
            return;
        };
        if args.len() == 2 {
            args.push(Argument::Expr(Expr {
                kind: ExprKind::Literal(Literal::String(eqname(unnamed))),
                span: urdr_xq_syntax::Span::default(),
            }));
        } else if let Some(Argument::Expr(Expr {
            kind: ExprKind::Literal(Literal::String(s)),
            ..
        })) = args.get_mut(2)
            && let Ok(n) = resolve_qname(s.trim(), names, None)
            && let Some(to) = self.r.decimal_formats.get(&(n.uri, n.local))
        {
            *s = eqname(to);
        }
    }

    /// `function-lookup($name, $arity)` in a used package, as a lookup
    /// among the package's own functions (section 5.4.3): a private one by
    /// its hidden name, a built-in function as usual, and nothing for a
    /// function of another package.
    fn function_lookup(
        &self,
        e: &Expr,
        scope: &mut Vec<QName>,
        names: &NameContext,
    ) -> Option<Expr> {
        let lookups = self.lookups.as_ref()?;
        let ExprKind::FunctionCall { name, args } = &e.kind else {
            return None;
        };
        let is_fn = name.prefix.is_none() && name.uri.is_none()
            || name.uri.as_deref() == Some(crate::names::FN_NS);
        if !is_fn || name.local != "function-lookup" {
            return None;
        }
        let [Argument::Expr(n), Argument::Expr(a)] = args.as_slice() else {
            return None;
        };
        let (mut n, mut a) = (n.clone(), a.clone());
        self.expr(&mut n, scope, names);
        self.expr(&mut a, scope, names);
        let gns = crate::generate::GEN_NS;
        let g = |v: &str| format!("$Q{{{gns}}}{v}");
        let fn_ns = crate::names::FN_NS;
        let quote = |t: &str| format!("'{}'", t.replace('\'', "''"));
        let key =
            |uri: &str, local: &str, arity: usize| quote(&format!("Q{{{uri}}}{local}#{arity}"));
        let cases: String = lookups
            .iter()
            .filter_map(|(((uri, local), arity), hidden)| {
                let (hu, hl) = hidden.as_ref()?;
                Some(format!(
                    "case {} return Q{{{hu}}}{hl}#{arity} ",
                    key(uri, local, *arity)
                ))
            })
            .collect();
        let kept = lookups
            .iter()
            .filter(|(_, hidden)| hidden.is_none())
            .map(|(((uri, local), arity), _)| key(uri, local, *arity))
            .collect::<Vec<_>>()
            .join(", ");
        let builtin = [
            fn_ns,
            "http://www.w3.org/2005/xpath-functions/math",
            "http://www.w3.org/2005/xpath-functions/map",
            "http://www.w3.org/2005/xpath-functions/array",
            crate::names::XS_NS,
            XSLT_NS,
            crate::generate::EXSLT_COMMON_NS,
        ]
        .iter()
        .map(|u| quote(u))
        .collect::<Vec<_>>()
        .join(", ");
        // One call of the engine's `function-lookup`, for a name of the
        // package that keeps it, a built-in function, or an argument that
        // is not a QName (which it rejects).
        let text = format!(
            "let {n} := $Q{{{gns}}}_name, {a} := $Q{{{gns}}}_arity, \
                 {ns} := if ({n} instance of Q{{{xs}}}QName) then namespace-uri-from-QName({n}) else (), \
                 {k} := if (exists({ns})) then 'Q{{' || {ns} || '}}' || local-name-from-QName({n}) || '#' || {a} else '' \
             return switch ({k}) {cases}default return \
               if ({k} eq '' or {k} = ({kept}) or {ns} = ({builtin})) \
               then Q{{{fn_ns}}}function-lookup({n}, {a}) else ()",
            n = g("n"),
            a = g("a"),
            ns = g("ns"),
            k = g("k"),
            xs = crate::names::XS_NS,
        );
        crate::generate::parse_template(&text, vec![("_name", n), ("_arity", a)]).ok()
    }
}

fn var_name(n: &Name) -> QName {
    (n.uri.clone().unwrap_or_default(), n.local.clone())
}

fn set_text(e: &mut XslElement, attr: &str, value: String) {
    match e.attrs.iter_mut().find(|a| a.name == attr) {
        Some(a) => a.value = Value::Text(value),
        None => {
            let name = match attr {
                "name" => "name",
                "mode" => "mode",
                _ => return,
            };
            e.attrs.push(Attribute {
                name,
                value: Value::Text(value),
                pos: e.pos,
            });
        }
    }
}

// ---- signatures (section 3.5.3.3) ----

/// A sequence type written without spans or prefixes, to compare two
/// declared types.
pub(crate) fn type_text(t: Option<&SequenceType>) -> String {
    let Some(t) = t else {
        return "item()*".into();
    };
    let raw = format!("{t:?}");
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw.as_str();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("span: ") {
            rest = r.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
            continue;
        }
        if let Some(r) = rest.strip_prefix("prefix: ") {
            rest = r.split_once(", ").map_or("", |(_, r)| r);
            continue;
        }
        let mut chars = rest.chars();
        if let Some(c) = chars.next() {
            out.push(c);
        }
        rest = chars.as_str();
    }
    out
}

fn as_type(e: &XslElement) -> Option<&SequenceType> {
    match e.attr("as").map(|a| &a.value) {
        Some(Value::Type(t)) => Some(t),
        _ => None,
    }
}

/// Two type names an overriding component and the component it overrides
/// declare in the same place. The types are identical when each is a
/// subtype of the other (section 3.5.3.3), which two union types of the
/// same member types are, whatever their names. The schema is built
/// after the packages are joined, so the pair waits until then
/// ([`check_same_types`]).
#[derive(Debug, Clone)]
pub(crate) struct SameTypes {
    /// Namespace URI and local part of each name.
    names: [(String, String); 2],
    /// The overriding declaration.
    pos: Pos,
    /// The component, for the message.
    component: String,
}

/// Checks the type pairs that waited for the schema.
///
/// # Errors
/// `XTSE3070` for a pair that is not two unions of the same member types.
pub(crate) fn check_same_types(s: &Stylesheet) -> Result<()> {
    for t in &s.same_types {
        let members = |n: &(String, String)| {
            s.schema
                .as_ref()
                .and_then(|schema| schema.union_members(&n.0, &n.1))
        };
        let same = matches!(
            (members(&t.names[0]), members(&t.names[1])),
            (Some(a), Some(b)) if a == b
        );
        if !same {
            return Err(err(
                "XTSE3070",
                format!(
                    "the overriding {} does not have the signature of the one it overrides",
                    t.component
                ),
            )
            .at(Some(s.sources.location(t.pos))));
        }
    }
    Ok(())
}

/// The name of the atomic or union type `e` declares with `as`, and its
/// occurrence indicator, when the type is a name outside the XML Schema
/// namespace.
fn named_type(e: &XslElement) -> Option<((String, String), String)> {
    let Some(SequenceType::Item(urdr_xq_syntax::ast::ItemType::Atomic(n), occurrence)) = as_type(e)
    else {
        return None;
    };
    let names = &e.settings.names;
    let uri = match (&n.uri, &n.prefix) {
        (Some(u), _) => u.clone(),
        (None, Some(p)) => {
            resolve_qname(&format!("{p}:{}", n.local), names, None)
                .ok()?
                .uri
        }
        (None, None) => names.default_element_namespace.clone(),
    };
    (uri != crate::schema::XS).then(|| ((uri, n.local.clone()), format!("{occurrence:?}")))
}

/// Whether `a` (overriding) and `b` declare the same type. Two different
/// type names that may be unions of the same members count as the same
/// and are left in `pending`.
fn same_type(a: &XslElement, b: &XslElement, pending: &mut Vec<[(String, String); 2]>) -> bool {
    let ta = type_text(as_type(a));
    let tb = type_text(as_type(b));
    if ta == tb
        || [&ta, &tb]
            .iter()
            .all(|t| *t == "item()*" || t.starts_with("Item(Item, ZeroOrMore"))
    {
        return true;
    }
    match (named_type(a), named_type(b)) {
        (Some((na, oa)), Some((nb, ob))) if oa == ob => {
            pending.push([na, nb]);
            true
        }
        _ => false,
    }
}

fn yes(e: &XslElement, attr: &str) -> bool {
    matches!(e.text(attr).map(str::trim), Some("yes" | "true" | "1"))
}

/// Whether `d` may override `c` (`XTSE3070`); `pending` gets the pairs
/// of type names that have to be unions of the same members for that.
fn compatible(d: &XslElement, c: &XslElement, pending: &mut Vec<[(String, String); 2]>) -> bool {
    match d.name {
        "function" => {
            let pd: Vec<_> = xsl_children(d, "param").collect();
            let pc: Vec<_> = xsl_children(c, "param").collect();
            same_type(d, c, pending)
                && pd.len() == pc.len()
                && pd.iter().zip(&pc).all(|(a, b)| same_type(a, b, pending))
                && d.text("new-each-time").map(str::trim) == c.text("new-each-time").map(str::trim)
        }
        "template" => {
            if !same_type(d, c, pending) {
                return false;
            }
            let pd: Vec<_> = xsl_children(d, "param").collect();
            let pc: Vec<_> = xsl_children(c, "param").collect();
            for p in &pc {
                let n = qname(p, "name");
                let q = pd.iter().find(|q| qname(q, "name") == n);
                if yes(p, "tunnel") {
                    if let Some(q) = q {
                        if !yes(q, "tunnel") || !same_type(q, p, pending) {
                            return false;
                        }
                    }
                } else {
                    match q {
                        Some(q)
                            if !yes(q, "tunnel")
                                && same_type(q, p, pending)
                                && yes(p, "required") == yes(q, "required") => {}
                        _ => return false,
                    }
                }
            }
            for q in &pd {
                let n = qname(q, "name");
                if !pc.iter().any(|p| qname(p, "name") == n) && yes(q, "required") {
                    return false;
                }
            }
            let ctx = |e: &XslElement| {
                xsl_children(e, "context-item").next().map_or_else(
                    || ("optional".to_owned(), "item()*".to_owned()),
                    |x| {
                        (
                            x.text("use").unwrap_or("optional").trim().to_owned(),
                            match x.attr("as").map(|a| &a.value) {
                                Some(Value::Type(t)) => type_text(Some(t)),
                                _ => "item()*".to_owned(),
                            },
                        )
                    },
                )
            };
            ctx(d) == ctx(c)
        }
        // An optional parameter may override a required one (bug 29242).
        "variable" | "param" => same_type(d, c, pending),
        _ => true,
    }
}

// ---- linking ----

/// The parts of a used package that join the using package.
struct Linked {
    /// Type pairs to check once the schema is built: the used package's
    /// own, and those of the overrides here.
    same_types: Vec<SameTypes>,
    /// What the used package's `xsl:import-schema` declarations import.
    schema_imports: Vec<crate::schema::SchemaImport>,
    declarations: Vec<Declaration>,
    overrides: Vec<XslElement>,
    /// Components visible in the using package.
    visible: Vec<Component>,
}

fn located(s: &Stylesheet, e: XsltError, pos: Pos) -> XsltError {
    if e.location().is_some() {
        e
    } else {
        e.at(Some(s.sources.location(pos)))
    }
}

/// Joins the packages that `out` uses (its `xsl:use-package`
/// declarations) to it, and works out the visibility of its components.
/// `load` compiles the package an `xsl:use-package` element names; `uses`
/// counts uses of packages so far, for unique names.
///
/// # Errors
/// Static errors of section 3.5 (`XTSE3010` to `XTSE3080`), and those
/// `load` returns.
pub(crate) fn link(
    out: &mut Stylesheet,
    load: &mut dyn FnMut(&mut Stylesheet, &XslElement, &mut u32) -> Result<Stylesheet>,
    uses: &mut u32,
) -> Result<()> {
    let decls = std::mem::take(&mut out.declarations);
    let (use_decls, own): (Vec<Declaration>, Vec<Declaration>) = decls
        .into_iter()
        .partition(|d| d.element.name == "use-package");
    let own_comps = own_components(out, &own).map_err(|e| located(out, e, out.root_pos))?;
    if use_decls.is_empty() {
        out.declarations = own;
        out.components = own_comps;
        return Ok(());
    }
    let mut used: Vec<Declaration> = Vec::new();
    let mut overrides: Vec<Declaration> = Vec::new();
    let mut visible: Vec<Component> = Vec::new();
    let mut base = 0;
    for u in &use_decls {
        let q = load(out, &u.element, uses)?;
        *uses += 1;
        let linked =
            use_package(&u.element, q, *uses).map_err(|e| located(out, e, u.element.pos))?;
        out.same_types.extend(linked.same_types);
        crate::schema::join(&mut out.schema_imports, linked.schema_imports);
        let top = linked
            .declarations
            .iter()
            .map(|d| d.precedence)
            .max()
            .unwrap_or(0);
        for mut d in linked.declarations {
            d.precedence += base;
            d.imports_from += base;
            if d.package == 0 {
                d.package = *uses;
            }
            used.push(d);
        }
        base += top + 1;
        for c in linked.visible {
            if visible.iter().any(|v| v.id == c.id) {
                return Err(located(
                    out,
                    err(
                        "XTSE3050",
                        format!("two used packages both offer {}", display(&c.id.name)),
                    ),
                    u.element.pos,
                ));
            }
            visible.push(c);
        }
        for o in linked.overrides {
            overrides.push(Declaration {
                element: o,
                precedence: u.precedence,
                // `xsl:apply-imports` in an overriding rule goes on to
                // every rule below it, those of the used packages too.
                imports_from: 0,
                package: 0,
            });
        }
    }
    // The overriding declarations.
    let mut override_comps: Vec<Component> = Vec::new();
    for d in &overrides {
        let Some(id) = component_of(&d.element) else {
            continue;
        };
        let clash = override_comps.iter().any(|c| c.id == id)
            || own
                .iter()
                .filter_map(|o| component_of(&o.element))
                .any(|o| o == id);
        if clash {
            let code = if id.kind == ComponentKind::Function {
                "XTSE0770"
            } else {
                "XTSE3055"
            };
            return Err(located(
                out,
                err(
                    code,
                    format!(
                        "{} is overridden and also declared in the using package",
                        display(&id.name)
                    ),
                ),
                d.element.pos,
            ));
        }
        let is_param = d.element.name == "param";
        let visibility = if is_param {
            Visibility::Public
        } else {
            let declared = d.element.text("visibility").and_then(Visibility::parse);
            overriding_visibility(out, &own, &id, declared)
                .map_err(|e| located(out, e, d.element.pos))?
        };
        override_comps.push(Component {
            id,
            visibility,
            is_param,
        });
    }
    // Own declarations may not clash with accepted components.
    for d in &own {
        let e = &d.element;
        let Some(id) = component_of(e) else {
            continue;
        };
        if visible
            .iter()
            .any(|v| v.id == id && v.visibility != Visibility::Hidden)
        {
            return Err(located(
                out,
                err(
                    "XTSE3050",
                    format!(
                        "{} is declared here and also accepted from a used package",
                        display(&id.name)
                    ),
                ),
                e.pos,
            ));
        }
    }
    // Template rules of the using package may not join a mode accepted
    // from a used package, except in xsl:override.
    for d in &own {
        let e = &d.element;
        if e.name != "template" || e.attr("match").is_none() {
            continue;
        }
        for m in mode_tokens(e).into_iter().flatten() {
            let id = ComponentId {
                kind: ComponentKind::Mode,
                name: m,
                arity: 0,
            };
            if visible.iter().any(|v| v.id == id) {
                return Err(located(
                    out,
                    err(
                        "XTSE3050",
                        format!(
                            "template rules for mode {} of a used package must be in xsl:override",
                            display(&id.name)
                        ),
                    ),
                    e.pos,
                ));
            }
        }
    }
    let own = own.into_iter().map(|mut d| {
        d.imports_from += base;
        d
    });
    let mut mine: Vec<Declaration> = own.chain(overrides).collect();
    for d in &mut mine {
        d.precedence += base;
    }
    mine.sort_by_key(|d| d.precedence);
    used.extend(mine);
    out.declarations = used;
    let mut comps = own_comps;
    comps.extend(override_comps);
    comps.extend(
        visible
            .into_iter()
            .filter(|c| c.visibility != Visibility::Hidden),
    );
    out.components = comps;
    Ok(())
}

/// Accepts the components of package `q`, used by `u`, the `n`th use of a
/// package in the stylesheet.
fn use_package(u: &XslElement, mut q: Stylesheet, n: u32) -> Result<Linked> {
    let hidden_name = |m: &QName| (format!("urn:urdr:package:{n}:{}", m.0), m.1.clone());
    let original_name = |m: &QName| (format!("urn:urdr:original:{n}:{}", m.0), m.1.clone());
    let comps = std::mem::take(&mut q.components);
    let mut same_types = std::mem::take(&mut q.same_types);
    let schema_imports = std::mem::take(&mut q.schema_imports);
    // Declarations of each component in the used package, highest
    // precedence last.
    let decl_of = |id: &ComponentId| {
        q.declarations
            .iter()
            .rev()
            .map(|d| &d.element)
            .find(|e| component_of(e).as_ref() == Some(id))
    };
    // xsl:override
    let mut overrides: Vec<XslElement> = Vec::new();
    let mut overridden: Vec<(ComponentId, Visibility)> = Vec::new();
    for o in xsl_children(u, "override") {
        for c in &o.children {
            let Instr::Xsl(d) = c else {
                continue;
            };
            if let Some(id) = component_of(d) {
                let Some(c) = comps
                    .iter()
                    .find(|c| c.id == id && c.visibility != Visibility::Hidden)
                else {
                    return Err(err(
                        "XTSE3058",
                        format!(
                            "xsl:override declares {}, which the used package does not have",
                            display(&id.name)
                        ),
                    ));
                };
                if !matches!(c.visibility, Visibility::Public | Visibility::Abstract) {
                    return Err(err(
                        "XTSE3060",
                        format!(
                            "{} is {:?} in the used package and cannot be overridden",
                            display(&id.name),
                            c.visibility
                        ),
                    ));
                }
                if let Some(orig) = decl_of(&id) {
                    let mut pending = Vec::new();
                    let fits = compatible(d, orig, &mut pending);
                    same_types.extend(pending.into_iter().map(|names| SameTypes {
                        names,
                        pos: d.pos,
                        component: display(&id.name),
                    }));
                    if !fits {
                        return Err(err(
                            "XTSE3070",
                            format!(
                                "the overriding {} does not have the signature of the one it overrides",
                                display(&id.name)
                            ),
                        ));
                    }
                }
                if overridden.iter().any(|(o, _)| *o == id) {
                    let code = if id.kind == ComponentKind::Function {
                        "XTSE0770"
                    } else {
                        "XTSE3055"
                    };
                    return Err(err(
                        code,
                        format!("{} is overridden twice", display(&id.name)),
                    ));
                }
                overridden.push((id, c.visibility));
            }
            if d.name == "template" && d.attr("match").is_some() {
                // A template rule joins a public mode of the used package:
                // not `#all` (section 3.5.3.3), and it reaches the rule it
                // overrides with `xsl:next-match`, not `xsl:apply-imports`.
                if d.text("mode")
                    .is_some_and(|l| l.split_whitespace().any(|t| t == "#all"))
                {
                    return Err(err(
                        "XTSE3440",
                        "an overriding template rule cannot be in mode #all",
                    ));
                }
                if has_apply_imports(&d.children) {
                    return Err(err(
                        "XTSE3460",
                        "an overriding template rule cannot use xsl:apply-imports",
                    ));
                }
                for m in mode_tokens(d) {
                    let Some(m) = m else {
                        return Err(err(
                            "XTSE3440",
                            "an overriding template rule cannot be in the unnamed mode",
                        ));
                    };
                    let v = comps
                        .iter()
                        .find(|c| c.id.kind == ComponentKind::Mode && c.id.name == m)
                        .map(|c| c.visibility);
                    if v != Some(Visibility::Public) {
                        return Err(err(
                            "XTSE3060",
                            format!(
                                "template rules can be added only to a public mode of the used package, not {}",
                                display(&m)
                            ),
                        ));
                    }
                }
            }
            overrides.push(d.clone());
        }
    }
    // xsl:accept
    let accepts: Vec<&XslElement> = xsl_children(u, "accept").collect();
    let rules = rules(&accepts, "XTSE3032")?;
    every_name_matches(
        &rules,
        &comps,
        "XTSE3030",
        "no component of the used package",
    )?;
    for r in &rules {
        for t in &r.tokens {
            if let Token::Name(name, _) = t {
                if overridden
                    .iter()
                    .any(|(id, _)| r.kinds.contains(&id.kind) && t.matches(id).is_some())
                {
                    return Err(err(
                        "XTSE3051",
                        format!("{} is both accepted and overridden", display(name)),
                    ));
                }
            }
        }
    }
    let mut renames = Renames {
        unnamed_format: Some(unnamed_format(n)),
        package: n,
        ..Renames::default()
    };
    let mut visible = Vec::new();
    for c in &comps {
        if overridden.iter().any(|(id, _)| *id == c.id) {
            continue;
        }
        let v = if c.is_param {
            Visibility::Public
        } else if c.visibility == Visibility::Hidden {
            Visibility::Hidden
        } else {
            let [all, partial, explicit] = best(&rules, &c.id, &|a| {
                accept_visibility(a, c.visibility).is_some()
            });
            match explicit.or(partial).or(all) {
                Some((a, _)) => accept_visibility(a, c.visibility).ok_or_else(|| {
                    err(
                        "XTSE3040",
                        format!(
                            "{} is {:?} in the used package and cannot be accepted as {a:?}",
                            display(&c.id.name),
                            c.visibility
                        ),
                    )
                })?,
                None => default_visibility(c.visibility),
            }
        };
        // Keys and accumulators are always private to their package. A
        // name computed at run time does not reach a renamed one, so
        // inside a used package only literal names find them.
        let private = matches!(c.id.kind, ComponentKind::Key | ComponentKind::Accumulator);
        if private || v == Visibility::Hidden {
            renames.add(&c.id, hidden_name(&c.id.name));
        } else {
            visible.push(Component {
                id: c.id.clone(),
                visibility: v,
                is_param: c.is_param,
            });
        }
    }
    for d in &q.declarations {
        if d.element.name == "character-map" {
            if let Some(m) = qname(&d.element, "name") {
                renames.character_maps.insert(m.clone(), hidden_name(&m));
            }
        }
        if d.element.name == "output" {
            if let Some(m) = qname(&d.element, "name") {
                renames.outputs.insert(m.clone(), hidden_name(&m));
            }
        }
        // Those of a package this one uses have their hidden names
        // already.
        if d.element.name == "decimal-format" && d.package == 0 {
            if let Some(m) = qname(&d.element, "name") {
                renames.decimal_formats.insert(m.clone(), hidden_name(&m));
            }
        }
    }
    // Modes the used package uses without exposing them, and its unnamed
    // mode.
    for m in modes_used(&q.declarations) {
        match m {
            None => {
                renames
                    .modes
                    .insert(None, hidden_name(&(String::new(), "unnamed".into())));
            }
            Some(m) => {
                let id = ComponentId {
                    kind: ComponentKind::Mode,
                    name: m.clone(),
                    arity: 0,
                };
                if !visible.iter().any(|v| v.id == id) {
                    renames.add(&id, hidden_name(&m));
                }
            }
        }
    }
    // The global context item of a library package is absent, so one
    // that requires it cannot be used (section 5.3.3).
    if q.declarations.iter().any(|d| {
        d.element.name == "global-context-item"
            && d.element.text("use").map(str::trim) == Some("required")
    }) {
        return Err(err(
            "XTTE0590",
            "a used package cannot require a global context item, which is absent in a library package",
        ));
    }
    // The unnamed output definition is the top-level package's; named
    // output definitions stay, under hidden names, for the package's own
    // `xsl:result-document`s. The whitespace rules stay too: they are
    // the package's own, for the documents its code reads
    // (`SpaceRules::of_package`).
    q.declarations.retain(|d| {
        !(matches!(d.element.name, "global-context-item" | "expose")
            || (d.element.name == "output" && d.element.attr("name").is_none()))
    });
    // `function-lookup` in the package finds the package's own functions
    // as it declares them: private ones under their hidden names,
    // overridden ones as they were before the override, but not abstract
    // ones or those of the package that uses it.
    let lookups: Vec<Lookup> = q
        .declarations
        .iter()
        .filter(|d| d.element.name == "function")
        .filter(|d| d.element.text("visibility").map(str::trim) != Some("abstract"))
        .filter_map(|d| component_of(&d.element))
        .map(|c| {
            let hidden = if overridden.iter().any(|(o, _)| *o == c) {
                Some(original_name(&c.name))
            } else {
                renames.functions.get(&(c.name.clone(), c.arity)).cloned()
            };
            ((c.name, c.arity), hidden)
        })
        .collect();
    let mut r = Renamer {
        r: &renames,
        settings: HashMap::new(),
        lookups: Some(lookups),
    };
    for d in &mut q.declarations {
        r.element(&mut d.element, &mut Vec::new(), true);
    }
    // Overridden components keep their body under a name for
    // xsl:original.
    for (id, _) in &overridden {
        let to = eqname(&original_name(&id.name));
        for d in &mut q.declarations {
            if component_of(&d.element).as_ref() == Some(id) {
                // Only the name: references to it now reach the
                // overriding declaration.
                set_text(&mut d.element, "name", to.clone());
                // An overridden parameter is no longer one the host can
                // or must supply.
                if d.element.name == "param" {
                    set_text(&mut d.element, "required", "no".to_owned());
                }
            }
        }
    }
    // xsl:original inside the overriding declarations.
    for d in &mut overrides {
        let Some(id) = component_of(d) else {
            continue;
        };
        let Some((_, v)) = overridden.iter().find(|(o, _)| *o == id) else {
            continue;
        };
        let mut only = Renames::default();
        let mut o = id.clone();
        o.name = (XSLT_NS.to_owned(), "original".to_owned());
        let to = original_name(&id.name);
        if uses_original(d, &o) {
            if *v == Visibility::Abstract {
                return Err(err(
                    "XTSE3075",
                    format!(
                        "xsl:original cannot refer to the abstract {}",
                        display(&id.name)
                    ),
                ));
            }
            only.add(&o, to);
            let mut r = Renamer {
                r: &only,
                settings: HashMap::new(),
                lookups: None,
            };
            let mut scope = Vec::new();
            let mut children = std::mem::take(&mut d.children);
            r.instrs(&mut children, &mut scope);
            d.children = children;
            let names = d.settings.names.clone();
            for a in &mut d.attrs {
                if let Value::Expr(x) = &mut a.value {
                    r.expr(x, &mut scope, &names);
                }
            }
            if let Some(v) = d.text("use-attribute-sets").map(str::to_owned) {
                if let Some(new) = r.rename_list(&v, &names, &only.attribute_sets) {
                    set_text(d, "use-attribute-sets", new);
                }
            }
        }
    }
    Ok(Linked {
        same_types,
        schema_imports,
        declarations: q.declarations,
        overrides,
        visible,
    })
}

/// Whether `d` refers to `xsl:original` as the component `o`.
fn uses_original(d: &XslElement, o: &ComponentId) -> bool {
    let mut probe = d.clone();
    let mut only = Renames::default();
    let marker = ("urn:urdr:probe".to_owned(), "original".to_owned());
    only.add(o, marker.clone());
    let mut r = Renamer {
        r: &only,
        settings: HashMap::new(),
        lookups: None,
    };
    let mut scope = Vec::new();
    let mut children = std::mem::take(&mut probe.children);
    r.instrs(&mut children, &mut scope);
    probe.children = children;
    let names = probe.settings.names.clone();
    for a in &mut probe.attrs {
        if let Value::Expr(x) = &mut a.value {
            r.expr(x, &mut scope, &names);
        }
    }
    if let Some(v) = probe.text("use-attribute-sets").map(str::to_owned) {
        if r.rename_list(&v, &names, &only.attribute_sets).is_some() {
            return true;
        }
    }
    format!("{probe:?}").contains("urn:urdr:probe")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmp(a: &str, b: &str) -> Ordering {
        compare(
            &version(a, true).unwrap_or_default(),
            &version(b, true).unwrap_or_default(),
        )
    }

    #[test]
    fn versions_compare_as_the_spec_orders_them() {
        // Section 3.5.1: trailing zeros do not count, a name comes before
        // an integer.
        assert_eq!(cmp("1.0", "1"), Ordering::Equal);
        assert_eq!(cmp("1.2", "1.2.5"), Ordering::Less);
        assert_eq!(cmp("2.0", "2.0-rc1"), Ordering::Greater);
        assert_eq!(cmp("2.0-alpha", "2.0-beta"), Ordering::Less);
        assert_eq!(cmp("1.10", "1.9"), Ordering::Greater);
        assert!(version("1..2", false).is_none());
        assert!(version("-alpha", false).is_none());
        assert!(version("1-a:b", false).is_none());
    }

    #[test]
    fn ranges_match_the_examples_of_the_spec() {
        let yes = |r: &str, v: &str| assert_eq!(in_range(r, v), Some(true), "{r} should match {v}");
        let no =
            |r: &str, v: &str| assert_eq!(in_range(r, v), Some(false), "{r} should not match {v}");
        yes("*", "0.1");
        yes("9.5.0.8, 9.6+", "9.7");
        no("9.5.0.8, 9.6+", "9.5.1");
        yes("1.3.*", "1.3");
        yes("1.3.*", "1.3.10.2");
        yes("1.3.*", "1.3-beta");
        no("1.3.*", "1.35");
        no("1.3.*", "1.4");
        yes("1.3+", "2.1");
        no("1.3+", "1.3-beta");
        yes("1.3-beta+", "1.3-gamma");
        no("1.3-beta+", "1.3-alpha");
        yes("to 4.0", "4.0-beta");
        no("to 4.0", "4.0.1");
        yes("to 3.3.*", "3.3.4621");
        no("to 3.3.*", "3.4.0-beta");
        yes("1 to 5", "5.0");
        no("1 to 5", "5.1");
        yes("1 to 5.*", "5.7.2");
        no("1 to 5.*", "6.0-beta");
        yes("1.0-beta to 1.0", "1.0-gamma");
        no("1.0-beta to 1.0", "1.0.1");
        assert_eq!(in_range("'1.0'", "1.0"), None);
    }
}
