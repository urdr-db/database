//! Prints a syntax tree back to query text.
//!
//! The output is canonical rather than pretty: every operand that is not a
//! primary expression is parenthesized, steps use the full axis syntax and
//! comments are dropped. Parsing the output yields the same tree (apart from
//! spans), which the parser's round-trip tests check.

use std::fmt::Write;

use crate::ast::*;
use crate::lexer::Language;

mod ft;

/// Prints a module.
pub fn print_module(module: &Module, language: Language) -> String {
    let mut p = Printer {
        out: String::new(),
        xquery: language == Language::XQuery,
    };
    p.module(module);
    p.out
}

/// Prints an expression.
pub fn print_expr(expr: &Expr, language: Language) -> String {
    let mut p = Printer {
        out: String::new(),
        xquery: language == Language::XQuery,
    };
    p.expr(expr);
    p.out
}

struct Printer {
    out: String,
    xquery: bool,
}

/// Precedence levels of the XQuery 3.1 grammar, loosest first. An operand
/// is parenthesized only when its own level is looser than its slot needs, so
/// the printed query is never nested deeper than the source had to be.
mod level {
    pub const EXPR_SINGLE: u8 = 1;
    pub const OR: u8 = 2;
    pub const AND: u8 = 3;
    pub const COMPARISON: u8 = 4;
    pub const CONCAT: u8 = 5;
    pub const RANGE: u8 = 6;
    pub const ADDITIVE: u8 = 7;
    pub const MULTIPLICATIVE: u8 = 8;
    pub const UNION: u8 = 9;
    pub const INTERSECT: u8 = 10;
    pub const INSTANCE_OF: u8 = 11;
    pub const TREAT: u8 = 12;
    pub const CASTABLE: u8 = 13;
    pub const CAST: u8 = 14;
    /// `transform with` (XQuery Update Facility 3.0).
    pub const TRANSFORM_WITH: u8 = 15;
    pub const ARROW: u8 = 16;
    pub const UNARY: u8 = 17;
    pub const VALUE: u8 = 18;
    pub const PATH: u8 = 19;
    pub const POSTFIX: u8 = 20;
    pub const PRIMARY: u8 = 21;
}

fn binary_level(op: BinaryOp) -> u8 {
    use BinaryOp::*;
    match op {
        Or => level::OR,
        And => level::AND,
        GenEq | GenNe | GenLt | GenLe | GenGt | GenGe | ValEq | ValNe | ValLt | ValLe | ValGt
        | ValGe | Is | Precedes | Follows => level::COMPARISON,
        Concat => level::CONCAT,
        Range => level::RANGE,
        Add | Sub => level::ADDITIVE,
        Mul | Div | IDiv | Mod => level::MULTIPLICATIVE,
        Union => level::UNION,
        Intersect | Except => level::INTERSECT,
        SimpleMap => level::VALUE,
    }
}

/// The grammar level of an expression as the printer writes it.
fn expr_level(e: &Expr) -> u8 {
    use ExprKind::*;
    match &e.kind {
        Flwor { .. }
        | Quantified { .. }
        | Switch { .. }
        | Typeswitch { .. }
        | If { .. }
        | TryCatch { .. }
        | Insert { .. }
        | Delete { .. }
        | Replace { .. }
        | Rename { .. }
        | CopyModify { .. } => level::EXPR_SINGLE,
        TransformWith { .. } => level::TRANSFORM_WITH,
        Binary { op, .. } => binary_level(*op),
        FtContains { .. } => level::COMPARISON,
        InstanceOf(..) => level::INSTANCE_OF,
        TreatAs(..) => level::TREAT,
        CastableAs(..) => level::CASTABLE,
        CastAs(..) => level::CAST,
        Arrow { .. } => level::ARROW,
        Unary { .. } => level::UNARY,
        Validate { .. } | Extension { .. } => level::VALUE,
        // A lone `/` followed by a name would read as a path step
        // (`/ return`), so it is always parenthesized as an operand.
        Path { root, steps } if steps.is_empty() && *root != PathRoot::Relative => 0,
        Path { .. } => level::PATH,
        Filter { .. } | Lookup { .. } | DynamicCall { .. } => level::POSTFIX,
        _ => level::PRIMARY,
    }
}

