//! Identity constraints (`xs:unique`, `xs:key`, `xs:keyref`): the XPath
//! subset their selectors and fields are written in (XSD 1.1 §3.11.6.2
//! and §3.11.6.3), and evaluating it on a tree.

use std::sync::Arc;

use urdr_xdm::{AtomicValue, NodeHandle, NodeKind, Payload};

use super::components::Name;

/// A name test: `*`, `prefix:*` or a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameTest {
    /// Any name.
    Any,
    /// Any name in this namespace (empty for none).
    Namespace(Arc<str>),
    /// This name.
    Name(Name),
}

impl NameTest {
    fn matches(&self, name: &Name) -> bool {
        match self {
            NameTest::Any => true,
            NameTest::Namespace(ns) => *name.0 == **ns,
            NameTest::Name(n) => n == name,
        }
    }
}

/// A step of a path: `.` or a child element test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// `.`: the node itself.
    SelfNode,
    /// `child::` (or no axis) and a name test.
    Child(NameTest),
}

/// One path of a selector or field: from the context element, or from it
/// and each of its descendants (`.//`), then each step, and for a field an
/// attribute at the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    /// Whether the path starts with `.//`.
    pub descendants: bool,
    /// The element steps.
    pub steps: Vec<Step>,
    /// A final `@` or `attribute::` step (fields only).
    pub attribute: Option<NameTest>,
}

/// A selector or field: paths joined by `|`.
pub type Paths = Vec<Path>;

/// Parses a selector (`field` false) or field (`field` true) expression.
/// `resolve` gives the namespace of a prefix, the empty prefix being the
/// default namespace for element names (`xpathDefaultNamespace`); unknown
/// prefixes give `None`. `Err` with a message when the expression is not
/// in the subset.
pub(super) fn parse(
    text: &str,
    field: bool,
    resolve: &dyn Fn(&str) -> Option<Arc<str>>,
) -> Result<Paths, String> {
    let tokens = tokens(text)?;
    let mut paths = Vec::new();
    let mut i = 0;
    loop {
        let mut path = Path {
            descendants: false,
            steps: Vec::new(),
            attribute: None,
        };
        if tokens.get(i) == Some(&Token::Dot) && tokens.get(i + 1) == Some(&Token::DoubleSlash) {
            path.descendants = true;
            i += 2;
        }
        loop {
            let step = match tokens.get(i) {
                Some(Token::Dot) => {
                    i += 1;
                    Step::SelfNode
                }
                Some(Token::Child) => {
                    i += 1;
                    Step::Child(name_test(tokens.get(i), resolve, false)?)
                }
                Some(Token::At | Token::Attribute) if field => {
                    i += 1;
                    path.attribute = Some(name_test(tokens.get(i), resolve, true)?);
                    i += 1;
                    break;
                }
                t => Step::Child(name_test(t, resolve, false)?),
            };
            if !matches!(step, Step::SelfNode) {
                i += 1;
            }
            path.steps.push(step);
            if tokens.get(i) == Some(&Token::Slash) {
                i += 1;
                continue;
            }
            break;
        }
        paths.push(path);
        match tokens.get(i) {
            None => return Ok(paths),
            Some(Token::Bar) => i += 1,
            Some(t) => return Err(format!("'{}' is out of place in '{text}'", t.show())),
        }
    }
}

fn name_test(
    token: Option<&Token>,
    resolve: &dyn Fn(&str) -> Option<Arc<str>>,
    attribute: bool,
) -> Result<NameTest, String> {
    let namespace = |prefix: &str| {
        if prefix.is_empty() && attribute {
            return Ok(Arc::from(""));
        }
        resolve(prefix).ok_or_else(|| format!("the prefix '{prefix}' is not declared"))
    };
    match token {
        Some(Token::Star) => Ok(NameTest::Any),
        Some(Token::NamespaceStar(p)) => Ok(NameTest::Namespace(namespace(p)?)),
        Some(Token::Name(p, l)) => Ok(NameTest::Name((namespace(p)?, Arc::from(l.as_str())))),
        Some(t) => Err(format!("a name test is expected, not '{}'", t.show())),
        None => Err("a name test is expected at the end".to_owned()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Dot,
    Slash,
    DoubleSlash,
    Bar,
    At,
    Star,
    Child,
    Attribute,
    /// `prefix:*`.
    NamespaceStar(String),
    /// A QName: prefix (empty for none) and local name.
    Name(String, String),
}

impl Token {
    fn show(&self) -> String {
        match self {
            Token::Dot => ".".into(),
            Token::Slash => "/".into(),
            Token::DoubleSlash => "//".into(),
            Token::Bar => "|".into(),
            Token::At => "@".into(),
            Token::Star => "*".into(),
            Token::Child => "child::".into(),
            Token::Attribute => "attribute::".into(),
            Token::NamespaceStar(p) => format!("{p}:*"),
            Token::Name(p, l) if p.is_empty() => l.clone(),
            Token::Name(p, l) => format!("{p}:{l}"),
        }
    }
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || (!c.is_ascii() && !c.is_whitespace() && !c.is_control())
}

fn is_name_char(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || matches!(c, '-' | '.' | '\u{B7}')
}

/// Splits an expression into tokens; whitespace may separate them.
fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let ncname = |i: &mut usize| -> Option<String> {
        if !chars.get(*i).copied().is_some_and(is_name_start) {
            return None;
        }
        let start = *i;
        while chars.get(*i).copied().is_some_and(is_name_char) {
            *i += 1;
        }
        Some(chars[start..*i].iter().collect())
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\n' | '\r' => i += 1,
            '.' => {
                out.push(Token::Dot);
                i += 1;
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                out.push(Token::DoubleSlash);
                i += 2;
            }
            '/' => {
                out.push(Token::Slash);
                i += 1;
            }
            '|' => {
                out.push(Token::Bar);
                i += 1;
            }
            '@' => {
                out.push(Token::At);
                i += 1;
            }
            '*' => {
                out.push(Token::Star);
                i += 1;
            }
            _ => {
                let Some(first) = ncname(&mut i) else {
                    return Err(format!("'{c}' is not allowed in '{text}'"));
                };
                // An axis: `child` or `attribute`, then `::`.
                let mut j = i;
                while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                    j += 1;
                }
                if chars.get(j) == Some(&':') && chars.get(j + 1) == Some(&':') {
                    out.push(match first.as_str() {
                        "child" => Token::Child,
                        "attribute" => Token::Attribute,
                        _ => return Err(format!("the axis '{first}' is not allowed")),
                    });
                    i = j + 2;
                    continue;
                }
                if chars.get(i) == Some(&':') {
                    i += 1;
                    if chars.get(i) == Some(&'*') {
                        i += 1;
                        out.push(Token::NamespaceStar(first));
                    } else if let Some(local) = ncname(&mut i) {
                        out.push(Token::Name(first, local));
                    } else {
                        return Err(format!("'{first}:' is not a name in '{text}'"));
                    }
                } else {
                    out.push(Token::Name(String::new(), first));
                }
            }
        }
    }
    Ok(out)
}

