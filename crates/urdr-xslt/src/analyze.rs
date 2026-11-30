//! Static checks across a whole stylesheet, run once every module is
//! read: names that must be unique, references that must resolve
//! (templates, attribute sets, character maps, modes) and rules that tie
//! an element to its parent or siblings.

use std::collections::HashMap;

use crate::compile::{Instr, Stylesheet, Value, XslElement};
use crate::error::{Result, XsltError};
use crate::names::{FN_NS, XS_NS, XSLT_NS};
use crate::tree::Pos;
use crate::xpath::resolve_qname;

/// Namespaces no user-defined name may use (section 3.7.1).
pub(crate) const RESERVED: &[&str] = &[
    XSLT_NS,
    FN_NS,
    XS_NS,
    "http://www.w3.org/2005/xpath-functions/math",
    "http://www.w3.org/2005/xpath-functions/map",
    "http://www.w3.org/2005/xpath-functions/array",
    "http://www.w3.org/2001/XMLSchema-instance",
];

/// An expanded name: namespace URI and local part.
type Name = (String, String);

/// An attribute value a declaration sets: its precedence, the value and
/// where it is written.
type Setting = (u32, String, Pos);

/// Runs the checks on a stylesheet whose modules are all read.
///
/// # Errors
/// The first static error found, with its place.
pub fn check(s: &Stylesheet) -> Result<()> {
    Checker::new(s)?.run()
}

struct Checker<'s> {
    s: &'s Stylesheet,
    /// Named templates and their parameters (name, required, tunnel).
    templates: HashMap<Name, &'s XslElement>,
    attribute_sets: HashMap<Name, Vec<&'s XslElement>>,
    /// The packages each attribute set's declarations come from
    /// ([`crate::compile::Declaration::package`]).
    set_packages: HashMap<Name, Vec<u32>>,
    character_maps: HashMap<Name, &'s XslElement>,
    /// Modes declared with `xsl:mode`, for `declared-modes`.
    modes: Vec<Name>,
}

fn name(e: &XslElement, attr: &str) -> Option<Name> {
    let text = e.text(attr)?;
    resolve_qname(text, &e.settings.names, None)
        .ok()
        .map(|n| (n.uri, n.local))
}

fn names(e: &XslElement, attr: &str) -> Vec<Name> {
    e.text(attr)
        .map(|t| {
            t.split_whitespace()
                .filter_map(|n| resolve_qname(n, &e.settings.names, None).ok())
                .map(|n| (n.uri, n.local))
                .collect()
        })
        .unwrap_or_default()
}

fn display(n: &Name) -> String {
    if n.0.is_empty() {
        n.1.clone()
    } else {
        format!("Q{{{}}}{}", n.0, n.1)
    }
}

fn yes(e: &XslElement, attr: &str) -> bool {
    matches!(e.text(attr), Some("yes" | "true" | "1"))
}

fn xsl_children<'a>(e: &'a XslElement, local: &'a str) -> impl Iterator<Item = &'a XslElement> {
    e.children.iter().filter_map(move |c| match c {
        Instr::Xsl(x) if x.name == local => Some(x),
        _ => None,
    })
}

/// Calls `f` on every XSLT element in `instrs`, at any depth.
fn walk<'a>(instrs: &'a [Instr], f: &mut dyn FnMut(&'a XslElement) -> Result<()>) -> Result<()> {
    for i in instrs {
        match i {
            Instr::Xsl(x) => {
                f(x)?;
                walk(&x.children, f)?;
            }
            Instr::Literal(l) => walk(&l.children, f)?,
            Instr::Unknown(u) => walk(&u.fallbacks, f)?,
            Instr::Text(..) | Instr::TextTemplate(..) => {}
        }
    }
    Ok(())
}

/// Reports `code` if two entries with the same key share the highest
/// import precedence of that key.
fn unique<K: std::hash::Hash + Eq>(
    entries: impl IntoIterator<Item = (K, u32, Pos)>,
) -> Option<(K, Pos)> {
    let mut best: HashMap<K, (u32, usize, Pos)> = HashMap::new();
    for (k, p, pos) in entries {
        let e = best.entry(k).or_insert((p, 0, pos));
        if p > e.0 {
            *e = (p, 1, pos);
        } else if p == e.0 {
            e.1 += 1;
            e.2 = pos;
        }
    }
    best.into_iter()
        .find(|(_, (_, n, _))| *n > 1)
        .map(|(k, (_, _, pos))| (k, pos))
}

