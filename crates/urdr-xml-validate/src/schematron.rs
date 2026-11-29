//! ISO Schematron (ISO/IEC 19757-3, 2020 edition), package SA-12.
//!
//! A Schematron schema is a list of rules written in XPath. Each rule
//! names the nodes it applies to (its *context*, such as `tei:ref`) and
//! holds checks: an `assert` complains when its test is false ("every
//! `@target` points at an existing `@xml:id`"), a `report` speaks up when
//! its test is true. Rules sit in *patterns*; within a pattern, a node is
//! checked by the first rule whose context matches it. *Phases* pick which
//! patterns run. The result is an SVRL report (Schematron Validation
//! Report Language) listing what fired and what failed.
//!
//! XPath runs through [`crate::xpath::XPathCompiler`], which the query
//! engine implements (SA-09), so this module never depends on it. Every
//! query binding (`xslt`, `xslt2`, `xslt3`, `xpath2`, `xpath3`,
//! `xpath31`) runs on that XPath; the parts that need XSLT itself
//! (`xsl:key`, `xsl:function`, `xsl:copy-of`) fail with an error naming
//! the construct until the XSLT track provides them (decision
//! `schematron-xslt-parts`).
//!
//! What is supported is listed in `docs/xml/validation.md`.

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Write as _};
use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKind, QName, Sequence};
use urdr_xml_parse::uri::{has_scheme, resolve_reference};

use crate::rng::Resolver;
use crate::xpath::{CompiledXPath, XPathCompiler, XPathLanguage, XPathStaticContext};

/// The ISO Schematron namespace.
pub const SCH_NAMESPACE: &str = "http://purl.oclc.org/dsdl/schematron";
/// The SVRL namespace.
pub const SVRL_NAMESPACE: &str = "http://purl.oclc.org/dsdl/svrl";
const XSL_NAMESPACE: &str = "http://www.w3.org/1999/XSL/Transform";

/// An error in a Schematron schema, or in running one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    /// What is wrong.
    pub message: String,
    /// Where: the schema element's path, or the rule and node, when known.
    pub location: Option<String>,
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.location {
            Some(l) => write!(f, "{l}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for SchemaError {}

type R<T> = Result<T, SchemaError>;

fn error(node: Option<&NodeHandle>, message: impl Into<String>) -> SchemaError {
    SchemaError {
        message: message.into(),
        location: node.map(element_path),
    }
}

/// A compiled Schematron schema.
#[derive(Debug)]
pub struct Schema {
    title: Option<String>,
    schema_version: Option<String>,
    binding: String,
    namespaces: Vec<(String, String)>,
    default_phase: Option<String>,
    lets: Vec<Let>,
    phases: Vec<Phase>,
    patterns: Vec<Pattern>,
    diagnostics: HashMap<String, Diagnostic>,
    properties: HashMap<String, Property>,
}

#[derive(Debug)]
struct Let {
    name: QName,
    value: LetValue,
}

/// A variable's value: an expression, or (without `value`) the let
/// element's own content. A schema is read by every thread that
/// validates against it, so the nodes are in the form that crosses
/// threads.
#[derive(Debug)]
enum LetValue {
    Expr(Arc<dyn CompiledXPath>),
    Nodes(Vec<urdr_xdm::SentNode>),
}

#[derive(Debug)]
struct Phase {
    id: String,
    active: Vec<String>,
    lets: Vec<Let>,
}

#[derive(Debug)]
struct Pattern {
    id: Option<String>,
    name: Option<String>,
    /// The `documents` expression: the pattern runs on the documents it
    /// names instead of the one being validated.
    documents: Option<Arc<dyn CompiledXPath>>,
    lets: Vec<Let>,
    rules: Vec<Rule>,
}

#[derive(Debug)]
struct Rule {
    id: Option<String>,
    context_text: String,
    /// The context as an expression that, run from the document node,
    /// selects every node the rule applies to.
    context: Arc<dyn CompiledXPath>,
    /// The local names the context can match, when it can only match
    /// elements or attributes of those names ([`context_names`]): a rule
    /// whose names the document does not use is not run at all.
    names: Option<Vec<NodeName>>,
    role: Option<String>,
    flag: Option<String>,
    lets: Vec<Let>,
    checks: Vec<Check>,
}

/// Whether a check is an `assert` or a `report`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    /// Fails when its test is false.
    Assert,
    /// Fires when its test is true.
    Report,
}

#[derive(Debug)]
struct Check {
    kind: CheckKind,
    id: Option<String>,
    test_text: String,
    test: Arc<dyn CompiledXPath>,
    role: Option<String>,
    flag: Option<String>,
    see: Option<String>,
    lang: Option<String>,
    subject: Option<Arc<dyn CompiledXPath>>,
    message: Vec<Part>,
    diagnostics: Vec<String>,
    properties: Vec<String>,
}

#[derive(Debug)]
struct Diagnostic {
    lang: Option<String>,
    content: Vec<Part>,
}

#[derive(Debug)]
struct Property {
    role: Option<String>,
    scheme: Option<String>,
    content: Vec<Part>,
}

/// A piece of a message: text, `value-of` or `name`.
#[derive(Debug)]
enum Part {
    Text(String),
    ValueOf(Arc<dyn CompiledXPath>),
    Name(Option<Arc<dyn CompiledXPath>>),
}

// ---- reading ----

fn is_sch(node: &NodeHandle, local: &str) -> bool {
    node.kind() == NodeKind::Element
        && node
            .name()
            .is_some_and(|n| n.namespace() == Some(SCH_NAMESPACE) && n.local_name() == local)
}

fn sch_name(node: &NodeHandle) -> Option<String> {
    node.name()
        .filter(|n| n.namespace() == Some(SCH_NAMESPACE))
        .map(|n| n.local_name().to_owned())
}

fn attr(node: &NodeHandle, name: &str) -> Option<String> {
    node.attributes()
        .find(|a| {
            a.name()
                .is_some_and(|n| n.namespace().is_none() && n.local_name() == name)
        })
        .map(|a| a.string_value())
}

fn xml_lang(node: &NodeHandle) -> Option<String> {
    node.attributes()
        .find(|a| {
            a.name().is_some_and(|n| {
                n.namespace() == Some(urdr_xdm::XML_NAMESPACE) && n.local_name() == "lang"
            })
        })
        .map(|a| a.string_value())
}

fn elements(node: &NodeHandle) -> impl Iterator<Item = NodeHandle> + '_ {
    node.children().filter(|c| c.kind() == NodeKind::Element)
}

fn xslt_error(node: &NodeHandle) -> Option<SchemaError> {
    let n = node.name()?;
    (n.namespace() == Some(XSL_NAMESPACE)).then(|| {
        error(
            Some(node),
            format!(
                "xsl:{} needs XSLT, which Schematron in Urdr does not run yet \
                 (decision schematron-xslt-parts)",
                n.local_name()
            ),
        )
    })
}