impl Printer {
    fn w(&mut self, s: &str) {
        self.out.push_str(s);
    }

    fn string_lit(&mut self, s: &str) {
        self.w("\"");
        for c in s.chars() {
            match c {
                '"' => self.w("\"\""),
                '&' if self.xquery => self.w("&amp;"),
                // XQuery normalizes line ends in string literals, so a
                // line-end character that survived (from a reference) is
                // written as one again.
                '\r' | '\u{85}' | '\u{2028}' if self.xquery => {
                    self.w(&format!("&#x{:X};", u32::from(c)));
                }
                _ => self.out.push(c),
            }
        }
        self.w("\"");
    }

    /// The contents of a `Q{...}` literal; XQuery escapes `&`, `{` and `}`.
    fn braced_uri(&self, uri: &str) -> String {
        if !self.xquery {
            return uri.to_string();
        }
        uri.replace('&', "&amp;")
            .replace('{', "&#x7B;")
            .replace('}', "&#x7D;")
    }

    fn name(&mut self, n: &Name) {
        if let Some(uri) = &n.uri {
            self.w("Q{");
            let escaped = self.braced_uri(uri);
            self.w(&escaped);
            self.w("}");
        } else if let Some(p) = &n.prefix {
            self.w(p);
            self.w(":");
        }
        self.w(&n.local);
    }

    fn literal(&mut self, l: &Literal) {
        match l {
            Literal::Integer(s) | Literal::Decimal(s) | Literal::Double(s) => self.w(s),
            Literal::String(s) => self.string_lit(s),
        }
    }

    // ---- modules ----

    fn module(&mut self, m: &Module) {
        if let Some(v) = &m.version {
            self.w("xquery");
            if let Some(ver) = &v.version {
                self.w(" version ");
                self.string_lit(ver);
            }
            if let Some(enc) = &v.encoding {
                self.w(" encoding ");
                self.string_lit(enc);
            }
            self.w(";\n");
        }
        if let Some(d) = &m.module_decl {
            let _ = write!(self.out, "module namespace {} = ", d.prefix);
            self.string_lit(&d.uri);
            self.w(";\n");
        }
        for d in &m.prolog {
            self.decl(d);
            self.w(";\n");
        }
        if let Some(body) = &m.body {
            self.expr(body);
        }
    }