impl<'s> Checker<'s> {
    fn new(s: &'s Stylesheet) -> Result<Self> {
        let mut c = Checker {
            s,
            templates: HashMap::new(),
            attribute_sets: HashMap::new(),
            set_packages: HashMap::new(),
            character_maps: HashMap::new(),
            modes: Vec::new(),
        };
        // Declarations come lowest precedence first, so a later insert is
        // the one that wins.
        for d in &s.declarations {
            let e = &d.element;
            match e.name {
                "template" => {
                    if let Some(n) = name(e, "name") {
                        c.templates.insert(n, e);
                    }
                }
                "attribute-set" => {
                    if let Some(n) = name(e, "name") {
                        c.set_packages.entry(n.clone()).or_default().push(d.package);
                        c.attribute_sets.entry(n).or_default().push(e);
                    }
                }
                "character-map" => {
                    if let Some(n) = name(e, "name") {
                        c.character_maps.insert(n, e);
                    }
                }
                "mode" => c
                    .modes
                    .push(name(e, "name").unwrap_or_else(|| (String::new(), "#unnamed".into()))),
                _ => {}
            }
        }
        Ok(c)
    }

    fn err(&self, code: &str, message: impl Into<String>, pos: Pos) -> XsltError {
        XsltError::new(code, message).at(Some(self.s.sources.location(pos)))
    }

    fn run(&self) -> Result<()> {
        self.declarations()?;
        // Declarations of used packages were checked with their package.
        for d in self.s.declarations.iter().filter(|d| d.package == 0) {
            self.element(&d.element)?;
            walk(&d.element.children, &mut |e| self.element(e))?;
            let children: Vec<&Instr> = d.element.children.iter().collect();
            self.tails(&children, false, None)?;
        }
        Ok(())
    }

    /// `xsl:break` and `xsl:next-iteration` must be inside an
    /// `xsl:iterate` of the same template or function (XTSE0010), in tail
    /// position (XTSE3120), and may set only the iteration's parameters
    /// (XTSE3130). `xsl:on-empty` must come last (XTSE0010). `tail` says
    /// whether the end of `instrs` is in tail position; `params` are the
    /// parameters of the enclosing `xsl:iterate`, if any.
    fn tails(&self, instrs: &[&'s Instr], tail: bool, params: Option<&[Name]>) -> Result<()> {
        for (k, i) in instrs.iter().enumerate() {
            let last = instrs[k + 1..]
                .iter()
                .all(|x| matches!(x, Instr::Xsl(f) if f.name == "fallback"));
            let all = |x: &'s XslElement| x.children.iter().collect::<Vec<_>>();
            match i {
                Instr::Xsl(x) => match x.name {
                    "break" | "next-iteration" => {
                        let Some(declared) = params else {
                            return Err(self.err(
                                "XTSE0010",
                                format!("xsl:{} must be inside xsl:iterate", x.name),
                                x.pos,
                            ));
                        };
                        if !(tail && last) {
                            return Err(self.err(
                                "XTSE3120",
                                format!(
                                    "xsl:{} must be the last instruction of its xsl:iterate",
                                    x.name
                                ),
                                x.pos,
                            ));
                        }
                        for w in xsl_children(x, "with-param") {
                            if let Some(n) = name(w, "name")
                                && !declared.contains(&n)
                            {
                                return Err(self.err(
                                    "XTSE3130",
                                    format!("xsl:iterate has no parameter ${}", display(&n)),
                                    w.pos,
                                ));
                            }
                        }
                        self.tails(&all(x), false, None)?;
                    }
                    "on-empty" if !last => {
                        return Err(self.err(
                            "XTSE0010",
                            "xsl:on-empty must be the last instruction",
                            x.pos,
                        ));
                    }
                    "iterate" => {
                        let own: Vec<Name> = xsl_children(x, "param")
                            .filter_map(|p| name(p, "name"))
                            .collect();
                        let mut body = Vec::new();
                        for c in &x.children {
                            match c {
                                Instr::Xsl(p) if p.name == "param" || p.name == "on-completion" => {
                                    self.tails(&all(p), false, None)?;
                                }
                                c => body.push(c),
                            }
                        }
                        self.tails(&body, true, Some(&own))?;
                    }
                    "if" | "when" | "otherwise" | "catch" => {
                        self.tails(&all(x), tail && last, params)?;
                    }
                    "choose" => {
                        for c in &x.children {
                            if let Instr::Xsl(w) = c {
                                self.tails(&all(w), tail && last, params)?;
                            }
                        }
                    }
                    "try" => {
                        let (catches, body): (Vec<&Instr>, Vec<&Instr>) = x
                            .children
                            .iter()
                            .partition(|c| matches!(c, Instr::Xsl(c) if c.name == "catch"));
                        self.tails(&body, tail && last, params)?;
                        self.tails(&catches, tail && last, params)?;
                    }
                    "template" | "function" => self.tails(&all(x), false, None)?,
                    _ => self.tails(&all(x), false, params)?,
                },
                Instr::Literal(l) => {
                    let children: Vec<&Instr> = l.children.iter().collect();
                    self.tails(&children, false, params)?;
                }
                Instr::Unknown(u) => {
                    let children: Vec<&Instr> = u.fallbacks.iter().collect();
                    self.tails(&children, tail && last, params)?;
                }
                Instr::Text(..) | Instr::TextTemplate(..) => {}
            }
        }
        Ok(())
    }

    /// Checks across top-level declarations.
    fn declarations(&self) -> Result<()> {
        let decls = || self.s.declarations.iter();
        let named = |kinds: &'static [&'static str]| {
            decls()
                .filter(move |d| kinds.contains(&d.element.name))
                .filter_map(|d| name(&d.element, "name").map(|n| (n, d.precedence, d.element.pos)))
        };
        if let Some((n, pos)) = unique(named(&["variable", "param"])) {
            return Err(self.err(
                "XTSE0630",
                format!("global variable ${} is declared twice", display(&n)),
                pos,
            ));
        }
        if let Some((n, pos)) = unique(named(&["template"])) {
            return Err(self.err(
                "XTSE0660",
                format!("template {} is declared twice", display(&n)),
                pos,
            ));
        }
        if let Some((n, pos)) = unique(named(&["character-map"])) {
            return Err(self.err(
                "XTSE1580",
                format!("character map {} is declared twice", display(&n)),
                pos,
            ));
        }
        self.context_items()?;
        if let Some((n, pos)) = unique(named(&["accumulator"])) {
            return Err(self.err(
                "XTSE3350",
                format!("accumulator {} is declared twice", display(&n)),
                pos,
            ));
        }
        let functions = decls()
            .filter(|d| d.element.name == "function")
            .filter_map(|d| {
                let arity = xsl_children(&d.element, "param").count();
                name(&d.element, "name").map(|n| ((n, arity), d.precedence, d.element.pos))
            });
        if let Some(((n, arity), pos)) = unique(functions) {
            return Err(self.err(
                "XTSE0770",
                format!("function {}#{arity} is declared twice", display(&n)),
                pos,
            ));
        }
        self.conflicts("mode", "XTSE0545", &["name", "use-accumulators"])?;
        self.mode_accumulators()?;
        self.conflicts(
            "output",
            "XTSE1560",
            &["name", "use-character-maps", "cdata-section-elements"],
        )?;
        self.decimal_formats()?;
        self.keys_and_spaces()?;
        self.cycles()?;
        if self.s.declared_modes {
            if let Some(m) = &self.s.settings.default_mode {
                self.declared_mode(&(m.uri.clone(), m.local.clone()), self.s.root_pos)?;
            }
        }
        Ok(())
    }