/// The path of an element in its document, for messages.
fn element_path(node: &NodeHandle) -> String {
    let mut steps = Vec::new();
    let mut n = Some(node.clone());
    while let Some(x) = n {
        if x.kind() == NodeKind::Element {
            steps.push(
                x.name()
                    .map(|q| q.local_name().to_owned())
                    .unwrap_or_default(),
            );
        }
        n = x.parent();
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

/// Replaces `$name` by the parameter's value in an abstract pattern's
/// expressions; longer names first, so `$ab` is not read as `$a` then `b`.
fn substitute(text: &str, params: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut rest = text;
    'outer: while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        for (name, value) in params {
            if let Some(tail) = after.strip_prefix(name.as_str())
                && !tail
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                out.push_str(value);
                rest = tail;
                continue 'outer;
            }
        }
        out.push('$');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The most `extends` one rule may pull in, so that a rule extending
/// itself through other files ends with an error.
const MAX_EXTENDS: usize = 1000;

/// Reads a schema, with its `include`s found through `resolver`.
struct Reader<'a> {
    compiler: &'a dyn XPathCompiler,
    resolver: &'a dyn Resolver,
    language: XPathLanguage,
    /// Whether the binding is an XSLT one, where `current()` is the node
    /// a rule is checking.
    xslt: bool,
    namespaces: Vec<(String, String)>,
    base: Option<String>,
    /// Abstract patterns by id.
    abstract_patterns: HashMap<String, NodeHandle>,
    /// URIs being included, to find loops.
    open: Vec<String>,
}

/// A pattern to read: the element, the element its rules come from (the
/// abstract pattern for an instance), its parameters and its content.
struct PatternSource {
    node: NodeHandle,
    params: Vec<(String, String)>,
    children: Vec<NodeHandle>,
}

/// Loads a Schematron schema from its `sch:schema` element (or the
/// document holding it). `compiler` compiles its XPath; `resolver` finds
/// the documents `sch:include` and `sch:extends` name.
///
/// Variables follow the rules of SchXslt and the 2016 edition (decision
/// `schematron-variables`): those of the schema, of the phase that runs
/// and of the patterns are global, and no two of them may share a name,
/// except that a phase's variable may replace one of the schema's; a
/// rule's variables are local to the rule.
///
/// # Errors
/// [`SchemaError`] when the schema is not correct, names an unknown query
/// binding, uses an XSLT-only construct, or holds an XPath expression with
/// a static error.
pub fn load(
    schema: &NodeHandle,
    compiler: &dyn XPathCompiler,
    resolver: &dyn Resolver,
) -> Result<Schema, SchemaError> {
    let root = match schema.kind() {
        NodeKind::Document => elements(schema)
            .next()
            .ok_or_else(|| error(None, "the document has no element"))?,
        _ => schema.clone(),
    };
    if !is_sch(&root, "schema") {
        return Err(error(
            Some(&root),
            "expected an ISO Schematron sch:schema element",
        ));
    }
    let binding = attr(&root, "queryBinding").unwrap_or_else(|| "xslt".to_owned());
    let mut r = Reader::new(compiler, resolver, &root, &binding)?;
    let children = r.expand(&root)?;
    r.read_schema(&root, &children, binding.trim().to_lowercase())
}

/// Loads the Schematron rules embedded in a RELAX NG schema, as TEI and
/// other ODD-generated schemas carry them: every `sch:ns`, `sch:pattern`,
/// `sch:let`, `sch:phase`, `sch:diagnostics` and `sch:properties`
/// anywhere in the grammar, read as one schema with the `xslt2` binding
/// (or the `queryBinding` of an `sch:schema` element, if the grammar holds
/// one). Rules in grammars the schema includes are not collected.
///
/// # Errors
/// As [`load`].
pub fn load_embedded(
    rng: &NodeHandle,
    compiler: &dyn XPathCompiler,
    resolver: &dyn Resolver,
) -> Result<Schema, SchemaError> {
    fn gather(node: &NodeHandle, out: &mut Vec<NodeHandle>, binding: &mut Option<String>) {
        for c in elements(node) {
            match sch_name(&c).as_deref() {
                Some("ns" | "pattern" | "let" | "phase" | "diagnostics" | "properties") => {
                    out.push(c);
                }
                Some("schema") => {
                    if binding.is_none() {
                        *binding = attr(&c, "queryBinding");
                    }
                    gather(&c, out, binding);
                }
                Some(_) => {}
                None => gather(&c, out, binding),
            }
        }
    }
    let root = match rng.kind() {
        NodeKind::Document => elements(rng)
            .next()
            .ok_or_else(|| error(None, "the document has no element"))?,
        _ => rng.clone(),
    };
    let mut children = Vec::new();
    let mut binding = None;
    gather(&root, &mut children, &mut binding);
    let binding = binding.unwrap_or_else(|| "xslt2".to_owned());
    let mut r = Reader::new(compiler, resolver, &root, &binding)?;
    r.read_schema(&root, &children, binding.trim().to_lowercase())
}

/// Fails when a name is used twice in one list of variables.
fn no_duplicates(lets: &[NodeHandle], taken: &mut HashSet<String>, what: &str) -> R<()> {
    for l in lets {
        if let Some(n) = attr(l, "name")
            && !taken.insert(n.trim().to_owned())
        {
            return Err(error(
                Some(l),
                format!("the variable '{}' is defined twice {what}", n.trim()),
            ));
        }
    }
    Ok(())
}

fn let_elements(children: &[NodeHandle]) -> Vec<NodeHandle> {
    children
        .iter()
        .filter(|c| is_sch(c, "let"))
        .cloned()
        .collect()
}

impl<'a> Reader<'a> {
    fn new(
        compiler: &'a dyn XPathCompiler,
        resolver: &'a dyn Resolver,
        root: &NodeHandle,
        binding: &str,
    ) -> R<Self> {
        let language = match binding.trim().to_lowercase().as_str() {
            // XPath 1.0 runs as XPath 2.0, which is close to a superset.
            "xpath" | "xpath2" => XPathLanguage::XPath20,
            "xpath3" => XPathLanguage::XPath30,
            // The XSLT bindings run as XPath 3.1: XSLT's own functions
            // that schemas use, such as `generate-id`, joined the XPath
            // function library in 3.0. `current()` is handled here.
            "xslt" | "xslt2" | "xslt3" | "xpath31" => XPathLanguage::XPath31,
            other => {
                return Err(error(
                    Some(root),
                    format!("the query binding '{other}' is not supported"),
                ));
            }
        };
        Ok(Reader {
            compiler,
            resolver,
            language,
            xslt: binding.trim().to_lowercase().starts_with("xslt"),
            namespaces: Vec::new(),
            base: root.tree().base_uri(root.key()).map(|b| b.to_string()),
            abstract_patterns: HashMap::new(),
            open: Vec::new(),
        })
    }

    /// The children of an element, with each `sch:include` replaced by
    /// the element it names, itself expanded.
    fn expand(&mut self, node: &NodeHandle) -> R<Vec<NodeHandle>> {
        let mut out = Vec::new();
        for c in elements(node) {
            if is_sch(&c, "include") {
                let target = self.fetch(&c)?;
                if is_sch(&target, "include") {
                    out.extend(self.expand_one(&target)?);
                } else {
                    out.push(target);
                }
                self.open.pop();
            } else {
                out.push(c);
            }
        }
        Ok(out)
    }

    /// An included `sch:include`: what it names, in turn.
    fn expand_one(&mut self, include: &NodeHandle) -> R<Vec<NodeHandle>> {
        let target = self.fetch(include)?;
        let out = if is_sch(&target, "include") {
            self.expand_one(&target)?
        } else {
            vec![target]
        };
        self.open.pop();
        Ok(out)
    }