fn element_name(node: &NodeHandle) -> Name {
    let n = node.name();
    let ns = n.as_ref().and_then(|q| q.namespace()).unwrap_or("");
    let local = n.as_ref().map_or("", |q| q.local_name());
    (Arc::from(ns), Arc::from(local))
}

/// The elements (and, for a field, attributes) the paths select from
/// `context`, in document order, each once. `defaulted` gives the
/// attributes validation adds to an element, as (name, node key) pairs of
/// the validated tree, which a field's attribute step also selects.
pub(super) fn select(
    paths: &Paths,
    context: &NodeHandle,
    defaulted: &dyn Fn(&NodeHandle) -> Vec<(Name, Selected)>,
) -> Vec<Selected> {
    let mut out: Vec<Selected> = Vec::new();
    for path in paths {
        let mut nodes = if path.descendants {
            let mut all = Vec::new();
            let mut stack = vec![context.clone()];
            while let Some(n) = stack.pop() {
                let kids: Vec<NodeHandle> = n
                    .children()
                    .filter(|c| c.kind() == NodeKind::Element)
                    .collect();
                all.push(n);
                stack.extend(kids.into_iter().rev());
            }
            all
        } else {
            vec![context.clone()]
        };
        for step in &path.steps {
            nodes = match step {
                Step::SelfNode => nodes,
                Step::Child(test) => nodes
                    .iter()
                    .flat_map(|n| {
                        n.children()
                            .filter(|c| {
                                c.kind() == NodeKind::Element && test.matches(&element_name(c))
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect(),
            };
        }
        let found: Vec<Selected> = match &path.attribute {
            None => nodes.into_iter().map(Selected::Node).collect(),
            Some(test) => nodes
                .iter()
                .flat_map(|n| {
                    let mut found: Vec<Selected> = n
                        .attributes()
                        .filter(|a| test.matches(&element_name(a)))
                        .map(Selected::Node)
                        .collect();
                    found.extend(
                        defaulted(n)
                            .into_iter()
                            .filter(|(name, _)| test.matches(name))
                            .map(|(_, s)| s),
                    );
                    found
                })
                .collect(),
        };
        for s in found {
            if !out.iter().any(|o| o.same(&s)) {
                out.push(s);
            }
        }
    }
    out
}

/// A node a path selects: one of the tree, or an attribute validation
/// added from a default (its element and its index among those added).
#[derive(Debug, Clone)]
pub(super) enum Selected {
    Node(NodeHandle),
    Defaulted(NodeHandle, usize),
}

impl Selected {
    fn same(&self, other: &Selected) -> bool {
        match (self, other) {
            (Selected::Node(a), Selected::Node(b)) => a.key() == b.key(),
            (Selected::Defaulted(a, i), Selected::Defaulted(b, j)) => a.key() == b.key() && i == j,
            _ => false,
        }
    }
}

/// A string that two equal values always share, to find candidates for
/// equality quickly; values that share it are compared with
/// [`urdr_xsd_types::restriction::equal`].
pub(super) fn fingerprint(values: &[AtomicValue]) -> String {
    let mut out = String::new();
    for v in values {
        out.push_str(v.type_annotation().primitive().local_name());
        out.push('\u{1}');
        match v.payload() {
            Payload::String(s) => out.push_str(s),
            Payload::Boolean(b) => out.push_str(if *b { "1" } else { "0" }),
            Payload::Decimal(d) => {
                let s = d.to_string();
                let s = if s.contains('.') {
                    s.trim_end_matches('0').trim_end_matches('.').to_owned()
                } else {
                    s
                };
                out.push_str(&s);
            }
            Payload::Integer(n) => out.push_str(&n.to_string()),
            Payload::Float(x) if x.is_nan() => out.push_str("NaN"),
            Payload::Float(x) => out.push_str(&(x + 0.0).to_string()),
            Payload::Double(x) if x.is_nan() => out.push_str("NaN"),
            Payload::Double(x) => out.push_str(&(x + 0.0).to_string()),
            Payload::Duration(_) | Payload::DateTime(_) => {}
            Payload::Binary(b) => {
                for byte in b.iter() {
                    out.push_str(&format!("{byte:02x}"));
                }
            }
            Payload::QName(q) => {
                out.push_str(q.namespace().unwrap_or(""));
                out.push('\u{2}');
                out.push_str(q.local_name());
            }
        }
        out.push('\u{3}');
    }
    out
}
