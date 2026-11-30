//! XPath expressions, sequence types and attribute value templates written
//! in a stylesheet.
//!
//! Every expression is parsed with `urdr-xq-syntax`, the parser XQuery
//! uses (invariant 11). Expressions live in different attributes of
//! different modules, so their text is copied into one [`XPathText`]
//! buffer, and each expression is parsed from its own range of it: the
//! spans the parser and, later, the analyzer report are offsets into that
//! buffer, which [`XPathText::pos`] turns back into a place in the
//! stylesheet.
//!
//! Prefixes in a stylesheet are bound by the namespace declarations of the
//! element an expression sits on, and unprefixed element and type names
//! use that element's `xpath-default-namespace`. Both differ from one
//! element to the next, so [`resolve_names`] writes the namespace URI into
//! every name before the expressions are combined into one query.

use std::sync::Arc;

use urdr_xq_syntax::ast::{
    Argument, ArrowTarget, Clause, CompName, DirAttrPart, DirContent, Expr, ExprKind, ItemType,
    KeySpecifier, KindTest, Name, NameTest, NodeTest, Param, SequenceType, SingleType, StepKind,
    StringPart,
};
use urdr_xq_syntax::{Language, ParseOptions, Span, SyntaxError, Version};

use crate::error::{Result, XsltError};
use crate::tree::Pos;

/// The text of every expression of a stylesheet, one after another.
#[derive(Debug, Clone, Default)]
pub struct XPathText {
    text: String,
    /// `(start in text, position in the stylesheet)`, by start.
    regions: Vec<(u32, Pos)>,
    /// The names in scope for the expressions from each start on, by
    /// start ([`XPathText::named`]).
    names: Vec<(u32, NameContext)>,
    /// How many of `regions` `names` covers.
    named: usize,
}

/// Static context of one expression: the namespaces of its element and the
/// stylesheet settings that affect how names are read.
#[derive(Debug, Clone, Default)]
pub struct NameContext {
    /// Namespaces in scope, `(prefix, uri)`; prefix empty for the default
    /// namespace, which XPath does not use.
    pub namespaces: Arc<Vec<(String, String)>>,
    /// `xpath-default-namespace`: for unprefixed element and type names.
    pub default_element_namespace: String,
}

impl NameContext {
    pub(crate) fn lookup(&self, prefix: &str) -> Option<&str> {
        self.namespaces
            .iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.as_str())
            .filter(|u| !u.is_empty())
    }
}

fn options() -> ParseOptions {
    ParseOptions {
        language: Language::XPath,
        version: Version::V3_1,
        xml11: false,
        update: false,
    }
}

fn syntax_error(e: &SyntaxError) -> XsltError {
    XsltError::new(e.code(), e.message().to_owned())
}

impl XPathText {
    /// The whole buffer.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Copies `source`, written at `pos` in the stylesheet, into the buffer
    /// and returns its range.
    pub fn add(&mut self, source: &str, pos: Pos) -> std::ops::Range<usize> {
        // A space keeps expressions apart, so no span covers two of them.
        self.text.push(' ');
        let start = self.text.len();
        self.regions
            .push((u32::try_from(start).unwrap_or(u32::MAX), pos));
        self.text.push_str(source);
        start..self.text.len()
    }

    /// The first offset past the buffer and the space that would follow
    /// it: no span of an expression written in the stylesheet reaches it.
    /// The generator numbers the instructions whose code it marks from
    /// here (`Generated::places`).
    #[must_use]
    pub fn past(&self) -> u32 {
        u32::try_from(self.text.len())
            .unwrap_or(u32::MAX)
            .saturating_add(1)
    }

    /// The place in the stylesheet a span of the buffer comes from. Inside
    /// an attribute the offset is approximate where the attribute uses
    /// character or entity references.
    #[must_use]
    pub fn pos(&self, span: Span) -> Option<Pos> {
        if span.start >= self.past() {
            return None;
        }
        let i = self.regions.partition_point(|(s, _)| *s <= span.start);
        let (start, pos) = self.regions.get(i.checked_sub(1)?)?;
        Some(Pos {
            file: pos.file,
            offset: pos.offset.saturating_add(span.start - start),
        })
    }