    /// The element an `href` names; the URI is pushed on the loop stack.
    fn fetch(&mut self, node: &NodeHandle) -> R<NodeHandle> {
        let href = attr(node, "href").ok_or_else(|| error(Some(node), "include needs an href"))?;
        let (href, fragment) = match href.split_once('#') {
            Some((h, f)) => (h.to_owned(), Some(f.to_owned())),
            None => (href, None),
        };
        let base = node
            .tree()
            .base_uri(node.key())
            .map(|b| b.to_string())
            .or_else(|| self.base.clone());
        let uri = if has_scheme(&href) {
            href.clone()
        } else {
            base.as_deref()
                .and_then(|b| resolve_reference(&href, b))
                .ok_or_else(|| error(Some(node), format!("cannot resolve '{href}'")))?
        };
        if self.open.contains(&uri) {
            return Err(error(Some(node), format!("'{uri}' includes itself")));
        }
        let doc = self
            .resolver
            .resolve(&uri)
            .map_err(|e| error(Some(node), format!("'{uri}': {e}")))?
            .ok_or_else(|| error(Some(node), format!("'{uri}' was not found")))?;
        let el = match doc.kind() {
            NodeKind::Document => elements(&doc)
                .next()
                .ok_or_else(|| error(Some(node), format!("'{uri}' has no element")))?,
            _ => doc,
        };
        let el = match fragment {
            Some(id) => find_by_id(&el, &id)
                .ok_or_else(|| error(Some(node), format!("'{uri}' has no element '{id}'")))?,
            None => el,
        };
        self.open.push(uri);
        Ok(el)
    }

    fn compile(
        &self,
        expr: &str,
        node: &NodeHandle,
        variables: &[QName],
    ) -> R<Arc<dyn CompiledXPath>> {
        let (text, current) = if self.xslt {
            replace_current(expr)
        } else {
            (expr.to_owned(), false)
        };
        let mut variables = variables.to_vec();
        if current {
            variables.push(current_variable());
        }
        let ctx = XPathStaticContext {
            namespaces: self.namespaces.clone(),
            default_element_namespace: None,
            base_uri: self.base.clone(),
            variables,
        };
        let compiled = self
            .compiler
            .compile(&text, self.language, &ctx)
            .map_err(|e| error(Some(node), format!("in '{expr}': {e}")))?;
        Ok(if current {
            Arc::new(WithCurrent(compiled))
        } else {
            compiled
        })
    }

    /// Compiles `sch:let` elements; each may use `vars` and the lets
    /// before it, and is added to `vars`.
    fn lets(
        &self,
        lets: &[NodeHandle],
        vars: &mut Vec<QName>,
        params: &[(String, String)],
    ) -> R<Vec<Let>> {
        let mut out = Vec::new();
        for l in lets {
            let name = attr(l, "name").ok_or_else(|| error(Some(l), "let needs a name"))?;
            let value = match attr(l, "value") {
                Some(v) => LetValue::Expr(self.compile(&substitute(&v, params), l, vars)?),
                None => {
                    if let Some(e) = elements(l).find_map(|c| xslt_error(&c)) {
                        return Err(e);
                    }
                    LetValue::Nodes(l.children().map(|c| c.to_sent()).collect())
                }
            };
            let q = QName::new(None, None, name.trim());
            vars.push(q.clone());
            out.push(Let { name: q, value });
        }
        Ok(out)
    }

    fn pattern_source(&self, node: &NodeHandle) -> R<PatternSource> {
        let Some(base) = attr(node, "is-a") else {
            return Ok(PatternSource {
                node: node.clone(),
                params: Vec::new(),
                children: Vec::new(),
            });
        };
        let abs = self
            .abstract_patterns
            .get(&base)
            .cloned()
            .ok_or_else(|| error(Some(node), format!("no abstract pattern '{base}'")))?;
        let mut params: Vec<(String, String)> = elements(node)
            .filter(|p| is_sch(p, "param"))
            .filter_map(|p| Some((attr(&p, "name")?, attr(&p, "value")?)))
            .collect();
        params.sort_by_key(|p| std::cmp::Reverse(p.0.len()));
        Ok(PatternSource {
            node: abs,
            params,
            children: Vec::new(),
        })
    }

    fn read_schema(
        &mut self,
        root: &NodeHandle,
        children: &[NodeHandle],
        binding: String,
    ) -> R<Schema> {
        // Namespaces first: every expression may use them.
        for c in children {
            if is_sch(c, "ns") {
                let prefix =
                    attr(c, "prefix").ok_or_else(|| error(Some(c), "ns needs a prefix"))?;
                let uri = attr(c, "uri").ok_or_else(|| error(Some(c), "ns needs a uri"))?;
                self.namespaces.push((prefix, uri));
            }
            if let Some(e) = xslt_error(c) {
                return Err(e);
            }
        }
        for c in children {
            if is_sch(c, "pattern")
                && attr(c, "abstract").as_deref() == Some("true")
                && let Some(id) = attr(c, "id")
            {
                self.abstract_patterns.insert(id, c.clone());
            }
        }
        // The patterns and their content, to know every global name.
        let mut sources = Vec::new();
        for c in children.iter().filter(|c| is_sch(c, "pattern")) {
            if attr(c, "abstract").as_deref() == Some("true") {
                continue;
            }
            let mut s = self.pattern_source(c)?;
            s.children = self.expand(&s.node)?;
            sources.push((c.clone(), s));
        }
        let schema_lets = let_elements(children);
        let mut globals = HashSet::new();
        no_duplicates(&schema_lets, &mut globals, "in the schema")?;
        for (_, s) in &sources {
            let mut own = HashSet::new();
            let lets = let_elements(&s.children);
            no_duplicates(&lets, &mut own, "in one pattern")?;
            no_duplicates(&lets, &mut globals, "among the global variables")?;
        }
        let mut phase_sources = Vec::new();
        for c in children.iter().filter(|c| is_sch(c, "phase")) {
            let pc = self.expand(c)?;
            let lets = let_elements(&pc);
            no_duplicates(&lets, &mut HashSet::new(), "in one phase")?;
            phase_sources.push((c.clone(), pc));
        }
        // Every global name, for every expression: schema, phases, patterns.
        let mut global_vars: Vec<QName> = Vec::new();
        let mut add_names = |lets: &[NodeHandle]| {
            for l in lets {
                if let Some(n) = attr(l, "name") {
                    global_vars.push(QName::new(None, None, n.trim()));
                }
            }
        };
        add_names(&schema_lets);
        for (_, pc) in &phase_sources {
            add_names(&let_elements(pc));
        }
        for (_, s) in &sources {
            add_names(&let_elements(&s.children));
        }

        let lets = self.lets(&schema_lets, &mut global_vars.clone(), &[])?;
        let mut phases = Vec::new();
        for (c, pc) in &phase_sources {
            let id = attr(c, "id").ok_or_else(|| error(Some(c), "a phase needs an id"))?;
            let plets = self.lets(&let_elements(pc), &mut global_vars.clone(), &[])?;
            let active = pc
                .iter()
                .filter(|a| is_sch(a, "active"))
                .filter_map(|a| attr(a, "pattern"))
                .collect();
            phases.push(Phase {
                id,
                active,
                lets: plets,
            });
        }
        let mut diagnostics = HashMap::new();
        let mut properties = HashMap::new();
        for c in children {
            if is_sch(c, "diagnostics") {
                for d in self.expand(c)?.iter().filter(|d| is_sch(d, "diagnostic")) {
                    let id =
                        attr(d, "id").ok_or_else(|| error(Some(d), "a diagnostic needs an id"))?;
                    let diagnostic = Diagnostic {
                        lang: xml_lang(d),
                        content: self.message(d, &global_vars, &[])?,
                    };
                    diagnostics.insert(id, diagnostic);
                }
            }
            if is_sch(c, "properties") {
                for p in self.expand(c)?.iter().filter(|p| is_sch(p, "property")) {
                    let id =
                        attr(p, "id").ok_or_else(|| error(Some(p), "a property needs an id"))?;
                    let property = Property {
                        role: attr(p, "role"),
                        scheme: attr(p, "scheme"),
                        content: self.message(p, &global_vars, &[])?,
                    };
                    properties.insert(id, property);
                }
            }
        }
        let mut patterns = Vec::new();
        for (node, source) in &sources {
            patterns.push(self.pattern(node, source, &global_vars)?);
        }
        for ph in &phases {
            for a in &ph.active {
                if !patterns.iter().any(|p| p.id.as_deref() == Some(a.as_str())) {
                    return Err(error(
                        Some(root),
                        format!("phase '{}' activates the unknown pattern '{a}'", ph.id),
                    ));
                }
            }
        }
        let default_phase = attr(root, "defaultPhase");
        if let Some(d) = &default_phase
            && d != "#ALL"
            && !phases.iter().any(|p| p.id == *d)
        {
            return Err(error(
                Some(root),
                format!("the default phase '{d}' is not defined"),
            ));
        }
        Ok(Schema {
            title: children
                .iter()
                .find(|c| is_sch(c, "title"))
                .map(|t| normalize(&t.string_value())),
            schema_version: attr(root, "schemaVersion"),
            binding,
            namespaces: std::mem::take(&mut self.namespaces),
            default_phase,
            lets,
            phases,
            patterns,
            diagnostics,
            properties,
        })
    }