    fn annotations(&mut self, anns: &[Annotation]) {
        for a in anns {
            self.w("%");
            self.name(&a.name);
            if !a.values.is_empty() {
                self.w("(");
                for (i, v) in a.values.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.literal(v);
                }
                self.w(")");
            }
            self.w(" ");
        }
    }

    fn decl_value(&mut self, external: bool, value: &Option<Expr>) {
        if external {
            self.w(" external");
        }
        if let Some(v) = value {
            self.w(" := ");
            self.child(v);
        }
    }

    fn decl(&mut self, d: &PrologDecl) {
        use PrologDecl::*;
        match d {
            DefaultNamespace { element, uri, .. } => {
                self.w(if *element {
                    "declare default element namespace "
                } else {
                    "declare default function namespace "
                });
                self.string_lit(uri);
            }
            BoundarySpace { preserve, .. } => self.w(if *preserve {
                "declare boundary-space preserve"
            } else {
                "declare boundary-space strip"
            }),
            DefaultCollation { uri, .. } => {
                self.w("declare default collation ");
                self.string_lit(uri);
            }
            BaseUri { uri, .. } => {
                self.w("declare base-uri ");
                self.string_lit(uri);
            }
            Construction { preserve, .. } => self.w(if *preserve {
                "declare construction preserve"
            } else {
                "declare construction strip"
            }),
            OrderingMode { ordered, .. } => self.w(if *ordered {
                "declare ordering ordered"
            } else {
                "declare ordering unordered"
            }),
            EmptyOrder { greatest, .. } => self.w(if *greatest {
                "declare default order empty greatest"
            } else {
                "declare default order empty least"
            }),
            CopyNamespaces {
                preserve, inherit, ..
            } => {
                self.w("declare copy-namespaces ");
                self.w(if *preserve {
                    "preserve, "
                } else {
                    "no-preserve, "
                });
                self.w(if *inherit { "inherit" } else { "no-inherit" });
            }
            DecimalFormat {
                name, properties, ..
            } => {
                match name {
                    Some(n) => {
                        self.w("declare decimal-format ");
                        self.name(n);
                    }
                    None => self.w("declare default decimal-format"),
                }
                for (k, v) in properties {
                    let _ = write!(self.out, " {k} = ");
                    self.string_lit(v);
                }
            }
            Revalidation { mode, .. } => self.w(match mode {
                crate::ast::Revalidation::Strict => "declare revalidation strict",
                crate::ast::Revalidation::Lax => "declare revalidation lax",
                crate::ast::Revalidation::Skip => "declare revalidation skip",
            }),
            Namespace { prefix, uri, .. } => {
                let _ = write!(self.out, "declare namespace {prefix} = ");
                self.string_lit(uri);
            }
            SchemaImport {
                prefix,
                default_element,
                uri,
                locations,
                ..
            } => {
                self.w("import schema ");
                if let Some(p) = prefix {
                    let _ = write!(self.out, "namespace {p} = ");
                } else if *default_element {
                    self.w("default element namespace ");
                }
                self.string_lit(uri);
                self.locations(locations);
            }
            ModuleImport {
                prefix,
                uri,
                locations,
                ..
            } => {
                self.w("import module ");
                if let Some(p) = prefix {
                    let _ = write!(self.out, "namespace {p} = ");
                }
                self.string_lit(uri);
                self.locations(locations);
            }
            ContextItem {
                ty,
                external,
                value,
                ..
            } => {
                self.w("declare context item");
                if let Some(t) = ty {
                    self.w(" as ");
                    self.item_type(t);
                }
                self.decl_value(*external, value);
            }
            Variable {
                annotations,
                name,
                ty,
                external,
                value,
                ..
            } => {
                self.w("declare ");
                self.annotations(annotations);
                self.w("variable $");
                self.name(name);
                self.type_decl(ty);
                self.decl_value(*external, value);
            }
            Function {
                annotations,
                name,
                params,
                ret,
                external,
                body,
                ..
            } => {
                self.w("declare ");
                self.annotations(annotations);
                self.w("function ");
                self.name(name);
                self.params(params);
                self.type_decl(ret);
                if *external {
                    self.w(" external");
                } else {
                    self.w(" ");
                    self.enclosed(body.as_ref());
                }
            }
            FtOption { options, .. } => {
                self.w("declare ft-option");
                self.ft_options(options);
            }
            Option { name, value, .. } => {
                self.w("declare option ");
                self.name(name);
                self.w(" ");
                self.string_lit(value);
            }
        }
    }

    fn locations(&mut self, locations: &[String]) {
        for (i, l) in locations.iter().enumerate() {
            self.w(if i == 0 { " at " } else { ", " });
            self.string_lit(l);
        }
    }

    fn params(&mut self, params: &[Param]) {
        self.w("(");
        for (i, p) in params.iter().enumerate() {
            if i > 0 {
                self.w(", ");
            }
            self.w("$");
            self.name(&p.name);
            self.type_decl(&p.ty);
        }
        self.w(")");
    }

    fn type_decl(&mut self, ty: &Option<SequenceType>) {
        if let Some(t) = ty {
            self.w(" as ");
            self.sequence_type(t);
        }
    }

    fn enclosed(&mut self, body: Option<&Expr>) {
        self.w("{");
        if let Some(b) = body {
            self.expr(b);
        }
        self.w("}");
    }

    fn enclosed_box(&mut self, body: &Option<Box<Expr>>) {
        self.enclosed(body.as_deref());
    }

    // ---- expressions ----

    /// An `ExprSingle` operand.
    fn pragmas(&mut self, pragmas: &[Pragma]) {
        for p in pragmas {
            self.w("(# ");
            self.name(&p.name);
            if !p.contents.is_empty() {
                self.w(" ");
                self.w(&p.contents);
            }
            self.w("#)");
        }
    }

    fn child(&mut self, e: &Expr) {
        self.operand(e, level::EXPR_SINGLE);
    }

    /// An operand in a slot that needs grammar level `min` or tighter.
    fn operand(&mut self, e: &Expr, min: u8) {
        if expr_level(e) >= min {
            self.expr(e);
        } else {
            self.w("(");
            self.expr(e);
            self.w(")");
        }
    }

    fn args(&mut self, args: &[Argument]) {
        self.w("(");
        for (i, a) in args.iter().enumerate() {
            if i > 0 {
                self.w(", ");
            }
            match a {
                Argument::Expr(e) => self.child(e),
                Argument::Placeholder(_) => self.w("?"),
            }
        }
        self.w(")");
    }

    fn key(&mut self, k: &KeySpecifier) {
        match k {
            KeySpecifier::Name(n) | KeySpecifier::Integer(n) => self.w(n),
            KeySpecifier::Wildcard => self.w("*"),
            KeySpecifier::Expr(e) => {
                self.w("(");
                self.expr(e);
                self.w(")");
            }
        }
    }

    fn var(&mut self, n: &Name) {
        self.w("$");
        self.name(n);
    }

    fn expr(&mut self, e: &Expr) {
        use ExprKind::*;
        match &e.kind {
            Sequence(items) => {
                self.w("(");
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.child(x);
                }
                self.w(")");
            }
            Literal(l) => self.literal(l),
            VarRef(n) => self.var(n),
            ContextItem => self.w("."),
            FunctionCall { name, args } => {
                self.name(name);
                self.args(args);
            }
            NamedFunctionRef { name, arity } => {
                self.name(name);
                self.w("#");
                self.w(arity);
            }
            InlineFunction {
                annotations,
                params,
                ret,
                body,
            } => {
                self.annotations(annotations);
                self.w("function");
                self.params(params);
                if let Some(r) = ret {
                    self.w(" as ");
                    self.sequence_type(r);
                }
                self.w(" ");
                self.enclosed_box(body);
            }
            Map(entries) => {
                self.w("map {");
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.child(k);
                    self.w(" : ");
                    self.child(v);
                }
                self.w("}");
            }
            SquareArray(members) => {
                self.w("[");
                for (i, m) in members.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.child(m);
                }
                self.w("]");
            }
            CurlyArray(body) => {
                self.w("array ");
                self.enclosed_box(body);
            }
            UnaryLookup(k) => {
                self.w("?");
                self.key(k);
            }
            Lookup { base, key } => {
                self.operand(base, level::POSTFIX);
                self.w("?");
                self.key(key);
            }
            Filter { base, predicate } => {
                self.operand(base, level::POSTFIX);
                self.w("[");
                self.expr(predicate);
                self.w("]");
            }
            DynamicCall { base, args } => {
                self.operand(base, level::POSTFIX);
                self.args(args);
            }
            Path { root, steps } => {
                match root {
                    PathRoot::Relative => {}
                    PathRoot::Root => self.w("/"),
                    PathRoot::RootDescendants => self.w("//"),
                }
                for (i, s) in steps.iter().enumerate() {
                    if i > 0 {
                        self.w(if s.descendants { "//" } else { "/" });
                    }
                    self.step(s);
                }
            }
            Binary { op, lhs, rhs } => {
                let lvl = binary_level(*op);
                // Comparisons and ranges do not chain; the others associate
                // to the left. The operands of `!` are path expressions.
                let (l, r) = match lvl {
                    level::COMPARISON | level::RANGE => (lvl + 1, lvl + 1),
                    level::VALUE => (level::VALUE, level::PATH),
                    _ => (lvl, lvl + 1),
                };
                // A sequence type would take a following `+` or `*` as its
                // occurrence indicator.
                let l = match lhs.kind {
                    InstanceOf(..) | TreatAs(..) => level::PRIMARY,
                    _ => l,
                };
                self.operand(lhs, l);
                self.w(" ");
                self.w(op.symbol());
                self.w(" ");
                self.operand(rhs, r);
            }
            Unary { negate, expr } => {
                self.w(if *negate { "-" } else { "+" });
                // A unary operand of a unary operator needs no parentheses,
                // which keep the printed form as shallow as the source.
                if matches!(expr.kind, Unary { .. }) {
                    self.w(" ");
                    self.expr(expr);
                } else {
                    self.operand(expr, level::VALUE);
                }
            }
            Arrow { base, target, args } => {
                self.operand(base, level::ARROW);
                self.w(" => ");
                match target {
                    ArrowTarget::Name(n) => self.name(n),
                    ArrowTarget::Expr(x) => match &x.kind {
                        VarRef(n) => self.var(n),
                        _ => {
                            self.w("(");
                            self.expr(x);
                            self.w(")");
                        }
                    },
                }
                self.args(args);
            }
            InstanceOf(x, t) => {
                self.operand(x, level::TREAT);
                self.w(" instance of ");
                self.sequence_type(t);
            }
            TreatAs(x, t) => {
                self.operand(x, level::CASTABLE);
                self.w(" treat as ");
                self.sequence_type(t);
            }
            CastableAs(x, t) => {
                self.operand(x, level::CAST);
                self.w(" castable as ");
                self.single_type(t);
            }
            CastAs(x, t) => {
                self.operand(x, level::TRANSFORM_WITH);
                self.w(" cast as ");
                self.single_type(t);
            }
            If {
                cond,
                then,
                otherwise,
            } => {
                self.w("if (");
                self.expr(cond);
                self.w(") then ");
                self.child(then);
                self.w(" else ");
                self.child(otherwise);
            }
            Switch {
                operand,
                cases,
                default,
            } => {
                self.w("switch (");
                self.expr(operand);
                self.w(")");
                for c in cases {
                    for o in &c.operands {
                        self.w(" case ");
                        self.child(o);
                    }
                    self.w(" return ");
                    self.child(&c.ret);
                }
                self.w(" default return ");
                self.child(default);
            }
            Typeswitch {
                operand,
                cases,
                default_var,
                default,
            } => {
                self.w("typeswitch (");
                self.expr(operand);
                self.w(")");
                for c in cases {
                    self.w(" case ");
                    if let Some(v) = &c.var {
                        self.var(v);
                        self.w(" as ");
                    }
                    for (i, t) in c.types.iter().enumerate() {
                        if i > 0 {
                            self.w(" | ");
                        }
                        self.sequence_type(t);
                    }
                    self.w(" return ");
                    self.child(&c.ret);
                }
                self.w(" default ");
                if let Some(v) = default_var {
                    self.var(v);
                    self.w(" ");
                }
                self.w("return ");
                self.child(default);
            }
            Quantified {
                every,
                bindings,
                satisfies,
            } => {
                self.w(if *every { "every " } else { "some " });
                for (i, (v, t, x)) in bindings.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.var(v);
                    self.type_decl(t);
                    self.w(" in ");
                    self.child(x);
                }
                self.w(" satisfies ");
                self.child(satisfies);
            }
            Flwor { clauses, ret } => {
                for c in clauses {
                    self.clause(c);
                    self.w(" ");
                }
                self.w("return ");
                self.child(ret);
            }
            TryCatch { body, catches } => {
                self.w("try ");
                self.enclosed_box(body);
                for c in catches {
                    self.w(" catch ");
                    for (i, t) in c.tests.iter().enumerate() {
                        if i > 0 {
                            self.w(" | ");
                        }
                        self.name_test(t);
                    }
                    self.w(" ");
                    let empty = matches!(&c.body.kind, Sequence(v) if v.is_empty())
                        && c.body.span.is_empty();
                    self.enclosed(if empty { None } else { Some(&c.body) });
                }
            }
            Ordered(b) => {
                self.w("ordered ");
                self.enclosed_box(b);
            }
            Unordered(b) => {
                self.w("unordered ");
                self.enclosed_box(b);
            }
            FtContains {
                expr,
                selection,
                ignore,
            } => {
                self.operand(expr, level::CONCAT);
                self.w(" contains text ");
                self.ft_selection(selection);
                if let Some(i) = ignore {
                    self.w(" without content ");
                    self.operand(i, level::UNION);
                }
            }
            Extension { pragmas, body } => {
                self.pragmas(pragmas);
                self.w(" ");
                self.enclosed_box(body);
            }
            Validate { mode, body } => {
                self.w("validate ");
                match mode {
                    ValidationMode::Default => {}
                    ValidationMode::Lax => self.w("lax "),
                    ValidationMode::Strict => self.w("strict "),
                    ValidationMode::Type(n) => {
                        self.w("type ");
                        self.name(n);
                        self.w(" ");
                    }
                }
                self.enclosed(Some(body));
            }
            StringConstructor(parts) => {
                self.w("``[");
                for p in parts {
                    match p {
                        StringPart::Text(t) => self.w(t),
                        StringPart::Interpolation(x) => {
                            self.w("`{");
                            if let Some(x) = x {
                                self.expr(x);
                            }
                            self.w("}`");
                        }
                    }
                }
                self.w("]``");
            }
            DirElement {
                name,
                attributes,
                content,
            } => self.dir_element(name, attributes, content),
            DirComment(s) => {
                self.w("<!--");
                self.w(s);
                self.w("-->");
            }
            DirPi { target, content } => {
                self.w("<?");
                self.w(target);
                if !content.is_empty() {
                    self.w(" ");
                    self.w(content);
                }
                self.w("?>");
            }
            CompDocument(b) => {
                self.w("document ");
                self.enclosed_box(b);
            }
            CompText(b) => {
                self.w("text ");
                self.enclosed_box(b);
            }
            CompComment(b) => {
                self.w("comment ");
                self.enclosed_box(b);
            }
            CompElement(n, b) => self.computed("element", n, b),
            CompAttribute(n, b) => self.computed("attribute", n, b),
            CompNamespace(n, b) => self.computed("namespace", n, b),
            CompPi(n, b) => self.computed("processing-instruction", n, b),
            Insert {
                source,
                position,
                target,
                plural,
            } => {
                self.w(if *plural {
                    "insert nodes "
                } else {
                    "insert node "
                });
                self.child(source);
                self.w(match position {
                    InsertPosition::Into => " into ",
                    InsertPosition::AsFirstInto => " as first into ",
                    InsertPosition::AsLastInto => " as last into ",
                    InsertPosition::After => " after ",
                    InsertPosition::Before => " before ",
                });
                self.child(target);
            }
            Delete { target, plural } => {
                self.w(if *plural {
                    "delete nodes "
                } else {
                    "delete node "
                });
                self.child(target);
            }
            Replace {
                value_of,
                target,
                replacement,
            } => {
                self.w(if *value_of {
                    "replace value of node "
                } else {
                    "replace node "
                });
                self.child(target);
                self.w(" with ");
                self.child(replacement);
            }
            Rename { target, name } => {
                self.w("rename node ");
                self.child(target);
                self.w(" as ");
                self.child(name);
            }
            CopyModify {
                bindings,
                modify,
                ret,
            } => {
                self.w("copy ");
                for (i, (v, x)) in bindings.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.var(v);
                    self.w(" := ");
                    self.child(x);
                }
                self.w(" modify ");
                self.child(modify);
                self.w(" return ");
                self.child(ret);
            }
            TransformWith { base, modify } => {
                self.operand(base, level::ARROW);
                self.w(" transform with ");
                self.enclosed_box(modify);
            }
            InvokeUpdating { function, args } => {
                self.w("invoke updating ");
                self.operand(function, level::PRIMARY);
                self.w("(");
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.child(a);
                }
                self.w(")");
            }
        }
    }

    fn computed(&mut self, kw: &str, name: &CompName, body: &Option<Box<Expr>>) {
        self.w(kw);
        self.w(" ");
        match name {
            CompName::Name(n) => self.name(n),
            CompName::Expr(x) => self.enclosed(Some(x)),
        }
        self.w(" ");
        self.enclosed_box(body);
    }

    fn char_ref(&mut self, s: &str) {
        for c in s.chars() {
            let _ = write!(self.out, "&#x{:X};", c as u32);
        }
    }

    fn dir_element(&mut self, name: &Name, attributes: &[DirAttribute], content: &[DirContent]) {
        self.w("<");
        self.name(name);
        for a in attributes {
            self.w(" ");
            self.name(&a.name);
            self.w("=\"");
            for part in &a.value {
                match part {
                    DirAttrPart::Text(t) => {
                        for c in t.chars() {
                            match c {
                                '"' => self.w("\"\""),
                                '{' => self.w("{{"),
                                '}' => self.w("}}"),
                                '<' => self.w("&lt;"),
                                '&' => self.w("&amp;"),
                                '\r' | '\u{85}' | '\u{2028}' => {
                                    self.w(&format!("&#x{:X};", u32::from(c)));
                                }
                                _ => self.out.push(c),
                            }
                        }
                    }
                    DirAttrPart::Ref(r) => self.char_ref(r),
                    DirAttrPart::Enclosed(x) => self.enclosed_box(x),
                }
            }
            self.w("\"");
        }
        if content.is_empty() {
            self.w("/>");
            return;
        }
        self.w(">");
        for part in content {
            match part {
                DirContent::Text(t) => {
                    for c in t.chars() {
                        match c {
                            '{' => self.w("{{"),
                            '}' => self.w("}}"),
                            '<' => self.w("&lt;"),
                            '&' => self.w("&amp;"),
                            '\r' | '\u{85}' | '\u{2028}' => {
                                self.w(&format!("&#x{:X};", u32::from(c)));
                            }
                            _ => self.out.push(c),
                        }
                    }
                }
                DirContent::Ref(r) => self.char_ref(r),
                DirContent::CData(c) => {
                    self.w("<![CDATA[");
                    self.w(c);
                    self.w("]]>");
                }
                DirContent::Enclosed(x) => self.enclosed_box(x),
                DirContent::Constructor(x) => self.expr(x),
            }
        }
        self.w("</");
        self.name(name);
        self.w(">");
    }

    fn step(&mut self, s: &Step) {
        match &s.kind {
            StepKind::Axis {
                axis,
                test,
                predicates,
            } => {
                self.w(axis.name());
                self.w("::");
                match test {
                    NodeTest::Kind(k) => self.kind_test(k),
                    NodeTest::Name(n) => self.name_test(n),
                }
                for p in predicates {
                    self.w("[");
                    self.expr(p);
                    self.w("]");
                }
            }
            StepKind::Expr(e) => self.operand(e, level::POSTFIX),
        }
    }

    fn clause(&mut self, c: &Clause) {
        match c {
            Clause::For(bs) => {
                self.w("for ");
                for (i, b) in bs.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.var(&b.var);
                    self.type_decl(&b.ty);
                    if b.allowing_empty {
                        self.w(" allowing empty");
                    }
                    if let Some(p) = &b.position {
                        self.w(" at ");
                        self.var(p);
                    }
                    self.w(" in ");
                    self.child(&b.expr);
                }
            }
            Clause::ForScore { binding: b, score } => {
                self.w("for ");
                self.var(&b.var);
                self.type_decl(&b.ty);
                if b.allowing_empty {
                    self.w(" allowing empty");
                }
                if let Some(p) = &b.position {
                    self.w(" at ");
                    self.var(p);
                }
                self.w(" score ");
                self.var(score);
                self.w(" in ");
                self.child(&b.expr);
            }
            Clause::LetScore { score, expr } => {
                self.w("let score ");
                self.var(score);
                self.w(" := ");
                self.child(expr);
            }
            Clause::Let(bs) => {
                self.w("let ");
                for (i, b) in bs.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.var(&b.var);
                    self.type_decl(&b.ty);
                    self.w(" := ");
                    self.child(&b.expr);
                }
            }
            Clause::Window(w) => {
                self.w(if w.tumbling {
                    "for tumbling window "
                } else {
                    "for sliding window "
                });
                self.var(&w.var);
                self.type_decl(&w.ty);
                self.w(" in ");
                self.child(&w.expr);
                self.w(" start");
                self.window_cond(&w.start);
                if let Some((only, end)) = &w.end {
                    self.w(if *only { " only end" } else { " end" });
                    self.window_cond(end);
                }
            }
            Clause::Where(x) => {
                self.w("where ");
                self.child(x);
            }
            Clause::GroupBy(specs) => {
                self.w("group by ");
                for (i, s) in specs.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.var(&s.var);
                    self.type_decl(&s.ty);
                    if let Some(x) = &s.expr {
                        self.w(" := ");
                        self.child(x);
                    }
                    if let Some(c) = &s.collation {
                        self.w(" collation ");
                        self.string_lit(c);
                    }
                }
            }
            Clause::OrderBy { stable, specs } => {
                self.w(if *stable {
                    "stable order by "
                } else {
                    "order by "
                });
                for (i, s) in specs.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.child(&s.expr);
                    match s.descending {
                        Some(true) => self.w(" descending"),
                        Some(false) => self.w(" ascending"),
                        None => {}
                    }
                    match s.empty_greatest {
                        Some(true) => self.w(" empty greatest"),
                        Some(false) => self.w(" empty least"),
                        None => {}
                    }
                    if let Some(c) = &s.collation {
                        self.w(" collation ");
                        self.string_lit(c);
                    }
                }
            }
            Clause::Count(v) => {
                self.w("count ");
                self.var(v);
            }
        }
    }

    fn window_cond(&mut self, c: &WindowCondition) {
        if let Some(v) = &c.current {
            self.w(" ");
            self.var(v);
        }
        if let Some(v) = &c.position {
            self.w(" at ");
            self.var(v);
        }
        if let Some(v) = &c.previous {
            self.w(" previous ");
            self.var(v);
        }
        if let Some(v) = &c.next {
            self.w(" next ");
            self.var(v);
        }
        self.w(" when ");
        self.child(&c.when);
    }

    // ---- types ----

    fn single_type(&mut self, t: &SingleType) {
        self.name(&t.name);
        if t.optional {
            self.w("?");
        }
    }

    fn sequence_type(&mut self, t: &SequenceType) {
        match t {
            SequenceType::Empty => self.w("empty-sequence()"),
            SequenceType::Item(it, occ) => {
                let wrap = *occ != Occurrence::One && matches!(it, ItemType::Function { .. });
                if wrap {
                    self.w("(");
                }
                self.item_type(it);
                if wrap {
                    self.w(")");
                }
                match occ {
                    Occurrence::One => {}
                    Occurrence::Optional => self.w("?"),
                    Occurrence::ZeroOrMore => self.w("*"),
                    Occurrence::OneOrMore => self.w("+"),
                }
            }
        }
    }

    fn item_type(&mut self, t: &ItemType) {
        match t {
            ItemType::Kind(k) => self.kind_test(k),
            ItemType::AnyItem => self.w("item()"),
            ItemType::Atomic(n) => self.name(n),
            ItemType::AnyFunction(anns) => {
                self.annotations(anns);
                self.w("function(*)");
            }
            ItemType::Function {
                annotations,
                params,
                ret,
            } => {
                self.annotations(annotations);
                self.w("function(");
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.sequence_type(p);
                }
                self.w(") as ");
                self.sequence_type(ret);
            }
            ItemType::AnyMap => self.w("map(*)"),
            ItemType::Map(k, v) => {
                self.w("map(");
                self.name(k);
                self.w(", ");
                self.sequence_type(v);
                self.w(")");
            }
            ItemType::AnyArray => self.w("array(*)"),
            ItemType::Array(m) => {
                self.w("array(");
                self.sequence_type(m);
                self.w(")");
            }
        }
    }

    fn name_test(&mut self, t: &NameTest) {
        match t {
            NameTest::Name(n) => self.name(n),
            NameTest::Any => self.w("*"),
            NameTest::Prefix(p) => {
                self.w(p);
                self.w(":*");
            }
            NameTest::Local(l) => {
                self.w("*:");
                self.w(l);
            }
            NameTest::Uri(u) => {
                self.w("Q{");
                let escaped = self.braced_uri(u);
                self.w(&escaped);
                self.w("}*");
            }
        }
    }

    fn kind_test(&mut self, k: &KindTest) {
        match k {
            KindTest::AnyKind => self.w("node()"),
            KindTest::Text => self.w("text()"),
            KindTest::Comment => self.w("comment()"),
            KindTest::NamespaceNode => self.w("namespace-node()"),
            KindTest::Document(inner) => {
                self.w("document-node(");
                if let Some(i) = inner {
                    self.kind_test(i);
                }
                self.w(")");
            }
            KindTest::Element { name, ty } => {
                self.w("element(");
                if let Some(n) = name {
                    self.name_test(n);
                    if let Some((t, nillable)) = ty {
                        self.w(", ");
                        self.name(t);
                        if *nillable {
                            self.w("?");
                        }
                    }
                }
                self.w(")");
            }
            KindTest::Attribute { name, ty } => {
                self.w("attribute(");
                if let Some(n) = name {
                    self.name_test(n);
                    if let Some(t) = ty {
                        self.w(", ");
                        self.name(t);
                    }
                }
                self.w(")");
            }
            KindTest::SchemaElement(n) => {
                self.w("schema-element(");
                self.name(n);
                self.w(")");
            }
            KindTest::SchemaAttribute(n) => {
                self.w("schema-attribute(");
                self.name(n);
                self.w(")");
            }
            KindTest::Pi(t) => {
                self.w("processing-instruction(");
                if let Some(t) = t {
                    self.string_lit(t);
                }
                self.w(")");
            }
        }
    }
}