    /// Records that the expressions added since the last call are written
    /// where `names` are in scope. An expression whose value is compared
    /// with an `xs:QName` at run time needs them ([`XPathText::names`]).
    pub fn named(&mut self, names: &NameContext) {
        let first = self.regions.get(self.named).map(|(start, _)| *start);
        self.named = self.regions.len();
        let Some(first) = first else { return };
        let same = self.names.last().is_some_and(|(_, last)| {
            Arc::ptr_eq(&last.namespaces, &names.namespaces)
                && last.default_element_namespace == names.default_element_namespace
        });
        if !same {
            self.names.push((first, names.clone()));
        }
    }

    /// The names in scope where the expression at `span` is written, when
    /// it is one of the stylesheet's and [`XPathText::named`] recorded
    /// them.
    #[must_use]
    pub fn names(&self, span: Span) -> Option<&NameContext> {
        if span.start >= self.past() {
            return None;
        }
        let i = self.names.partition_point(|(s, _)| *s <= span.start);
        Some(&self.names.get(i.checked_sub(1)?)?.1)
    }

    /// Parses an expression written at `pos`.
    ///
    /// # Errors
    /// `XPST0003` and the other syntax errors, with the place of the error
    /// in the stylesheet left to the caller via [`XPathText::pos`].
    pub fn expr(&mut self, source: &str, pos: Pos) -> std::result::Result<Expr, (XsltError, Span)> {
        let range = self.add(source, pos);
        urdr_xq_syntax::parse_expr_in(&self.text, range, options())
            .map_err(|e| (syntax_error(&e), e.span()))
    }

    /// The text a span of a parsed expression covers.
    pub(crate) fn slice(&self, span: Span) -> &str {
        self.text
            .get(span.start as usize..span.end as usize)
            .unwrap_or("")
    }

    /// Parses a sequence type written at `pos`.
    ///
    /// # Errors
    /// As [`XPathText::expr`].
    pub fn sequence_type(
        &mut self,
        source: &str,
        pos: Pos,
    ) -> std::result::Result<SequenceType, (XsltError, Span)> {
        let range = self.add(source, pos);
        urdr_xq_syntax::parse_sequence_type_in(&self.text, range, options())
            .map_err(|e| (syntax_error(&e), e.span()))
    }
}

/// A part of an attribute value template.
#[derive(Debug, Clone, PartialEq)]
pub enum AvtPart {
    /// Fixed text, with `{{` and `}}` already undoubled.
    Text(String),
    /// An expression in braces.
    Expr(Expr),
}

/// Splits an attribute value template into text and expression parts
/// (section 5.6.1) and parses the expressions.
///
/// # Errors
/// `XTSE0350` for an unmatched `}` or an unclosed `{`, and syntax errors of
/// the expressions.
pub fn parse_avt(
    xpath: &mut XPathText,
    value: &str,
    pos: Pos,
) -> std::result::Result<Vec<AvtPart>, (XsltError, Span)> {
    let bytes = value.as_bytes();
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    let at = |offset: usize| Pos {
        file: pos.file,
        offset: pos
            .offset
            .saturating_add(u32::try_from(offset).unwrap_or(u32::MAX)),
    };
    let avt_error =
        |code: &str, message: &str| (XsltError::new(code, message.to_owned()), Span::default());
    while i < bytes.len() {
        match bytes[i] {
            b'{' if bytes.get(i + 1) == Some(&b'{') => {
                text.push('{');
                i += 2;
            }
            b'}' if bytes.get(i + 1) == Some(&b'}') => {
                text.push('}');
                i += 2;
            }
            b'}' => {
                return Err(avt_error(
                    "XTSE0370",
                    "a '}' in an attribute value template must be doubled",
                ));
            }
            b'{' => {
                let end = expression_end(value, i + 1).ok_or_else(|| {
                    avt_error(
                        "XTSE0350",
                        "an attribute value template has an unclosed '{'",
                    )
                })?;
                if !text.is_empty() {
                    parts.push(AvtPart::Text(std::mem::take(&mut text)));
                }
                let inner = &value[i + 1..end];
                // An empty expression `{}` (comments only) is allowed in
                // XSLT 3.0 and yields nothing.
                if !inner_is_empty(inner) {
                    parts.push(AvtPart::Expr(xpath.expr(inner, at(i + 1))?));
                }
                i = end + 1;
            }
            _ => {
                let ch_len = value[i..].chars().next().map_or(1, char::len_utf8);
                text.push_str(&value[i..i + ch_len]);
                i += ch_len;
            }
        }
    }
    if !text.is_empty() {
        parts.push(AvtPart::Text(text));
    }
    Ok(parts)
}