    fn pattern(
        &mut self,
        node: &NodeHandle,
        source: &PatternSource,
        global_vars: &[QName],
    ) -> R<Pattern> {
        let params = &source.params;
        let children = &source.children;
        let lets = self.lets(&let_elements(children), &mut global_vars.to_vec(), params)?;
        let documents = match attr(node, "documents").or_else(|| attr(&source.node, "documents")) {
            Some(d) => Some(self.compile(&substitute(&d, params), node, global_vars)?),
            None => None,
        };
        // Abstract rules may be extended only from the same pattern.
        let mut abstract_rules = HashMap::new();
        for r in children.iter().filter(|c| is_sch(c, "rule")) {
            if attr(r, "abstract").as_deref() == Some("true") {
                let id =
                    attr(r, "id").ok_or_else(|| error(Some(r), "an abstract rule needs an id"))?;
                abstract_rules.insert(id, r.clone());
            }
        }
        let mut rules = Vec::new();
        for r in children.iter().filter(|c| is_sch(c, "rule")) {
            if attr(r, "abstract").as_deref() == Some("true") {
                continue;
            }
            rules.push(self.rule(r, global_vars, params, &abstract_rules)?);
        }
        let name = children
            .iter()
            .find(|c| is_sch(c, "title"))
            .map(|t| normalize(&t.string_value()));
        Ok(Pattern {
            id: attr(node, "id"),
            name,
            documents,
            lets,
            rules,
        })
    }

    fn rule(
        &mut self,
        node: &NodeHandle,
        outer_vars: &[QName],
        params: &[(String, String)],
        abstract_rules: &HashMap<String, NodeHandle>,
    ) -> R<Rule> {
        let context_text = attr(node, "context")
            .map(|c| substitute(&c, params))
            .ok_or_else(|| error(Some(node), "a rule needs a context"))?;
        let context = self.compile(&context_expression(&context_text), node, outer_vars)?;
        let names = context_names(&context_text);
        // The rule's own content, then that of the rules it extends.
        let mut content = self.expand(node)?;
        let mut extended = 0;
        let mut i = 0;
        while i < content.len() {
            if is_sch(&content[i], "extends") {
                extended += 1;
                if extended > MAX_EXTENDS {
                    return Err(error(Some(node), "the rule extends itself"));
                }
                let ext = content.remove(i);
                let target = match attr(&ext, "rule") {
                    Some(id) => abstract_rules.get(&id).cloned().ok_or_else(|| {
                        error(
                            Some(&ext),
                            format!("no abstract rule '{id}' in this pattern"),
                        )
                    })?,
                    None => {
                        let t = self.fetch(&ext)?;
                        self.open.pop();
                        t
                    }
                };
                let inner = self.expand(&target)?;
                for (k, c) in inner.into_iter().enumerate() {
                    content.insert(i + k, c);
                }
                continue;
            }
            i += 1;
        }
        let rule_lets = let_elements(&content);
        no_duplicates(&rule_lets, &mut HashSet::new(), "in one rule")?;
        let mut vars = outer_vars.to_vec();
        let lets = self.lets(&rule_lets, &mut vars, params)?;
        let mut checks = Vec::new();
        for c in &content {
            let kind = match sch_name(c).as_deref() {
                Some("assert") => CheckKind::Assert,
                Some("report") => CheckKind::Report,
                _ => continue,
            };
            let test_text = attr(c, "test")
                .map(|t| substitute(&t, params))
                .ok_or_else(|| error(Some(c), "assert and report need a test"))?;
            let test = self.compile(&test_text, c, &vars)?;
            let subject = match attr(c, "subject") {
                Some(s) => Some(self.compile(&substitute(&s, params), c, &vars)?),
                None => None,
            };
            let list = |name: &str| {
                attr(c, name)
                    .map(|v| v.split_whitespace().map(str::to_owned).collect())
                    .unwrap_or_default()
            };
            checks.push(Check {
                kind,
                id: attr(c, "id"),
                test_text,
                test,
                role: attr(c, "role"),
                flag: attr(c, "flag"),
                see: attr(c, "see"),
                lang: xml_lang(c),
                subject,
                message: self.message(c, &vars, params)?,
                diagnostics: list("diagnostics"),
                properties: list("properties"),
            });
        }
        Ok(Rule {
            id: attr(node, "id"),
            context_text,
            context,
            names,
            role: attr(node, "role"),
            flag: attr(node, "flag"),
            lets,
            checks,
        })
    }

    /// The text of an assert, report, diagnostic or property, with its
    /// `value-of` and `name` elements.
    fn message(
        &self,
        node: &NodeHandle,
        vars: &[QName],
        params: &[(String, String)],
    ) -> R<Vec<Part>> {
        let mut out = Vec::new();
        for c in node.children() {
            match c.kind() {
                NodeKind::Text => out.push(Part::Text(c.string_value())),
                NodeKind::Element => match sch_name(&c).as_deref() {
                    Some("value-of") => {
                        let s = attr(&c, "select")
                            .ok_or_else(|| error(Some(&c), "value-of needs a select"))?;
                        out.push(Part::ValueOf(self.compile(
                            &substitute(&s, params),
                            &c,
                            vars,
                        )?));
                    }
                    Some("name") => {
                        let p = match attr(&c, "path") {
                            Some(p) => Some(self.compile(&substitute(&p, params), &c, vars)?),
                            None => None,
                        };
                        out.push(Part::Name(p));
                    }
                    Some("emph" | "dir" | "span") => {
                        out.extend(self.message(&c, vars, params)?);
                    }
                    _ => {
                        if let Some(e) = xslt_error(&c) {
                            return Err(e);
                        }
                        out.push(Part::Text(c.string_value()));
                    }
                },
                _ => {}
            }
        }
        Ok(out)
    }
}

/// The variable that stands for XSLT's `current()`.
fn current_variable() -> QName {
    QName::new(None, None, "urdr-schematron-current")
}