    /// The rules for `xsl:context-item` (section 10.1.1): a template
    /// without a name may only require a context item (`XTSE0020`), `as`
    /// names a single item (`XTSE0020`), and an absent context item has
    /// no type (`XTSE3088`).
    fn context_items(&self) -> Result<()> {
        for d in self
            .s
            .declarations
            .iter()
            .filter(|d| d.element.name == "template")
        {
            for c in xsl_children(&d.element, "context-item") {
                let used = c.text("use").map_or("optional", str::trim);
                if d.element.attr("name").is_none() && used != "required" {
                    return Err(self.err(
                        "XTSE0020",
                        format!(
                            "xsl:context-item in a template without a name cannot have use=\"{used}\""
                        ),
                        c.pos,
                    ));
                }
                let Some(ty) = c.attr("as").map(|a| &a.value) else {
                    continue;
                };
                if used == "absent" {
                    return Err(self.err(
                        "XTSE3088",
                        "xsl:context-item with use=\"absent\" cannot have an as attribute",
                        c.pos,
                    ));
                }
                use urdr_xq_syntax::ast::{Occurrence, SequenceType};
                if let crate::compile::Value::Type(t) = ty
                    && !matches!(t, SequenceType::Item(_, Occurrence::One))
                {
                    return Err(self.err(
                        "XTSE0020",
                        "the as attribute of xsl:context-item must be an item type, without an occurrence indicator",
                        c.pos,
                    ));
                }
            }
        }
        Ok(())
    }

    /// Two declarations of the same kind and name with the same
    /// precedence may not give an attribute different values (unless one
    /// with a higher precedence gives it too).
    fn conflicts(&self, kind: &str, code: &str, skip: &[&str]) -> Result<()> {
        // (declaration name, attribute) -> (precedence, value, pos)
        let mut seen: HashMap<(Option<Name>, &str), Vec<Setting>> = HashMap::new();
        for d in self
            .s
            .declarations
            .iter()
            .filter(|d| d.element.name == kind)
        {
            let n = name(&d.element, "name");
            for a in &d.element.attrs {
                if skip.contains(&a.name) {
                    continue;
                }
                let Value::Text(v) = &a.value else { continue };
                seen.entry((n.clone(), a.name))
                    .or_default()
                    .push((d.precedence, v.clone(), a.pos));
            }
        }
        for ((n, attr), values) in seen {
            let top = values.iter().map(|v| v.0).max().unwrap_or(0);
            let at_top: Vec<_> = values.iter().filter(|v| v.0 == top).collect();
            if let Some(other) = at_top.iter().find(|v| v.1 != at_top[0].1) {
                let what = n
                    .as_ref()
                    .map_or_else(|| "the unnamed one".to_owned(), display);
                return Err(self.err(
                    code,
                    format!("xsl:{kind} declarations for {what} give {attr} different values"),
                    other.2,
                ));
            }
        }
        Ok(())
    }