/// Whether an expression text holds nothing but whitespace and comments
/// (which nest).
fn inner_is_empty(s: &str) -> bool {
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'(' && b.get(i + 1) == Some(&b':') {
            depth += 1;
            i += 2;
        } else if depth > 0 && b[i] == b':' && b.get(i + 1) == Some(&b')') {
            depth -= 1;
            i += 2;
        } else if depth > 0 || b[i].is_ascii_whitespace() {
            i += 1;
        } else {
            return false;
        }
    }
    depth == 0
}

/// Where the expression starting at `start` ends: the offset of its
/// closing `}`, skipping braces inside string literals, comments and
/// nested braces.
#[must_use]
pub fn expression_end(s: &str, start: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'') => {
                i += 1;
                loop {
                    if i >= b.len() {
                        return None;
                    }
                    if b[i] == q {
                        if b.get(i + 1) == Some(&q) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
            }
            b'(' if b.get(i + 1) == Some(&b':') => {
                let mut nest = 1;
                i += 2;
                while nest > 0 {
                    if i + 1 >= b.len() {
                        return None;
                    }
                    if b[i] == b'(' && b[i + 1] == b':' {
                        nest += 1;
                        i += 2;
                    } else if b[i] == b':' && b[i + 1] == b')' {
                        nest -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// What a name stands for, which decides its default namespace.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Element names and type names: `xpath-default-namespace`.
    ElementOrType,
    /// Attribute names, variables: no namespace.
    NoNamespace,
    /// Function names: unprefixed names are left for the analyzer, which
    /// uses the default function namespace.
    Function,
}

struct Resolver<'a> {
    /// Resolves names when given.
    ctx: Option<&'a NameContext>,
    /// Called on every expression before its operands are visited; it may
    /// replace the expression.
    hook: Option<&'a mut dyn FnMut(&mut Expr) -> R>,
    /// Call the hook on the direct operands of the first expression only,
    /// without going deeper.
    shallow: bool,
    /// How deep the walk is.
    depth: usize,
}

/// Result of visiting an expression: an error with the span it is about.
pub type R = std::result::Result<(), (XsltError, Span)>;

impl Resolver<'_> {
    fn name(&mut self, n: &mut Name, role: Role) -> R {
        let Some(ctx) = self.ctx else { return Ok(()) };
        if n.uri.is_some() {
            return Ok(());
        }
        match &n.prefix {
            Some(p) => match ctx.lookup(p) {
                Some(u) => n.uri = Some(u.to_owned()),
                None if p == "xml" => n.uri = Some(crate::names::XML_NS.to_owned()),
                None => {
                    return Err((
                        XsltError::new(
                            "XPST0081",
                            format!(
                                "namespace prefix '{p}' is not declared{}",
                                crate::names::declare_prefix_advice(p)
                            ),
                        ),
                        n.span,
                    ));
                }
            },
            None => match role {
                Role::ElementOrType => {
                    n.uri = Some(ctx.default_element_namespace.clone());
                }
                Role::NoNamespace => n.uri = Some(String::new()),
                Role::Function => {}
            },
        }
        Ok(())
    }

    fn name_test(&mut self, t: &mut NameTest, role: Role, span: Span) -> R {
        let Some(ctx) = self.ctx else { return Ok(()) };
        match t {
            NameTest::Name(n) => self.name(n, role),
            NameTest::Prefix(p) => {
                let uri = match ctx.lookup(p) {
                    Some(u) => u.to_owned(),
                    None if p == "xml" => crate::names::XML_NS.to_owned(),
                    None => {
                        return Err((
                            XsltError::new(
                                "XPST0081",
                                format!(
                                    "namespace prefix '{p}' is not declared{}",
                                    crate::names::declare_prefix_advice(p)
                                ),
                            ),
                            span,
                        ));
                    }
                };
                *t = NameTest::Uri(uri);
                Ok(())
            }
            NameTest::Any | NameTest::Local(_) | NameTest::Uri(_) => Ok(()),
        }
    }

    fn kind_test(&mut self, k: &mut KindTest, span: Span) -> R {
        match k {
            KindTest::Document(Some(inner)) => self.kind_test(inner, span),
            KindTest::Element { name, ty } => {
                if let Some(n) = name {
                    self.name_test(n, Role::ElementOrType, span)?;
                }
                if let Some((t, _)) = ty {
                    self.name(t, Role::ElementOrType)?;
                }
                Ok(())
            }
            KindTest::Attribute { name, ty } => {
                if let Some(n) = name {
                    self.name_test(n, Role::NoNamespace, span)?;
                }
                if let Some(t) = ty {
                    self.name(t, Role::ElementOrType)?;
                }
                Ok(())
            }
            KindTest::SchemaElement(n) => self.name(n, Role::ElementOrType),
            KindTest::SchemaAttribute(n) => self.name(n, Role::NoNamespace),
            KindTest::Document(None)
            | KindTest::AnyKind
            | KindTest::Pi(_)
            | KindTest::Comment
            | KindTest::Text
            | KindTest::NamespaceNode => Ok(()),
        }
    }

    fn item_type(&mut self, t: &mut ItemType, span: Span) -> R {
        match t {
            ItemType::Kind(k) => self.kind_test(k, span),
            ItemType::Atomic(n) => self.name(n, Role::ElementOrType),
            ItemType::Function { params, ret, .. } => {
                for p in params {
                    self.sequence_type(p, span)?;
                }
                self.sequence_type(ret, span)
            }
            ItemType::Map(n, v) => {
                self.name(n, Role::ElementOrType)?;
                self.sequence_type(v, span)
            }
            ItemType::Array(v) => self.sequence_type(v, span),
            ItemType::AnyItem
            | ItemType::AnyFunction(_)
            | ItemType::AnyMap
            | ItemType::AnyArray => Ok(()),
        }
    }

    fn sequence_type(&mut self, t: &mut SequenceType, span: Span) -> R {
        match t {
            SequenceType::Empty => Ok(()),
            SequenceType::Item(i, _) => self.item_type(i, span),
        }
    }

    fn single_type(&mut self, t: &mut SingleType) -> R {
        self.name(&mut t.name, Role::ElementOrType)
    }

    fn var(&mut self, n: &mut Name) -> R {
        self.name(n, Role::NoNamespace)
    }

    fn args(&mut self, args: &mut [Argument]) -> R {
        for a in args {
            if let Argument::Expr(e) = a {
                self.expr(e)?;
            }
        }
        Ok(())
    }

    fn opt(&mut self, e: &mut Option<Box<Expr>>) -> R {
        match e {
            Some(e) => self.expr(e),
            None => Ok(()),
        }
    }

    fn key(&mut self, k: &mut KeySpecifier) -> R {
        match k {
            KeySpecifier::Expr(e) => self.expr(e),
            KeySpecifier::Name(_) | KeySpecifier::Integer(_) | KeySpecifier::Wildcard => Ok(()),
        }
    }

    fn params(&mut self, params: &mut [Param], span: Span) -> R {
        for p in params {
            self.var(&mut p.name)?;
            if let Some(t) = &mut p.ty {
                self.sequence_type(t, span)?;
            }
        }
        Ok(())
    }

    fn opt_type(&mut self, t: &mut Option<SequenceType>, span: Span) -> R {
        match t {
            Some(t) => self.sequence_type(t, span),
            None => Ok(()),
        }
    }

    #[allow(clippy::too_many_lines)] // One arm per kind of expression.
    fn expr(&mut self, e: &mut Expr) -> R {
        if self.shallow && self.depth == 1 {
            return match self.hook.as_mut() {
                Some(hook) => hook(e),
                None => Ok(()),
            };
        }
        self.depth += 1;
        let r = self.expr_inner(e);
        self.depth -= 1;
        r
    }

    fn expr_inner(&mut self, e: &mut Expr) -> R {
        if !self.shallow
            && let Some(hook) = self.hook.as_mut()
        {
            hook(e)?;
        }
        let span = e.span;
        match &mut e.kind {
            ExprKind::Sequence(items) | ExprKind::SquareArray(items) => {
                for i in items {
                    self.expr(i)?;
                }
                Ok(())
            }
            ExprKind::Literal(_) | ExprKind::ContextItem | ExprKind::DirComment(_) => Ok(()),
            ExprKind::DirPi { .. } => Ok(()),
            ExprKind::VarRef(n) => self.var(n),
            ExprKind::FunctionCall { name, args } => {
                self.name(name, Role::Function)?;
                self.args(args)
            }
            ExprKind::NamedFunctionRef { name, .. } => self.name(name, Role::Function),
            ExprKind::InlineFunction {
                params, ret, body, ..
            } => {
                self.params(params, span)?;
                if let Some(r) = ret {
                    self.sequence_type(r, span)?;
                }
                self.opt(body)
            }
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.expr(k)?;
                    self.expr(v)?;
                }
                Ok(())
            }
            ExprKind::CurlyArray(body)
            | ExprKind::Ordered(body)
            | ExprKind::Unordered(body)
            | ExprKind::CompDocument(body)
            | ExprKind::CompText(body)
            | ExprKind::CompComment(body) => self.opt(body),
            ExprKind::UnaryLookup(k) => self.key(k),
            ExprKind::Lookup { base, key } => {
                self.expr(base)?;
                self.key(key)
            }
            ExprKind::Filter { base, predicate } => {
                self.expr(base)?;
                self.expr(predicate)
            }
            ExprKind::DynamicCall { base, args } => {
                self.expr(base)?;
                self.args(args)
            }
            ExprKind::Path { steps, .. } => {
                for s in steps {
                    match &mut s.kind {
                        StepKind::Axis {
                            axis,
                            test,
                            predicates,
                        } => {
                            match test {
                                NodeTest::Name(n) => {
                                    let role = if matches!(
                                        axis,
                                        urdr_xq_syntax::ast::Axis::Attribute
                                            | urdr_xq_syntax::ast::Axis::Namespace
                                    ) {
                                        Role::NoNamespace
                                    } else {
                                        Role::ElementOrType
                                    };
                                    self.name_test(n, role, s.span)?;
                                }
                                NodeTest::Kind(k) => self.kind_test(k, s.span)?,
                            }
                            for p in predicates {
                                self.expr(p)?;
                            }
                        }
                        StepKind::Expr(inner) => self.expr(inner)?,
                    }
                }
                Ok(())
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs)?;
                self.expr(rhs)
            }
            ExprKind::Unary { expr, .. } => self.expr(expr),
            ExprKind::Arrow { base, target, args } => {
                self.expr(base)?;
                match target {
                    ArrowTarget::Name(n) => self.name(n, Role::Function)?,
                    ArrowTarget::Expr(t) => self.expr(t)?,
                }
                self.args(args)
            }
            ExprKind::InstanceOf(inner, t) | ExprKind::TreatAs(inner, t) => {
                self.expr(inner)?;
                self.sequence_type(t, span)
            }
            ExprKind::CastableAs(inner, t) | ExprKind::CastAs(inner, t) => {
                self.expr(inner)?;
                self.single_type(t)
            }
            ExprKind::If {
                cond,
                then,
                otherwise,
            } => {
                self.expr(cond)?;
                self.expr(then)?;
                self.expr(otherwise)
            }
            ExprKind::Switch {
                operand,
                cases,
                default,
            } => {
                self.expr(operand)?;
                for c in cases {
                    for o in &mut c.operands {
                        self.expr(o)?;
                    }
                    self.expr(&mut c.ret)?;
                }
                self.expr(default)
            }
            ExprKind::Typeswitch {
                operand,
                cases,
                default_var,
                default,
            } => {
                self.expr(operand)?;
                for c in cases {
                    if let Some(v) = &mut c.var {
                        self.var(v)?;
                    }
                    for t in &mut c.types {
                        self.sequence_type(t, span)?;
                    }
                    self.expr(&mut c.ret)?;
                }
                if let Some(v) = default_var {
                    self.var(v)?;
                }
                self.expr(default)
            }
            ExprKind::Quantified {
                bindings,
                satisfies,
                ..
            } => {
                for (v, t, e) in bindings {
                    self.var(v)?;
                    self.opt_type(t, span)?;
                    self.expr(e)?;
                }
                self.expr(satisfies)
            }
            ExprKind::Flwor { clauses, ret } => {
                for c in clauses {
                    self.clause(c, span)?;
                }
                self.expr(ret)
            }
            ExprKind::TryCatch { body, catches } => {
                self.opt(body)?;
                for c in catches {
                    for t in &mut c.tests {
                        self.name_test(t, Role::NoNamespace, span)?;
                    }
                    self.expr(&mut c.body)?;
                }
                Ok(())
            }
            ExprKind::Extension { body, .. } => self.opt(body),
            ExprKind::Validate { body, .. } => self.expr(body),
            ExprKind::FtContains {
                expr,
                selection,
                ignore,
            } => {
                self.expr(expr)?;
                for x in selection.exprs_mut() {
                    self.expr(x)?;
                }
                self.opt(ignore)
            }
            ExprKind::StringConstructor(parts) => {
                for p in parts {
                    if let StringPart::Interpolation(e) = p {
                        self.opt(e)?;
                    }
                }
                Ok(())
            }
            ExprKind::DirElement {
                attributes,
                content,
                ..
            } => {
                for a in attributes {
                    for p in &mut a.value {
                        if let DirAttrPart::Enclosed(e) = p {
                            self.opt(e)?;
                        }
                    }
                }
                for c in content {
                    match c {
                        DirContent::Enclosed(e) => self.opt(e)?,
                        DirContent::Constructor(e) => self.expr(e)?,
                        DirContent::Text(_) | DirContent::Ref(_) | DirContent::CData(_) => {}
                    }
                }
                Ok(())
            }
            ExprKind::CompElement(name, body)
            | ExprKind::CompAttribute(name, body)
            | ExprKind::CompNamespace(name, body)
            | ExprKind::CompPi(name, body) => {
                if let CompName::Expr(n) = name {
                    self.expr(n)?;
                }
                self.opt(body)
            }
            // XPath has no update syntax, and generated code never uses it;
            // walked anyway, so that the walk stays complete.
            ExprKind::Insert {
                source: a,
                target: b,
                ..
            }
            | ExprKind::Replace {
                target: a,
                replacement: b,
                ..
            }
            | ExprKind::Rename { target: a, name: b } => {
                self.expr(a)?;
                self.expr(b)
            }
            ExprKind::Delete { target, .. } => self.expr(target),
            ExprKind::CopyModify {
                bindings,
                modify,
                ret,
            } => {
                for (v, x) in bindings {
                    self.var(v)?;
                    self.expr(x)?;
                }
                self.expr(modify)?;
                self.expr(ret)
            }
            ExprKind::TransformWith { base, modify } => {
                self.expr(base)?;
                self.opt(modify)
            }
            ExprKind::InvokeUpdating { function, args } => {
                self.expr(function)?;
                for a in args {
                    self.expr(a)?;
                }
                Ok(())
            }
        }
    }

    fn clause(&mut self, c: &mut Clause, span: Span) -> R {
        match c {
            Clause::For(bindings) => {
                for b in bindings {
                    self.var(&mut b.var)?;
                    if let Some(p) = &mut b.position {
                        self.var(p)?;
                    }
                    self.opt_type(&mut b.ty, span)?;
                    self.expr(&mut b.expr)?;
                }
                Ok(())
            }
            Clause::Let(bindings) => {
                for b in bindings {
                    self.var(&mut b.var)?;
                    self.opt_type(&mut b.ty, span)?;
                    self.expr(&mut b.expr)?;
                }
                Ok(())
            }
            Clause::Window(w) => {
                self.var(&mut w.var)?;
                self.opt_type(&mut w.ty, span)?;
                self.expr(&mut w.expr)?;
                let mut conds = vec![&mut w.start];
                if let Some((_, end)) = &mut w.end {
                    conds.push(end);
                }
                for c in conds {
                    for v in [
                        &mut c.current,
                        &mut c.position,
                        &mut c.previous,
                        &mut c.next,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        self.var(v)?;
                    }
                    self.expr(&mut c.when)?;
                }
                Ok(())
            }
            Clause::Where(e) => self.expr(e),
            Clause::GroupBy(specs) => {
                for s in specs {
                    self.var(&mut s.var)?;
                    self.opt_type(&mut s.ty, span)?;
                    if let Some(e) = &mut s.expr {
                        self.expr(e)?;
                    }
                }
                Ok(())
            }
            Clause::OrderBy { specs, .. } => {
                for s in specs {
                    self.expr(&mut s.expr)?;
                }
                Ok(())
            }
            Clause::Count(v) => self.var(v),
            Clause::ForScore { binding: b, score } => {
                self.var(&mut b.var)?;
                if let Some(p) = &mut b.position {
                    self.var(p)?;
                }
                self.var(score)?;
                self.opt_type(&mut b.ty, span)?;
                self.expr(&mut b.expr)
            }
            Clause::LetScore { score, expr } => {
                self.var(score)?;
                self.expr(expr)
            }
        }
    }
}