/// Replaces each call `current()` (outside string literals and comments)
/// by the variable [`current_variable`]; says whether there was one.
/// XSLT's `current()` is the node the rule is checking, which is the
/// context item the expression starts with.
fn replace_current(expr: &str) -> (String, bool) {
    let chars: Vec<char> = expr.chars().collect();
    let mut out = String::with_capacity(expr.len());
    let mut found = false;
    let mut i = 0;
    let mut comment = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if comment > 0 {
            if c == '(' && chars.get(i + 1) == Some(&':') {
                comment += 1;
                out.push_str("(:");
                i += 2;
            } else if c == ':' && chars.get(i + 1) == Some(&')') {
                comment -= 1;
                out.push_str(":)");
                i += 2;
            } else {
                out.push(c);
                i += 1;
            }
            continue;
        }
        if c == '(' && chars.get(i + 1) == Some(&':') {
            comment = 1;
            out.push_str("(:");
            i += 2;
            continue;
        }
        if c == '"' || c == '\'' {
            // A literal runs to the next quote of its kind; a doubled
            // quote stays inside it.
            out.push(c);
            i += 1;
            while i < chars.len() {
                out.push(chars[i]);
                if chars[i] == c {
                    if chars.get(i + 1) == Some(&c) {
                        out.push(c);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':');
        if c == 'c' && (i == 0 || !name_char(chars[i - 1]) && chars[i - 1] != '$') {
            let rest: String = chars[i..].iter().take(7).collect();
            if rest == "current" {
                let mut j = i + 7;
                if !chars.get(j).is_some_and(|&c| name_char(c)) {
                    while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                        j += 1;
                    }
                    if chars.get(j) == Some(&'(') {
                        let mut k = j + 1;
                        while chars.get(k).is_some_and(|c| c.is_whitespace()) {
                            k += 1;
                        }
                        if chars.get(k) == Some(&')') {
                            out.push('$');
                            out.push_str(current_variable().local_name());
                            found = true;
                            i = k + 1;
                            continue;
                        }
                    }
                }
            }
        }
        out.push(c);
        i += 1;
    }
    (out, found)
}

/// An expression that uses `current()`: the variable is bound to the
/// context item on each run.
#[derive(Debug)]
struct WithCurrent(Arc<dyn CompiledXPath>);

impl WithCurrent {
    fn bind(context: Option<&Item>, variables: &[(QName, Sequence)]) -> Vec<(QName, Sequence)> {
        let mut v = variables.to_vec();
        v.push((
            current_variable(),
            context
                .cloned()
                .map(Sequence::one)
                .unwrap_or_else(Sequence::empty),
        ));
        v
    }
}

impl CompiledXPath for WithCurrent {
    fn evaluate(
        &self,
        context_item: Option<&Item>,
        variables: &[(QName, Sequence)],
    ) -> Result<Sequence, crate::xpath::XPathError> {
        self.0
            .evaluate(context_item, &Self::bind(context_item, variables))
    }

    fn evaluate_boolean(
        &self,
        context_item: Option<&Item>,
        variables: &[(QName, Sequence)],
    ) -> Result<bool, crate::xpath::XPathError> {
        self.0
            .evaluate_boolean(context_item, &Self::bind(context_item, variables))
    }
}

fn find_by_id(node: &NodeHandle, id: &str) -> Option<NodeHandle> {
    if attr(node, "id").as_deref() == Some(id) {
        return Some(node.clone());
    }
    elements(node).find_map(|c| find_by_id(&c, id))
}

/// The expression that selects, from the document node, every node a rule
/// context (an XSLT pattern) matches. `//(pattern)` runs the pattern from
/// every node and so is right for any pattern, `/` and absolute paths
/// included; a single absolute path is run once, as it is.
fn context_expression(pattern: &str) -> String {
    let p = pattern.trim();
    if p.starts_with('/') && !p.contains('|') {
        p.to_owned()
    } else {
        format!("//({p})")
    }
}

/// The local name of an element or attribute a rule context ends on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NodeName {
    Element(String),
    Attribute(String),
}

/// The local names of the nodes the rule context `pattern` can match, when
/// every one of its alternatives ends on a name test (`tei:p`,
/// `tei:l//tei:p[@n]`, `@target`, `(tei:a | tei:b)[@x]`); `None` when
/// any could match other nodes (`tei:*`, `node()`, `/`, a variable, a
/// function). The namespace is left out, so the names are a superset of
/// what matches: a node of another name can never match, so a rule whose
/// names a document does not use selects nothing there.
fn context_names(pattern: &str) -> Option<Vec<NodeName>> {
    if pattern.contains("(:") {
        return None;
    }
    let mut out = Vec::new();
    for alt in split_top(pattern, '|') {
        out.extend(alternative_names(alt.trim())?);
    }
    (!out.is_empty()).then_some(out)
}

/// `text` split at `sep` where it stands outside brackets, parentheses
/// and quotes.
fn split_top(text: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut quote, mut start) = (0i32, None, 0);
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth -= 1,
            (None, c) if c == sep && depth == 0 => {
                parts.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// The names one alternative of a pattern can match (see [`context_names`]).
fn alternative_names(alt: &str) -> Option<Vec<NodeName>> {
    // A parenthesised union, with predicates after it: its alternatives.
    if alt.starts_with('(') {
        let close = matching_paren(alt)?;
        let rest = alt[close + 1..].trim();
        if rest.is_empty() || rest.starts_with('[') && split_top(rest, '/').len() == 1 {
            return context_names(&alt[1..close]);
        }
    }
    // The last step decides what the alternative matches; the steps before
    // it and the predicates only narrow that down.
    let step = split_top(alt, '/').pop()?.trim();
    // The node test: the step up to its predicates.
    let test = step[..step.find('[').unwrap_or(step.len())].trim();
    let (attribute, name) = if let Some(n) = test.strip_prefix('@') {
        (true, n)
    } else if let Some(n) = test.strip_prefix("attribute::") {
        (true, n)
    } else if let Some(n) = ["child::", "self::", "descendant::", "descendant-or-self::"]
        .iter()
        .find_map(|axis| test.strip_prefix(axis))
    {
        (false, n)
    } else {
        (false, test)
    };
    let local = name.rsplit_once(':').map_or(
        name,
        |(prefix, local)| {
            if is_ncname(prefix) { local } else { "" }
        },
    );
    if !is_ncname(local) || name.matches(':').count() > 1 {
        return None;
    }
    let local = local.to_owned();
    Some(vec![if attribute {
        NodeName::Attribute(local)
    } else {
        NodeName::Element(local)
    }])
}

/// The index of the parenthesis that closes the one `text` starts with.
fn matching_paren(text: &str) -> Option<usize> {
    let (mut depth, mut quote) = (0i32, None);
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => {
                depth -= 1;
                if depth == 0 {
                    return (c == ')').then_some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// The local names of the elements and attributes in `nodes`.
#[derive(Default)]
struct Present {
    elements: HashSet<String>,
    attributes: HashSet<String>,
}

impl Present {
    fn of(nodes: &[NodeHandle]) -> Self {
        let mut p = Self::default();
        for n in nodes {
            let Some(name) = n.name() else { continue };
            let set = match n.kind() {
                NodeKind::Element => &mut p.elements,
                NodeKind::Attribute => &mut p.attributes,
                _ => continue,
            };
            if !set.contains(name.local_name()) {
                set.insert(name.local_name().to_owned());
            }
        }
        p
    }

    /// Whether a rule whose context can only match `names` may match here.
    fn may_match(&self, names: Option<&[NodeName]>) -> bool {
        names.is_none_or(|names| {
            names.iter().any(|n| match n {
                NodeName::Element(l) => self.elements.contains(l),
                NodeName::Attribute(l) => self.attributes.contains(l),
            })
        })
    }
}

fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---- running ----

/// Options for one validation.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The phase to run: a phase id, `#ALL`, or `None` (or `#DEFAULT`)
    /// for the schema's default phase.
    pub phase: Option<String>,
}

/// One message of a report: a failed assert or a successful report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Whether it is a failed assert or a successful report.
    pub kind: CheckKind,
    /// The test as written.
    pub test: String,
    /// The path of the node (or of the `subject`), in the form
    /// `/Q{uri}local[1]/@Q{}name`.
    pub location: String,
    /// The check's `id`, `role`, `flag` and `see`.
    pub id: Option<String>,
    /// The check's role, such as `warning`.
    pub role: Option<String>,
    /// The check's flag.
    pub flag: Option<String>,
    /// The check's `see` URI.
    pub see: Option<String>,
    /// The check's `xml:lang`.
    pub lang: Option<String>,
    /// The message text, whitespace normalized.
    pub text: String,
    /// The diagnostics it names.
    pub diagnostics: Vec<DiagnosticReference>,
    /// The properties it names.
    pub properties: Vec<PropertyReference>,
}

/// A diagnostic a message names, with its text for the node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticReference {
    /// The diagnostic's id.
    pub id: String,
    /// The diagnostic's `xml:lang`.
    pub lang: Option<String>,
    /// Its text, whitespace normalized.
    pub text: String,
}

/// A property a message names, with its text for the node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyReference {
    /// The property's id.
    pub id: String,
    /// The property's role.
    pub role: Option<String>,
    /// The property's scheme.
    pub scheme: Option<String>,
    /// Its text, whitespace normalized.
    pub text: String,
}