    /// `XTSE0545`: `xsl:mode` declarations of one name and the highest
    /// precedence that name different sets of accumulators.
    fn mode_accumulators(&self) -> Result<()> {
        type Set = Vec<(String, String)>;
        let mut seen: HashMap<Option<Name>, Vec<(u32, Set, Pos)>> = HashMap::new();
        for d in self
            .s
            .declarations
            .iter()
            .filter(|d| d.element.name == "mode")
        {
            let Some(text) = d.element.text("use-accumulators") else {
                continue;
            };
            let mut set: Set = text
                .split_whitespace()
                .map(
                    |t| match resolve_qname(t, &d.element.settings.names, None) {
                        Ok(q) if t != "#all" => (q.uri, q.local),
                        _ => (String::new(), t.to_owned()),
                    },
                )
                .collect();
            set.sort();
            set.dedup();
            seen.entry(name(&d.element, "name")).or_default().push((
                d.precedence,
                set,
                d.element.pos,
            ));
        }
        for (n, values) in seen {
            let top = values.iter().map(|v| v.0).max().unwrap_or(0);
            let at_top: Vec<_> = values.iter().filter(|v| v.0 == top).collect();
            if let Some(other) = at_top.iter().find(|v| v.1 != at_top[0].1) {
                let what = n
                    .as_ref()
                    .map_or_else(|| "the unnamed one".to_owned(), display);
                return Err(self.err(
                    "XTSE0545",
                    format!("xsl:mode declarations for {what} name different accumulators"),
                    other.2,
                ));
            }
        }
        Ok(())
    }

    /// `XTSE1222`: keys of one name that disagree on `composite`.
    /// `XTSE0270`: a name test in both `xsl:strip-space` and
    /// `xsl:preserve-space` at one precedence.
    fn keys_and_spaces(&self) -> Result<()> {
        let own = || self.s.declarations.iter().filter(|d| d.package == 0);
        let mut keys: HashMap<Name, bool> = HashMap::new();
        let mut collations: HashMap<Name, String> = HashMap::new();
        for d in own().filter(|d| d.element.name == "key") {
            let Some(n) = name(&d.element, "name") else {
                continue;
            };
            // An absolute collation URI must name a collation the
            // processor has (XTSE1210), and the declarations of one key
            // must agree on it (XTSE1220).
            let collation = d.element.text("collation").map(|c| c.trim().to_owned());
            if let Some(c) = &collation
                && c.contains(':')
                && !crate::compile::is_known_collation(c)
            {
                return Err(self.err(
                    "XTSE1210",
                    format!(
                        "the collation '{c}' of key {} is not supported",
                        display(&n)
                    ),
                    d.element.pos,
                ));
            }
            let collation = collation
                .or_else(|| d.element.settings.default_collation.clone())
                .unwrap_or_else(|| {
                    "http://www.w3.org/2005/xpath-functions/collation/codepoint".to_owned()
                });
            if collations
                .insert(n.clone(), collation.clone())
                .is_some_and(|c| c != collation)
            {
                return Err(self.err(
                    "XTSE1220",
                    format!(
                        "the declarations of key {} differ in collation",
                        display(&n)
                    ),
                    d.element.pos,
                ));
            }
            let composite = yes(&d.element, "composite");
            if keys
                .insert(n.clone(), composite)
                .is_some_and(|c| c != composite)
            {
                return Err(self.err(
                    "XTSE1222",
                    format!(
                        "the declarations of key {} differ in composite",
                        display(&n)
                    ),
                    d.element.pos,
                ));
            }
        }
        let mut tests: HashMap<(u32, String, String), &str> = HashMap::new();
        for d in own().filter(|d| matches!(d.element.name, "strip-space" | "preserve-space")) {
            let e = &d.element;
            let names = &e.settings.names;
            for t in e.text("elements").unwrap_or_default().split_whitespace() {
                let (uri, local) = if t == "*" {
                    ("*".to_owned(), "*".to_owned())
                } else if let Some(l) = t.strip_prefix("*:") {
                    ("*".to_owned(), l.to_owned())
                } else if let Some(rest) = t.strip_prefix("Q{") {
                    match rest.split_once('}') {
                        Some((u, l)) => (u.to_owned(), l.to_owned()),
                        None => continue,
                    }
                } else if let Some((p, l)) = t.split_once(':') {
                    match names.lookup(p) {
                        Some(u) => (u.to_owned(), l.to_owned()),
                        None => continue,
                    }
                } else {
                    (names.default_element_namespace.clone(), t.to_owned())
                };
                let key = (d.precedence, uri, local);
                if tests.get(&key).is_some_and(|k| *k != e.name) {
                    return Err(self.err(
                        "XTSE0270",
                        format!("'{t}' is in both xsl:strip-space and xsl:preserve-space"),
                        e.pos,
                    ));
                }
                tests.insert(key, e.name);
            }
        }
        Ok(())
    }