/// Writes the namespace URI into every prefixed name of `e`, and into
/// unprefixed element, type, attribute and variable names, from `ctx`.
/// Unprefixed function names are left to the analyzer.
///
/// # Errors
/// `XPST0081` for an undeclared prefix, with the span of the name.
pub fn resolve_names(e: &mut Expr, ctx: &NameContext) -> R {
    Resolver {
        ctx: Some(ctx),
        hook: None,
        shallow: false,
        depth: 0,
    }
    .expr(e)
}

/// Calls `f` on `e` and on every expression inside it, outermost first.
/// `f` may replace the expression it is given; the replacement's operands
/// are visited next.
///
/// # Errors
/// The first error `f` returns.
pub fn walk_exprs(e: &mut Expr, f: &mut dyn FnMut(&mut Expr) -> R) -> R {
    Resolver {
        ctx: None,
        hook: Some(f),
        shallow: false,
        depth: 0,
    }
    .expr(e)
}

/// Calls `f` on each direct operand of `e` (sub-expressions one level
/// down), without going deeper.
pub fn for_each_operand(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    let mut hook = |x: &mut Expr| {
        f(x);
        Ok(())
    };
    let _ = Resolver {
        ctx: None,
        hook: Some(&mut hook),
        shallow: true,
        depth: 0,
    }
    .expr(e);
}