/// One entry of a report, in the order of SVRL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A pattern that ran: its id and title.
    ActivePattern {
        /// The pattern's id.
        id: Option<String>,
        /// The pattern's title.
        name: Option<String>,
    },
    /// A rule that applied to a node.
    FiredRule {
        /// The rule's context as written.
        context: String,
        /// The rule's id.
        id: Option<String>,
        /// The rule's role.
        role: Option<String>,
        /// The rule's flag.
        flag: Option<String>,
    },
    /// A failed assert or a successful report.
    Message(Message),
}

/// The result of running a Schematron schema on a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The schema's title.
    pub title: Option<String>,
    /// The phase that ran (`#ALL` when every pattern ran).
    pub phase: String,
    /// The schema's version.
    pub schema_version: Option<String>,
    /// The namespaces the schema declares, for the SVRL output.
    pub namespaces: Vec<(String, String)>,
    /// Everything that happened, in order.
    pub entries: Vec<Entry>,
}

impl Report {
    /// The failed asserts and successful reports.
    pub fn messages(&self) -> impl Iterator<Item = &Message> {
        self.entries.iter().filter_map(|e| match e {
            Entry::Message(m) => Some(m),
            _ => None,
        })
    }

    /// Whether the document passes: no failed assert and no successful
    /// report, except those whose role marks them as advice (`warning`,
    /// `warn`, `info`, `information`, `nonfatal`, case ignored; decision
    /// `schematron-validity`).
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.messages().any(|m| {
            !m.role.as_deref().is_some_and(|r| {
                matches!(
                    r.trim().to_ascii_lowercase().as_str(),
                    "warning" | "warn" | "info" | "information" | "nonfatal"
                )
            })
        })
    }

    /// The report as SVRL, an XML document.
    #[must_use]
    pub fn to_svrl(&self) -> String {
        let mut out = String::new();
        let _ = write!(
            out,
            "<svrl:schematron-output xmlns:svrl=\"{SVRL_NAMESPACE}\""
        );
        if let Some(t) = &self.title {
            let _ = write!(out, " title=\"{}\"", esc(t));
        }
        let _ = write!(out, " phase=\"{}\"", esc(&self.phase));
        if let Some(v) = &self.schema_version {
            let _ = write!(out, " schemaVersion=\"{}\"", esc(v));
        }
        out.push('>');
        for (p, u) in &self.namespaces {
            let _ = write!(
                out,
                "<svrl:ns-prefix-in-attribute-values prefix=\"{}\" uri=\"{}\"/>",
                esc(p),
                esc(u)
            );
        }
        for e in &self.entries {
            match e {
                Entry::ActivePattern { id, name } => {
                    out.push_str("<svrl:active-pattern");
                    opt(&mut out, "id", id.as_deref());
                    opt(&mut out, "name", name.as_deref());
                    out.push_str("/>");
                }
                Entry::FiredRule {
                    context,
                    id,
                    role,
                    flag,
                } => {
                    let _ = write!(out, "<svrl:fired-rule context=\"{}\"", esc(context));
                    opt(&mut out, "id", id.as_deref());
                    opt(&mut out, "role", role.as_deref());
                    opt(&mut out, "flag", flag.as_deref());
                    out.push_str("/>");
                }
                Entry::Message(m) => {
                    let el = match m.kind {
                        CheckKind::Assert => "svrl:failed-assert",
                        CheckKind::Report => "svrl:successful-report",
                    };
                    let _ = write!(
                        out,
                        "<{el} test=\"{}\" location=\"{}\"",
                        esc(&m.test),
                        esc(&m.location)
                    );
                    opt(&mut out, "id", m.id.as_deref());
                    opt(&mut out, "role", m.role.as_deref());
                    opt(&mut out, "flag", m.flag.as_deref());
                    opt(&mut out, "see", m.see.as_deref());
                    out.push('>');
                    for d in &m.diagnostics {
                        let _ = write!(
                            out,
                            "<svrl:diagnostic-reference diagnostic=\"{}\">",
                            esc(&d.id)
                        );
                        svrl_text(&mut out, d.lang.as_deref(), &d.text);
                        out.push_str("</svrl:diagnostic-reference>");
                    }
                    for p in &m.properties {
                        let _ = write!(out, "<svrl:property-reference property=\"{}\"", esc(&p.id));
                        opt(&mut out, "role", p.role.as_deref());
                        opt(&mut out, "scheme", p.scheme.as_deref());
                        out.push('>');
                        svrl_text(&mut out, None, &p.text);
                        out.push_str("</svrl:property-reference>");
                    }
                    svrl_text(&mut out, m.lang.as_deref(), &m.text);
                    let _ = write!(out, "</{el}>");
                }
            }
        }
        out.push_str("</svrl:schematron-output>");
        out
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
    }
    o
}

fn svrl_text(out: &mut String, lang: Option<&str>, text: &str) {
    out.push_str("<svrl:text");
    opt(out, "xml:lang", lang);
    let _ = write!(out, ">{}</svrl:text>", esc(text));
}

fn opt(out: &mut String, name: &str, value: Option<&str>) {
    if let Some(v) = value {
        let _ = write!(out, " {name}=\"{}\"", esc(v));
    }
}