    fn decimal_formats(&self) -> Result<()> {
        const CHARS: &[&str] = &[
            "decimal-separator",
            "grouping-separator",
            "percent",
            "per-mille",
            "zero-digit",
            "digit",
            "pattern-separator",
            "exponent-separator",
        ];
        self.conflicts("decimal-format", "XTSE1290", &["name"])?;
        for d in self
            .s
            .declarations
            .iter()
            .filter(|d| d.element.name == "decimal-format")
        {
            let e = &d.element;
            if let Some(z) = e.text("zero-digit") {
                let ok = z
                    .chars()
                    .next()
                    .and_then(char_digit_value)
                    .is_some_and(|v| v == 0);
                if !ok {
                    return Err(self.err(
                        "XTSE1295",
                        format!("zero-digit '{z}' is not a digit with the value zero"),
                        e.pos,
                    ));
                }
            }
        }
        // The picture characters of each format, merged over its
        // declarations (the highest precedence wins), must differ.
        let mut formats: HashMap<Option<Name>, Vec<(u32, &XslElement)>> = HashMap::new();
        for d in self
            .s
            .declarations
            .iter()
            .filter(|d| d.element.name == "decimal-format")
        {
            formats
                .entry(name(&d.element, "name"))
                .or_default()
                .push((d.precedence, &d.element));
        }
        let defaults = [".", ",", "%", "\u{2030}", "0", "#", ";", "e"];
        for decls in formats.values() {
            let mut used: Vec<&str> = Vec::new();
            for (attr, default) in CHARS.iter().zip(defaults) {
                let v = decls
                    .iter()
                    .filter_map(|(p, e)| e.attr(attr).map(|a| (*p, &a.value)))
                    .max_by_key(|(p, _)| *p)
                    .map_or(default, |(_, v)| match v {
                        Value::Text(t) if t.is_empty() => " ",
                        Value::Text(t) => t.as_str(),
                        _ => default,
                    });
                if used.contains(&v) {
                    return Err(self.err(
                        "XTSE1300",
                        format!("'{v}' is used for two roles in a decimal format"),
                        decls[0].1.pos,
                    ));
                }
                used.push(v);
            }
        }
        Ok(())
    }

    /// Attribute sets and character maps may not use themselves. A cycle
    /// of attribute sets within one package is the static error of XSLT
    /// 2.0, `XTSE0720`; one that an overriding attribute set closes
    /// across packages is the circularity of section 9.11, `XTDE0640`,
    /// reported here as execution can never succeed.
    fn cycles(&self) -> Result<()> {
        for (n, sets) in &self.attribute_sets {
            let mut stack = vec![n.clone()];
            if self.set_cycle(n, &mut stack) {
                let mut packages = stack
                    .iter()
                    .filter_map(|m| self.set_packages.get(m))
                    .flatten();
                let first = packages.next();
                let code = if packages.any(|p| Some(p) != first) {
                    "XTDE0640"
                } else {
                    "XTSE0720"
                };
                return Err(self.err(
                    code,
                    format!("attribute set {} uses itself", display(n)),
                    sets[0].pos,
                ));
            }
        }
        for (n, map) in &self.character_maps {
            let mut stack = vec![n.clone()];
            if self.map_cycle(n, &mut stack) {
                return Err(self.err(
                    "XTSE1600",
                    format!("character map {} uses itself", display(n)),
                    map.pos,
                ));
            }
        }
        Ok(())
    }

    fn set_cycle(&self, n: &Name, stack: &mut Vec<Name>) -> bool {
        let Some(sets) = self.attribute_sets.get(n) else {
            return false;
        };
        let mut used: Vec<Name> = Vec::new();
        for e in sets {
            used.extend(names(e, "use-attribute-sets"));
            // xsl:attribute children may themselves use attribute sets
            // only through xsl:element or literal elements, which do not
            // make a cycle by name.
        }
        for u in used {
            if stack.contains(&u) {
                return true;
            }
            stack.push(u.clone());
            if self.set_cycle(&u, stack) {
                return true;
            }
            stack.pop();
        }
        false
    }