/// [`resolve_names`] for a sequence type.
///
/// # Errors
/// As [`resolve_names`].
pub fn resolve_type_names(t: &mut SequenceType, ctx: &NameContext, span: Span) -> R {
    Resolver {
        ctx: Some(ctx),
        hook: None,
        shallow: false,
        depth: 0,
    }
    .sequence_type(t, span)
}

/// Resolves a lexical QName or EQName written in an attribute such as
/// `name`, `mode` or `xsl:call-template/@name`. Unprefixed names are in no
/// namespace unless `default` is given.
///
/// # Errors
/// `XTSE0020` if the value is not a QName or EQName, `XTSE0280` if its
/// prefix is not declared.
pub fn resolve_qname(
    value: &str,
    ctx: &NameContext,
    default: Option<&str>,
) -> Result<crate::tree::XName> {
    let v = value.trim();
    if let Some(rest) = v.strip_prefix("Q{") {
        let (uri, local) = rest
            .split_once('}')
            .ok_or_else(|| XsltError::new("XTSE0020", format!("'{v}' is not a valid EQName")))?;
        if !is_ncname(local) {
            return Err(XsltError::new(
                "XTSE0020",
                format!("'{v}' is not a valid EQName"),
            ));
        }
        return Ok(crate::tree::XName {
            uri: uri.to_owned(),
            local: local.to_owned(),
            prefix: None,
        });
    }
    match v.split_once(':') {
        Some((p, l)) => {
            if !is_ncname(p) || !is_ncname(l) {
                return Err(XsltError::new(
                    "XTSE0020",
                    format!("'{v}' is not a valid QName"),
                ));
            }
            let uri = match ctx.lookup(p) {
                Some(u) => u.to_owned(),
                None if p == "xml" => crate::names::XML_NS.to_owned(),
                None => {
                    return Err(XsltError::new(
                        "XTSE0280",
                        format!(
                            "namespace prefix '{p}' is not declared{}",
                            crate::names::declare_prefix_advice(p)
                        ),
                    ));
                }
            };
            Ok(crate::tree::XName {
                uri,
                local: l.to_owned(),
                prefix: Some(p.to_owned()),
            })
        }
        None => {
            if !is_ncname(v) {
                return Err(XsltError::new(
                    "XTSE0020",
                    format!("'{v}' is not a valid QName"),
                ));
            }
            Ok(crate::tree::XName {
                uri: default.unwrap_or_default().to_owned(),
                local: v.to_owned(),
                prefix: None,
            })
        }
    }
}