/// The SVRL location of a node: `/Q{uri}local[n]` steps, `@Q{uri}local`
/// for attributes, `text()[n]` and the like for other nodes.
#[must_use]
pub fn location(node: &NodeHandle) -> String {
    let mut steps = Vec::new();
    let mut n = Some(node.clone());
    while let Some(x) = n {
        let parent = x.parent();
        let pos = |same: &dyn Fn(&NodeHandle) -> bool| {
            parent
                .as_ref()
                .map(|p| {
                    p.children()
                        .take_while(|c| *c != x)
                        .filter(|c| same(c))
                        .count()
                        + 1
                })
                .unwrap_or(1)
        };
        match x.kind() {
            NodeKind::Document => {}
            NodeKind::Element => {
                let name = x.name();
                let i = pos(&|c: &NodeHandle| c.kind() == NodeKind::Element && c.name() == name);
                let (ns, local) = name
                    .as_ref()
                    .map(|q| {
                        (
                            q.namespace().unwrap_or("").to_owned(),
                            q.local_name().to_owned(),
                        )
                    })
                    .unwrap_or_default();
                steps.push(format!("Q{{{ns}}}{local}[{i}]"));
            }
            NodeKind::Attribute => {
                let (ns, local) = x
                    .name()
                    .map(|q| {
                        (
                            q.namespace().unwrap_or("").to_owned(),
                            q.local_name().to_owned(),
                        )
                    })
                    .unwrap_or_default();
                steps.push(format!("@Q{{{ns}}}{local}"));
            }
            NodeKind::Text => {
                let i = pos(&|c: &NodeHandle| c.kind() == NodeKind::Text);
                steps.push(format!("text()[{i}]"));
            }
            NodeKind::Comment => {
                let i = pos(&|c: &NodeHandle| c.kind() == NodeKind::Comment);
                steps.push(format!("comment()[{i}]"));
            }
            NodeKind::ProcessingInstruction => {
                let i = pos(&|c: &NodeHandle| c.kind() == NodeKind::ProcessingInstruction);
                steps.push(format!("processing-instruction()[{i}]"));
            }
            NodeKind::Namespace => steps.push("namespace::*".to_owned()),
        }
        n = parent;
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

/// The nodes of a document in document order: each node, then its
/// attributes, then its children.
fn document_order(node: &NodeHandle, out: &mut Vec<NodeHandle>) {
    out.push(node.clone());
    out.extend(node.attributes());
    for c in node.children() {
        document_order(&c, out);
    }
}

fn string_of(seq: &Sequence) -> String {
    seq.iter()
        .map(|i| match i {
            Item::Node(n) => n.string_value(),
            Item::Atomic(a) => urdr_xsd_types::to_string(a),
            _ => String::new(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn lexical_name(node: &NodeHandle) -> String {
    node.name()
        .map(|n| match n.prefix() {
            Some(p) if !p.is_empty() => format!("{p}:{}", n.local_name()),
            _ => n.local_name().to_owned(),
        })
        .unwrap_or_default()
}

type Bindings = Vec<(QName, Sequence)>;

/// Binds `lets` in order. `at` gives the context's location, for an
/// error only: working it out costs a walk over the node's preceding
/// siblings, at every level.
fn bind(lets: &[Let], context: &Item, vars: &mut Bindings, at: &dyn Fn() -> String) -> R<()> {
    for l in lets {
        let v = match &l.value {
            LetValue::Expr(e) => e.evaluate(Some(context), vars).map_err(|e| SchemaError {
                message: format!("let ${}: {e}", l.name.local_name()),
                location: Some(at()),
            })?,
            LetValue::Nodes(n) => n.iter().map(|n| Item::Node(n.to_local())).collect(),
        };
        vars.push((l.name.clone(), v));
    }
    Ok(())
}

impl Schema {
    /// The query binding, lower case (`xslt` when the schema names none).
    #[must_use]
    pub fn query_binding(&self) -> &str {
        &self.binding
    }

    /// The ids of the schema's phases.
    pub fn phases(&self) -> impl Iterator<Item = &str> {
        self.phases.iter().map(|p| p.id.as_str())
    }

    fn text(&self, parts: &[Part], context: &Item, vars: &Bindings, at: &str) -> R<String> {
        let mut s = String::new();
        for p in parts {
            match p {
                Part::Text(t) => s.push_str(t),
                Part::ValueOf(e) => {
                    let v = e.evaluate(Some(context), vars).map_err(|e| SchemaError {
                        message: format!("value-of: {e}"),
                        location: Some(at.to_owned()),
                    })?;
                    s.push_str(&string_of(&v));
                }
                // Without `path`, the name of the context node; with it,
                // the value of the expression, as SchXslt and the 2016
                // edition (5.4.6) have it.
                Part::Name(None) => {
                    if let Item::Node(n) = context {
                        s.push_str(&lexical_name(n));
                    }
                }
                Part::Name(Some(e)) => {
                    let v = e.evaluate(Some(context), vars).map_err(|e| SchemaError {
                        message: format!("name: {e}"),
                        location: Some(at.to_owned()),
                    })?;
                    s.push_str(&string_of(&v));
                }
            }
        }
        Ok(normalize(&s))
    }
}

/// Runs a Schematron schema on a document (or the document of `node`).
/// Patterns with a `documents` expression find nothing; use
/// [`validate_with`] to give them a resolver.
///
/// # Errors
/// As [`validate_with`].
pub fn validate(
    schema: &Schema,
    node: &NodeHandle,
    options: &Options,
) -> Result<Report, SchemaError> {
    validate_with(schema, node, options, &crate::rng::NoResources)
}

/// Runs a Schematron schema on a document (or the document of `node`);
/// `resolver` finds the documents a pattern's `documents` expression
/// names, relative to the base URI of the document.
///
/// # Errors
/// [`SchemaError`] when the phase does not exist, a document cannot be
/// found, or an XPath expression fails at run time (a dynamic error such
/// as `FORG0001`), naming the expression and the node.
pub fn validate_with(
    schema: &Schema,
    node: &NodeHandle,
    options: &Options,
    resolver: &dyn Resolver,
) -> Result<Report, SchemaError> {
    let root = node.root();
    let phase_id = match options.phase.as_deref() {
        None | Some("#DEFAULT") => schema
            .default_phase
            .clone()
            .unwrap_or_else(|| "#ALL".into()),
        Some(p) => p.to_owned(),
    };
    let phase = if phase_id == "#ALL" {
        None
    } else {
        Some(
            schema
                .phases
                .iter()
                .find(|p| p.id == phase_id)
                .ok_or_else(|| error(None, format!("the schema has no phase '{phase_id}'")))?,
        )
    };
    let active: Vec<&Pattern> = schema
        .patterns
        .iter()
        .filter(|pattern| {
            phase.is_none_or(|p| pattern.id.as_ref().is_some_and(|id| p.active.contains(id)))
        })
        .collect();
    // Global variables: the schema's, the phase's, the active patterns'.
    let root_item = Item::Node(root.clone());
    let mut vars: Bindings = Vec::new();
    bind(&schema.lets, &root_item, &mut vars, &|| "/".to_owned())?;
    if let Some(p) = phase {
        bind(&p.lets, &root_item, &mut vars, &|| "/".to_owned())?;
    }
    for pattern in &active {
        bind(&pattern.lets, &root_item, &mut vars, &|| "/".to_owned())?;
    }
    let mut run = Run {
        schema,
        vars,
        entries: Vec::new(),
    };
    let mut nodes = Vec::new();
    document_order(&root, &mut nodes);
    let present = Present::of(&nodes);
    for pattern in active {
        run.entries.push(Entry::ActivePattern {
            id: pattern.id.clone(),
            name: pattern.name.clone(),
        });
        match &pattern.documents {
            None => run.pattern(pattern, &root, &nodes, &present)?,
            Some(d) => {
                let uris = d
                    .evaluate(Some(&root_item), &run.vars)
                    .map_err(|e| SchemaError {
                        message: format!("documents: {e}"),
                        location: None,
                    })?;
                let base = root.tree().base_uri(root.key()).map(|b| b.to_string());
                for u in uris.iter() {
                    let href = string_of(&Sequence::one(u.clone()));
                    let uri = if has_scheme(&href) {
                        href.clone()
                    } else {
                        base.as_deref()
                            .and_then(|b| resolve_reference(&href, b))
                            .ok_or_else(|| error(None, format!("cannot resolve '{href}'")))?
                    };
                    let doc = resolver
                        .resolve(&uri)
                        .map_err(|e| error(None, format!("'{uri}': {e}")))?
                        .ok_or_else(|| error(None, format!("'{uri}' was not found")))?;
                    let doc = doc.root();
                    let mut doc_nodes = Vec::new();
                    document_order(&doc, &mut doc_nodes);
                    let doc_present = Present::of(&doc_nodes);
                    run.pattern(pattern, &doc, &doc_nodes, &doc_present)?;
                }
            }
        }
    }
    Ok(Report {
        title: schema.title.clone(),
        phase: phase_id,
        schema_version: schema.schema_version.clone(),
        namespaces: schema.namespaces.clone(),
        entries: run.entries,
    })
}

struct Run<'a> {
    schema: &'a Schema,
    vars: Bindings,
    entries: Vec<Entry>,
}

impl Run<'_> {
    /// Runs one pattern on the document `root`, whose nodes are `nodes`.
    fn pattern(
        &mut self,
        pattern: &Pattern,
        root: &NodeHandle,
        nodes: &[NodeHandle],
        present: &Present,
    ) -> R<()> {
        let root_item = Item::Node(root.clone());
        // The nodes each rule's context matches, from the document node.
        // A context is an expression run over the whole document, so a
        // rule that cannot match any name the document uses is skipped.
        let mut matched: Vec<HashSet<NodeHandle>> = Vec::new();
        for rule in &pattern.rules {
            if !present.may_match(rule.names.as_deref()) {
                matched.push(HashSet::new());
                continue;
            }
            let seq = rule
                .context
                .evaluate(Some(&root_item), &self.vars)
                .map_err(|e| SchemaError {
                    message: format!("rule context '{}': {e}", rule.context_text),
                    location: None,
                })?;
            matched.push(
                seq.iter()
                    .filter_map(|i| match i {
                        Item::Node(n) => Some(n.clone()),
                        _ => None,
                    })
                    .collect(),
            );
        }
        if matched.iter().all(HashSet::is_empty) {
            return Ok(());
        }
        for n in nodes {
            let Some(r) = matched.iter().position(|m| m.contains(n)) else {
                continue;
            };
            self.rule(&pattern.rules[r], n)?;
        }
        Ok(())
    }

    fn rule(&mut self, rule: &Rule, n: &NodeHandle) -> R<()> {
        let schema = self.schema;
        // The location goes into a message or an error only. Most rules
        // report nothing, and working it out counts the node's preceding
        // siblings at every level, which over a document with thousands
        // of sibling elements made the check grow with the square of
        // its size.
        let at = std::cell::OnceCell::new();
        let at = || at.get_or_init(|| location(n)).clone();
        self.entries.push(Entry::FiredRule {
            context: rule.context_text.clone(),
            id: rule.id.clone(),
            role: rule.role.clone(),
            flag: rule.flag.clone(),
        });
        let item = Item::Node(n.clone());
        let mut vars = self.vars.clone();
        bind(&rule.lets, &item, &mut vars, &at)?;
        for check in &rule.checks {
            let t = check
                .test
                .evaluate_boolean(Some(&item), &vars)
                .map_err(|e| SchemaError {
                    message: format!("test '{}': {e}", check.test_text),
                    location: Some(at()),
                })?;
            let fires = match check.kind {
                CheckKind::Assert => !t,
                CheckKind::Report => t,
            };
            if !fires {
                continue;
            }
            let at = at();
            let location = match &check.subject {
                Some(s) => match s.evaluate(Some(&item), &vars) {
                    Ok(v) => match v.get(0) {
                        Some(Item::Node(x)) => self::location(x),
                        _ => at.clone(),
                    },
                    Err(_) => at.clone(),
                },
                None => at.clone(),
            };
            let mut diagnostics = Vec::new();
            for d in &check.diagnostics {
                let diagnostic = schema.diagnostics.get(d).ok_or_else(|| SchemaError {
                    message: format!("no diagnostic '{d}'"),
                    location: None,
                })?;
                diagnostics.push(DiagnosticReference {
                    id: d.clone(),
                    lang: diagnostic.lang.clone(),
                    text: schema.text(&diagnostic.content, &item, &vars, &at)?,
                });
            }
            let mut properties = Vec::new();
            for p in &check.properties {
                let prop = schema.properties.get(p).ok_or_else(|| SchemaError {
                    message: format!("no property '{p}'"),
                    location: None,
                })?;
                properties.push(PropertyReference {
                    id: p.clone(),
                    role: prop.role.clone(),
                    scheme: prop.scheme.clone(),
                    text: schema.text(&prop.content, &item, &vars, &at)?,
                });
            }
            self.entries.push(Entry::Message(Message {
                kind: check.kind,
                test: check.test_text.clone(),
                location,
                id: check.id.clone(),
                role: check.role.clone(),
                flag: check.flag.clone(),
                see: check.see.clone(),
                lang: check.lang.clone(),
                text: schema.text(&check.message, &item, &vars, &at)?,
                diagnostics,
                properties,
            }));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_become_expressions_from_the_root() {
        assert_eq!(context_expression("tei:div"), "//(tei:div)");
        assert_eq!(context_expression("@target"), "//(@target)");
        assert_eq!(context_expression("/"), "/");
        assert_eq!(context_expression("/TEI"), "/TEI");
        assert_eq!(context_expression("/ | a"), "//(/ | a)");
    }

    #[test]
    fn contexts_name_what_they_can_match() {
        let e = |n: &str| NodeName::Element(n.into());
        let a = |n: &str| NodeName::Attribute(n.into());
        assert_eq!(context_names("tei:span"), Some(vec![e("span")]));
        assert_eq!(context_names("tei:path[@points]"), Some(vec![e("path")]));
        assert_eq!(context_names("tei:rt/@to"), Some(vec![a("to")]));
        assert_eq!(context_names("tei:l//tei:p"), Some(vec![e("p")]));
        assert_eq!(
            context_names("tei:msContents|tei:physDesc | tei:history"),
            Some(vec![e("msContents"), e("physDesc"), e("history")])
        );
        assert_eq!(
            context_names(
                "(tei:constraintSpec|tei:constraintDecl)[ @scheme eq 'schematron'][ .//sch:assert ]"
            ),
            Some(vec![e("constraintSpec"), e("constraintDecl")])
        );
        assert_eq!(
            context_names("( tei:a | tei:b )/tei:listRef/tei:ptr | ( tei:a )/tei:listRef/tei:ref"),
            Some(vec![e("ptr"), e("ref")])
        );
        assert_eq!(
            context_names("tei:model[ not( parent::tei:x ) ][ @predicate ]"),
            Some(vec![e("model")])
        );
        assert_eq!(
            context_names("tei:list[@type='a|b/c']"),
            Some(vec![e("list")])
        );
        assert_eq!(context_names("child::p"), Some(vec![e("p")]));
        assert_eq!(context_names("attribute::xml:id"), Some(vec![a("id")]));
        // Anything that may match other nodes is run as it is.
        for open in [
            "tei:*[@when]",
            "/",
            "/*[ count( //tei:x ) gt 1 ]",
            "*",
            "node()",
            "text()",
            "$v",
            "@*",
            "key('k', 'v')",
            "a (: b :)",
            "parent::p",
            "p |",
        ] {
            assert_eq!(context_names(open), None, "{open}");
        }
    }

    #[test]
    fn current_becomes_a_variable() {
        assert_eq!(
            replace_current("a[. = current()]/b[current ( ) is $x]"),
            (
                "a[. = $urdr-schematron-current]/b[$urdr-schematron-current is $x]".into(),
                true
            )
        );
        assert_eq!(
            replace_current("'current()' (: current() :) my:current() current"),
            (
                "'current()' (: current() :) my:current() current".into(),
                false
            )
        );
    }

    #[test]
    fn parameters_are_substituted_longest_first() {
        let params = vec![
            ("ab".to_owned(), "X".to_owned()),
            ("a".to_owned(), "Y".to_owned()),
        ];
        assert_eq!(substitute("$ab + $a + $abc", &params), "X + Y + $abc");
        assert_eq!(substitute("no params", &params), "no params");
    }
}