    fn map_cycle(&self, n: &Name, stack: &mut Vec<Name>) -> bool {
        let Some(e) = self.character_maps.get(n) else {
            return false;
        };
        for u in names(e, "use-character-maps") {
            if stack.contains(&u) {
                return true;
            }
            stack.push(u.clone());
            if self.map_cycle(&u, stack) {
                return true;
            }
            stack.pop();
        }
        false
    }

    fn declared_mode(&self, m: &Name, pos: Pos) -> Result<()> {
        if self.modes.contains(m) {
            Ok(())
        } else {
            Err(self.err(
                "XTSE3085",
                format!("mode {} is not declared with xsl:mode", display(m)),
                pos,
            ))
        }
    }

    /// Checks of one element against its attributes, children and the
    /// declarations it refers to.
    fn element(&self, e: &XslElement) -> Result<()> {
        match e.name {
            "template" => self.template(e)?,
            "function" => self.function(e)?,
            "call-template" => self.call_template(e)?,
            "number" => {
                if e.attr("value").is_some()
                    && ["select", "level", "count", "from"]
                        .iter()
                        .any(|a| e.attr(a).is_some())
                {
                    return Err(self.err(
                        "XTSE0975",
                        "xsl:number with value cannot have select, level, count or from",
                        e.pos,
                    ));
                }
            }
            "for-each-group" => {
                let grouping = [
                    "group-by",
                    "group-adjacent",
                    "group-starting-with",
                    "group-ending-with",
                ]
                .iter()
                .filter(|a| e.attr(a).is_some())
                .count();
                if grouping != 1 {
                    return Err(self.err(
                        "XTSE1080",
                        "xsl:for-each-group needs exactly one of group-by, group-adjacent, group-starting-with and group-ending-with",
                        e.pos,
                    ));
                }
                if e.attr("collation").is_some()
                    && e.attr("group-by").is_none()
                    && e.attr("group-adjacent").is_none()
                {
                    return Err(self.err(
                        "XTSE1090",
                        "collation is allowed only with group-by or group-adjacent",
                        e.pos,
                    ));
                }
            }
            "param" if self.is_global(e) && yes(e, "tunnel") => {
                return Err(self.err(
                    "XTSE0020",
                    "a stylesheet parameter cannot be a tunnel parameter",
                    e.pos,
                ));
            }
            "mode"
                if e.attr("name").is_none()
                    && e.text("visibility").is_some_and(|v| v != "private") =>
            {
                return Err(self.err("XTSE0020", "the unnamed mode is always private", e.pos));
            }
            "output" if e.text("method").is_some_and(|m| !is_method(m.trim())) => {
                return Err(self.err(
                    "XTSE1570",
                    format!(
                        "'{}' is not an output method",
                        e.text("method").unwrap_or_default().trim()
                    ),
                    e.pos,
                ));
            }
            "analyze-string"
                if xsl_children(e, "matching-substring").next().is_none()
                    && xsl_children(e, "non-matching-substring").next().is_none() =>
            {
                return Err(self.err(
                    "XTSE1130",
                    "xsl:analyze-string needs xsl:matching-substring or xsl:non-matching-substring",
                    e.pos,
                ));
            }
            "iterate" => {
                self.unique_params(e, "param", "XTSE0580")?;
                // Every parameter of xsl:iterate needs an initial value.
                if xsl_children(e, "param").any(crate::generate::implicitly_mandatory) {
                    return Err(self.err(
                        "XTSE3520",
                        "a parameter of xsl:iterate needs a select attribute, content or a type that allows the empty sequence",
                        e.pos,
                    ));
                }
            }
            "apply-templates" if self.s.declared_modes => match e.text("mode").map(str::trim) {
                Some("#current") => {}
                Some(m) if !m.starts_with('#') => {
                    if let Some(n) = name(e, "mode") {
                        self.declared_mode(&n, e.pos)?;
                    }
                }
                Some(m) => self.mode_token(e, m)?,
                None => self.mode_token(e, "#default")?,
            },
            _ => {}
        }
        // Only the first of a run of xsl:sort elements may say `stable`.
        if xsl_children(e, "sort")
            .skip(1)
            .any(|s| s.attr("stable").is_some())
        {
            return Err(self.err(
                "XTSE1017",
                "only the first xsl:sort may have a stable attribute",
                e.pos,
            ));
        }
        if matches!(
            e.name,
            "call-template" | "apply-templates" | "apply-imports" | "next-match" | "next-iteration"
        ) {
            self.unique_params(e, "with-param", "XTSE0670")?;
        }
        for n in names(e, "use-attribute-sets") {
            if !self.attribute_sets.contains_key(&n) {
                return Err(self.err(
                    "XTSE0710",
                    format!("attribute set {} is not declared", display(&n)),
                    e.pos,
                ));
            }
        }
        for n in names(e, "use-character-maps") {
            if !self.character_maps.contains_key(&n) {
                return Err(self.err(
                    "XTSE1590",
                    format!("character map {} is not declared", display(&n)),
                    e.pos,
                ));
            }
        }
        self.literal_attribute_sets(&e.children)
    }