/// Whether `s` is an NCName.
#[must_use]
pub fn is_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let start = |c: char| {
        c.is_alphabetic()
            || c == '_'
            || matches!(c, '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}' | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
    };
    start(first) && chars.all(|c| {
        start(c)
            || c.is_ascii_digit()
            || matches!(c, '-' | '.' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    fn ctx() -> NameContext {
        NameContext {
            namespaces: Arc::new(vec![("p".into(), "urn:p".into())]),
            default_element_namespace: "urn:d".into(),
        }
    }

    #[test]
    fn positions_map_back() {
        let mut x = XPathText::default();
        let _ = x
            .expr(
                "1",
                Pos {
                    file: 0,
                    offset: 10,
                },
            )
            .unwrap();
        let e = x
            .expr(
                "2 + ",
                Pos {
                    file: 1,
                    offset: 100,
                },
            )
            .unwrap_err();
        let pos = x.pos(e.1).unwrap();
        assert_eq!(pos.file, 1);
        assert!(pos.offset >= 100);
    }

    #[test]
    fn avts() {
        let mut x = XPathText::default();
        let parts = parse_avt(&mut x, "a{{b}}{1 + 2}c{'}'}", Pos::default()).unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], AvtPart::Text("a{b}".into()));
        assert!(matches!(parts[1], AvtPart::Expr(_)));
        assert_eq!(parts[2], AvtPart::Text("c".into()));
        assert!(parse_avt(&mut x, "a}b", Pos::default()).is_err());
        assert!(parse_avt(&mut x, "a{1", Pos::default()).is_err());
        assert_eq!(
            parse_avt(&mut x, "{(:c:)}", Pos::default()).unwrap(),
            vec![]
        );
    }

    #[test]
    fn resolves_names_by_role() {
        let mut x = XPathText::default();
        let mut e = x
            .expr(
                "p:a/@b/c[$p:v instance of xs:integer] ! p:f(.)",
                Pos::default(),
            )
            .unwrap();
        let mut c = ctx();
        Arc::make_mut(&mut c.namespaces).push(("xs".into(), crate::names::XS_NS.into()));
        resolve_names(&mut e, &c).unwrap();
        let printed = format!("{e:?}");
        assert!(printed.contains("urn:d"), "{printed}");
        assert!(printed.contains("urn:p"));
        let mut bad = x.expr("q:a", Pos::default()).unwrap();
        assert_eq!(
            resolve_names(&mut bad, &c).unwrap_err().0.code(),
            "XPST0081"
        );
    }

    #[test]
    fn qnames() {
        let c = ctx();
        assert_eq!(resolve_qname("p:x", &c, None).unwrap().uri, "urn:p");
        assert_eq!(resolve_qname("Q{u}x", &c, None).unwrap().uri, "u");
        assert_eq!(resolve_qname("x", &c, None).unwrap().uri, "");
        assert_eq!(
            resolve_qname("q:x", &c, None).unwrap_err().code(),
            "XTSE0280"
        );
        assert_eq!(
            resolve_qname("1x", &c, None).unwrap_err().code(),
            "XTSE0020"
        );
    }
}