    /// `xsl:use-attribute-sets` on literal result elements directly in
    /// `instrs`.
    fn literal_attribute_sets(&self, instrs: &[Instr]) -> Result<()> {
        for i in instrs {
            let Instr::Literal(l) = i else { continue };
            for (attr, value) in &l.xsl_attrs {
                if attr != "use-attribute-sets" {
                    continue;
                }
                for t in value.split_whitespace() {
                    let n = resolve_qname(t, &l.settings.names, None)
                        .map_err(|e| e.at(Some(self.s.sources.location(l.pos))))?;
                    if !self
                        .attribute_sets
                        .contains_key(&(n.uri.clone(), n.local.clone()))
                    {
                        return Err(self.err(
                            "XTSE0710",
                            format!("attribute set {t} is not declared"),
                            l.pos,
                        ));
                    }
                }
            }
            self.literal_attribute_sets(&l.children)?;
        }
        Ok(())
    }

    fn unique_params(&self, e: &XslElement, child: &str, code: &str) -> Result<()> {
        let mut seen: Vec<Name> = Vec::new();
        for p in xsl_children(e, child) {
            if let Some(n) = name(p, "name") {
                if seen.contains(&n) {
                    return Err(self.err(
                        code,
                        format!("parameter ${} is given twice", display(&n)),
                        p.pos,
                    ));
                }
                seen.push(n);
            }
        }
        Ok(())
    }

    fn reserved(&self, e: &XslElement, what: &str) -> Result<()> {
        if let Some(n) = name(e, "name")
            && RESERVED.contains(&n.0.as_str())
            // The one standard name a stylesheet may define.
            && !(what == "template" && n.0 == XSLT_NS && n.1 == "initial-template")
        {
            return Err(self.err(
                "XTSE0080",
                format!("the {what} name {} is in a reserved namespace", display(&n)),
                e.pos,
            ));
        }
        Ok(())
    }

    fn template(&self, e: &XslElement) -> Result<()> {
        if e.attr("name").is_none() && e.attr("visibility").is_some() {
            return Err(self.err(
                "XTSE0500",
                "only a named xsl:template can have a visibility",
                e.pos,
            ));
        }
        if e.attr("match").is_none() {
            if e.attr("name").is_none() {
                return Err(self.err(
                    "XTSE0500",
                    "xsl:template needs a match attribute (to apply it to nodes) or a name \
                     attribute (to call it with xsl:call-template)",
                    e.pos,
                ));
            }
            for a in ["mode", "priority"] {
                if e.attr(a).is_some() {
                    return Err(self.err(
                        "XTSE0500",
                        format!("xsl:template without match cannot have {a}"),
                        e.pos,
                    ));
                }
            }
        }
        self.reserved(e, "template")?;
        self.unique_params(e, "param", "XTSE0580")?;
        if self.s.declared_modes && e.attr("match").is_some() {
            let m = e.text("mode").unwrap_or("#default");
            for t in m.split_whitespace() {
                if t.starts_with('#') {
                    self.mode_token(e, t)?;
                } else if let Ok(n) = resolve_qname(t, &e.settings.names, None) {
                    self.declared_mode(&(n.uri, n.local), e.pos)?;
                }
            }
        }
        Ok(())
    }

    /// `#default` or `#unnamed` where modes must be declared: the mode it
    /// names must be.
    fn mode_token(&self, e: &XslElement, token: &str) -> Result<()> {
        let mode = match (token, &e.settings.default_mode) {
            ("#default", Some(m)) => (m.uri.clone(), m.local.clone()),
            ("#default" | "#unnamed", _) => (String::new(), "#unnamed".to_owned()),
            _ => return Ok(()),
        };
        if self.modes.contains(&mode) {
            return Ok(());
        }
        Err(self.err(
            "XTSE3085",
            if mode.1 == "#unnamed" {
                "the unnamed mode is used but not declared with xsl:mode".to_owned()
            } else {
                format!("mode {} is not declared with xsl:mode", display(&mode))
            },
            e.pos,
        ))
    }

    fn function(&self, e: &XslElement) -> Result<()> {
        if let Some(n) = name(e, "name")
            && n.0.is_empty()
        {
            return Err(self.err(
                "XTSE0740",
                format!("function name {} needs a namespace prefix", n.1),
                e.pos,
            ));
        }
        self.reserved(e, "function")?;
        self.unique_params(e, "param", "XTSE0580")?;
        if let (Some(a), Some(b)) = (e.text("override"), e.text("override-extension-function"))
            && yes(e, "override") != yes(e, "override-extension-function")
        {
            return Err(self.err(
                "XTSE0020",
                format!("override=\"{a}\" and override-extension-function=\"{b}\" disagree"),
                e.pos,
            ));
        }
        for p in xsl_children(e, "param") {
            for (attr, ok) in [
                ("tunnel", !yes(p, "tunnel")),
                (
                    "required",
                    p.text("required").is_none_or(|_| yes(p, "required")),
                ),
            ] {
                if !ok {
                    return Err(self.err(
                        "XTSE0020",
                        format!(
                            "a function parameter cannot have {attr}=\"{}\"",
                            p.text(attr).unwrap_or_default()
                        ),
                        p.pos,
                    ));
                }
            }
            let has_content = p
                .children
                .iter()
                .any(|c| !matches!(c, Instr::Text(t, _) if t.trim().is_empty()));
            if p.attr("select").is_some() || has_content {
                return Err(self.err(
                    "XTSE0760",
                    "a function parameter cannot have a default value",
                    p.pos,
                ));
            }
        }
        Ok(())
    }

    fn call_template(&self, e: &XslElement) -> Result<()> {
        let Some(n) = name(e, "name") else {
            return Ok(());
        };
        let Some(t) = self.templates.get(&n) else {
            return Err(self.err(
                "XTSE0650",
                format!(
                    "no template is named {}{}",
                    display(&n),
                    urdr_xq_syntax::suggest::closest(
                        &n.1,
                        self.templates
                            .keys()
                            .filter(|t| t.0 == n.0)
                            .map(|t| t.1.as_str())
                    )
                    .map(|t| format!(". Did you mean {t}?"))
                    .unwrap_or_default()
                ),
                e.pos,
            ));
        };
        let params: Vec<(Name, bool, bool)> = xsl_children(t, "param")
            .filter_map(|p| name(p, "name").map(|n| (n, yes(p, "required"), yes(p, "tunnel"))))
            .collect();
        let passed: Vec<(Name, bool, Pos)> = xsl_children(e, "with-param")
            .filter_map(|w| name(w, "name").map(|n| (n, yes(w, "tunnel"), w.pos)))
            .collect();
        for (n, tunnel, pos) in &passed {
            // XSLT 1.0 ignores parameters the template does not declare.
            if !tunnel
                && !e.settings.backwards_compatible()
                && !params.iter().any(|(p, _, t)| p == n && !t)
            {
                return Err(self.err(
                    "XTSE0680",
                    format!(
                        "template {} has no parameter ${}",
                        display(&self.template_name(t)),
                        display(n)
                    ),
                    *pos,
                ));
            }
        }
        for (p, required, tunnel) in &params {
            if *required && !tunnel && !passed.iter().any(|(n, t, _)| n == p && !t) {
                return Err(self.err(
                    "XTSE0690",
                    format!("the required parameter ${} is not given", display(p)),
                    e.pos,
                ));
            }
        }
        Ok(())
    }

    fn is_global(&self, e: &XslElement) -> bool {
        self.s
            .declarations
            .iter()
            .any(|d| std::ptr::eq(&d.element, e))
    }

    fn template_name(&self, t: &XslElement) -> Name {
        name(t, "name").unwrap_or_default()
    }
}

/// The decimal digit value of `c`, for the Unicode decimal digits.
fn char_digit_value(c: char) -> Option<u32> {
    // Every Unicode Nd block is ten consecutive code points starting at a
    // zero; these are the zeros.
    const ZEROS: &[u32] = &[
        0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66,
        0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
        0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
        0xFF10, 0x104A0, 0x11066, 0x110F0, 0x11136, 0x111D0, 0x112F0, 0x11450, 0x114D0, 0x11650,
        0x116C0, 0x11730, 0x118E0, 0x16A60, 0x16B50, 0x1D7CE, 0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6,
        0x1E950,
    ];
    let c = c as u32;
    ZEROS
        .iter()
        .find(|z| (**z..**z + 10).contains(&c))
        .map(|z| c - z)
}

/// Whether `m` names an output method: one of the methods of the
/// serialization specification, or a name in a namespace (section 26).
fn is_method(m: &str) -> bool {
    use crate::xpath::is_ncname;
    if matches!(m, "xml" | "html" | "xhtml" | "text" | "json" | "adaptive") {
        return true;
    }
    if let Some(rest) = m.strip_prefix("Q{") {
        return rest
            .split_once('}')
            .is_some_and(|(uri, local)| !uri.is_empty() && is_ncname(local));
    }
    m.split_once(':')
        .is_some_and(|(p, l)| is_ncname(p) && is_ncname(l))
}
