//! Names the evaluator only learns at run time resolve with the static
//! context of the module whose code runs: prefixes of strings cast to
//! `xs:QName`, computed decimal format names, and each module's own
//! decimal formats and base URI.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xq_analyze::{ModuleResolver, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

/// Library modules by namespace.
struct Libraries(Vec<(&'static str, &'static str)>);

impl ModuleResolver for Libraries {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.0
            .iter()
            .filter(|(ns, _)| *ns == namespace)
            .map(|(_, src)| (*src).to_owned())
            .collect()
    }
}

/// Runs `q` with `libraries`, giving its result as text or its error code.
fn run(q: &str, libraries: &Libraries) -> String {
    run_with_default(q, libraries, None)
}

/// [`run`] where the host gives the default collation `default`.
fn run_with_default(q: &str, libraries: &Libraries, default: Option<&str>) -> String {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = match analyze_program(q, &ctx, libraries) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let options = LowerOptions {
        libraries: &program.libraries,
        places: &[],
        schemas: &program.schemas,
        default_collation: default,
        ..LowerOptions::default()
    };
    let plan = lower_with(&program.main, &options).unwrap();
    match evaluate_to_sequence(&plan, &DynamicContext::default()) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                Item::Node(n) => n.string_value(),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
    }
}

fn xq(q: &str) -> String {
    run(q, &Libraries(Vec::new()))
}

#[test]
fn untyped_values_compared_with_qnames_use_the_prolog_namespaces() {
    let q = "declare namespace z = 'urn:z';
        declare variable $p external := xs:untypedAtomic('z:local');
        $p = (<z:local/>, <other/>) ! node-name(.)";
    assert_eq!(xq(q), "true");
    assert_eq!(
        xq("xs:untypedAtomic('nope:local') = QName('urn:z', 'local')"),
        "FONS0004"
    );
}

#[test]
fn qname_constructor_items_resolve_prefixes() {
    assert_eq!(
        xq("xs:QName#1('fn:QName') => namespace-uri-from-QName()"),
        "http://www.w3.org/2005/xpath-functions"
    );
    assert_eq!(
        xq("declare namespace q = 'urn:q';
            function-lookup(xs:QName('xs:QName'), 1)('q:x') => namespace-uri-from-QName()"),
        "urn:q"
    );
}

#[test]
fn computed_decimal_format_names_resolve_prefixes() {
    let q = "declare namespace a = 'urn:a';
        declare decimal-format a:comma decimal-separator=',' grouping-separator='.';
        format-number(1234.5, '#.##0,0', string-join(('a', 'comma'), ':'))";
    assert_eq!(xq(q), "1.234,5");
}

#[test]
fn resolve_uri_through_a_function_item_uses_the_base_uri() {
    let q = "declare base-uri 'http://example.org/a/';
        function-lookup(xs:QName('fn:resolve-uri'), 1)('b')";
    assert_eq!(xq(q), "http://example.org/a/b");
    assert_eq!(
        xq("declare base-uri 'http://example.org/a/'; resolve-uri#1('c')"),
        "http://example.org/a/c"
    );
}

const LIB: &str = r##"
module namespace m = "urn:m";
declare base-uri "http://example.org/lib/";
declare decimal-format df grouping-separator="'";
declare variable $m:node := <a><b/></a>;
declare variable $m:format := "df";
declare function m:format($n) { format-number($n, "#'###", $m:format) };
declare function m:closure() { function($n) { format-number($n, "#'###", "df") } };
"##;

#[test]
fn each_module_has_its_own_decimal_formats_and_base_uri() {
    let libraries = Libraries(vec![("urn:m", LIB)]);
    let q = "import module namespace m = 'urn:m';
        declare base-uri 'http://example.org/main/';
        declare decimal-format df grouping-separator='!';
        format-number(1234, '#!###', 'df'), m:format(1234), m:closure()(5678),
        base-uri($m:node/*)";
    assert_eq!(
        run(q, &libraries),
        "1!234 1'234 5'678 http://example.org/lib/"
    );
    // The main module does not see the library's formats.
    let q = "import module namespace m = 'urn:m';
        format-number(1234, '#,###', 'df')";
    assert_eq!(run(q, &libraries), "FODF1280");
}

const LOOKUP_LIB: &str = r#"
module namespace l = "urn:l";
declare base-uri "http://example.org/lib/";
declare function l:lookup() { <lib/>/function-lookup#2 };
"#;

#[test]
fn function_items_keep_the_context_they_were_made_in() {
    let libraries = Libraries(vec![("urn:l", LOOKUP_LIB)]);
    let q = "import module namespace l = 'urn:l';
        declare base-uri 'http://example.org/main/';
        l:lookup()(xs:QName('fn:static-base-uri'), 0)(),
        function-lookup(xs:QName('fn:static-base-uri'), 0)(),
        <main/>/l:lookup()(xs:QName('fn:name'), 0)(),
        <main/>/function-lookup(xs:QName('fn:name'), 0)()";
    assert_eq!(
        run(q, &libraries),
        "http://example.org/lib/ http://example.org/main/ lib main"
    );
}

#[test]
fn the_static_base_uri_pragma_sets_the_base_for_its_body() {
    let none = Libraries(Vec::new());
    // Folded functions, constructed nodes, and code outside the pragma.
    assert_eq!(
        run(
            "declare base-uri 'http://example.com/m/'; \
             (# urdr:static-base-uri http://example.com/x/ #) \
               { static-base-uri(), resolve-uri('a'), base-uri(<e/>) }, \
             resolve-uri('a'), base-uri(<e/>)",
            &none
        ),
        "http://example.com/x/ http://example.com/x/a http://example.com/x/ \
         http://example.com/m/a http://example.com/m/"
    );
    // A function called inside the pragma keeps the base of its own code.
    assert_eq!(
        run(
            "declare base-uri 'http://example.com/m/'; \
             declare function local:e() { <e/> }; \
             (# urdr:static-base-uri http://example.com/x/ #) { base-uri(local:e()) }",
            &none
        ),
        "http://example.com/m/"
    );
}

#[test]
fn the_copy_base_uri_pragma_gives_a_shallow_copy_the_base_of_its_original() {
    let none = Libraries(Vec::new());
    let q = "declare base-uri 'http://example.com/m/'; \
         let $b := <a xml:base='http://example.com/x/'><b/></a>/b return ( \
           base-uri((# urdr:copy-base-uri #) { ($b, element c { <d/> }) }), \
           base-uri(((# urdr:copy-base-uri #) { ($b, element c { <d/> }) })/d), \
           base-uri(((# urdr:copy-base-uri #) { ($b, document { <d/> }) })/d), \
           base-uri(element c { }), \
           (: its own xml:base is resolved against the static base URI :) \
           base-uri((# urdr:copy-base-uri #) { ($b, element c { attribute xml:base { 's/' } }) }), \
           (: built into a parent, it has the parent's :) \
           base-uri(<p>{ (# urdr:copy-base-uri #) { ($b, element c { }) } }</p>/c))";
    assert_eq!(
        run(q, &none),
        "http://example.com/x/ http://example.com/x/ http://example.com/x/ \
         http://example.com/m/ http://example.com/m/s/ http://example.com/m/"
    );
}

/// A host whose expressions have their own namespaces: an expression that
/// starts before `self.0` is written where `p` is `urn:one`, one before
/// `self.1` where it is `urn:two`, and the host does not know the rest.
#[derive(Debug)]
struct ByStart(u32, u32);

impl urdr_xq_exec::ExpressionNamespaces for ByStart {
    fn namespace(&self, span: urdr_xq_exec::Span, prefix: &str) -> Option<Option<String>> {
        let uri = match span.start {
            s if s < self.0 => "urn:one",
            s if s < self.1 => "urn:two",
            _ => return None,
        };
        Some((prefix == "p").then(|| uri.to_owned()))
    }
}

#[test]
fn a_host_gives_the_namespaces_of_a_comparison_with_a_qname() {
    let run = |q: &str, host: Option<ByStart>| {
        let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
        let program = analyze_program(q, &ctx, &Libraries(Vec::new())).unwrap();
        let plan = lower_with(&program.main, &LowerOptions::default()).unwrap();
        let dc = DynamicContext {
            expression_namespaces: host.map(|h| {
                std::sync::Arc::new(h) as std::sync::Arc<dyn urdr_xq_exec::ExpressionNamespaces>
            }),
            ..DynamicContext::default()
        };
        match evaluate_to_sequence(&plan, &dc) {
            Ok(seq) => seq
                .iter()
                .map(|i| match i {
                    Item::Atomic(a) => urdr_xsd_types::to_string(a),
                    _ => "?".into(),
                })
                .collect::<Vec<_>>()
                .join(" "),
            Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
        }
    };
    let start = |q: &str, part: &str| u32::try_from(q.find(part).unwrap()).unwrap();

    // The same comparison three times: under the host's two namespaces
    // and, where the host knows none, under the module's.
    let (one, two, module) = (
        "$u = QName('urn:one', 'n')",
        "$u  =  QName('urn:two', 'n')",
        "$u   =   QName('urn:module', 'n')",
    );
    let q = format!(
        "declare namespace p = 'urn:module'; \
         declare variable $u external := xs:untypedAtomic('p:n'); \
         ({one}, {two}, {module})"
    );
    let host = || Some(ByStart(start(&q, two), start(&q, module)));
    assert_eq!(run(&q, host()), "true true true");
    assert_eq!(run(&q, None), "false false true");
    // A prefix the host says is not bound is an error, though the module
    // binds it.
    let unbound = "declare namespace m = 'urn:module'; \
         declare variable $u external := xs:untypedAtomic('m:n'); \
         $u = QName('urn:module', 'n')";
    assert_eq!(run(unbound, Some(ByStart(1000, 1000))), "FONS0004");
    assert_eq!(run(unbound, None), "true");

    // As a condition, and as a predicate run often enough over the same
    // nodes that a table of their keys would answer it.
    let q = "declare variable $q external := QName('urn:one', 'n'); \
         declare variable $nodes external := (1 to 200) ! <e k='p:n'/>; \
         if (xs:untypedAtomic('p:n') = $q) then 'yes' else 'no', \
         sum(for $i in 1 to 50 return count($nodes[@k = $q])), \
         count($nodes[not(@k = $q)])";
    assert_eq!(run(q, Some(ByStart(1000, 1000))), "yes 10000 0");
    assert_eq!(run(q, None), "FONS0004");

    // By the XPath 1.0 rules too.
    let q = "declare variable $u external := xs:untypedAtomic('p:n'); \
         (# urdr:xpath1-compatibility #) { $u = QName('urn:one', 'n') }";
    assert_eq!(run(q, Some(ByStart(1000, 1000))), "true");

    // An expression compiled at run time has its own namespaces: the host
    // knows the main module only.
    let q = "Q{urn:urdr:xpath}evaluate(\"xs:untypedAtomic('p:n') = QName('urn:three', 'n')\", \
         map { 'namespaces': map { 'p': 'urn:three' } })";
    assert_eq!(run(q, Some(ByStart(1000, 1000))), "true");
}

/// The collation that takes `A` for `a`.
const CI: &str = "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";
const CODEPOINT: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";

/// A library with what a default collation decides: a comparison in a
/// function, in a global variable and in an inline function it returns,
/// `fn:default-collation`, a function without a collation argument, and
/// a function item of another module it calls.
fn collating_library(declaration: &str) -> String {
    format!(
        "module namespace l = 'urn:l'; {declaration}
         declare variable $l:v := 'A' = 'a';
         declare function l:eq() {{ 'A' = 'a' }};
         declare function l:name() {{ default-collation() }};
         declare function l:distinct() {{ count(distinct-values(('A', 'a'))) }};
         declare function l:inline() {{ function() {{ 'A' = 'a' }} }};
         declare function l:call($f) {{ $f() }};"
    )
}

/// What the main module and the library of `libraries` make of `A = a`.
const BOTH: &str = "declare function local:eq() { 'A' = 'a' };
     ('A' = 'a', default-collation() eq $ci, local:eq(), l:call(function() { 'A' = 'a' })),
     '|',
     (l:eq(), l:name() eq $ci, $l:v, l:distinct(), l:inline()())";

#[test]
fn a_library_has_its_own_default_collation() {
    let both = |prolog: &str, library: &str, default: Option<&str>| {
        let library: &'static str = Box::leak(collating_library(library).into_boxed_str());
        let q = format!(
            "{prolog} import module namespace l = 'urn:l'; declare variable $ci := '{CI}'; {BOTH}"
        );
        run_with_default(&q, &Libraries(vec![("urn:l", library)]), default)
    };
    let ci = format!("declare default collation '{CI}';");
    let codepoint = format!("declare default collation '{CODEPOINT}';");
    let (insensitive, sensitive) = ("true true true 1 true", "false false false 2 false");
    let (main_insensitive, main_sensitive) = ("true true true true", "false false false false");
    // The library's declaration is for the library only, also in the
    // inline function it hands out; the main module's inline function
    // keeps the main module's when the library calls it.
    assert_eq!(
        both("", &ci, None),
        format!("{main_sensitive} | {insensitive}")
    );
    // The main module's declaration is not the library's.
    assert_eq!(
        both(&ci, "", None),
        format!("{main_insensitive} | {sensitive}")
    );
    assert_eq!(
        both(&ci, &ci, None),
        format!("{main_insensitive} | {insensitive}")
    );
    // The host's default is the default of every module, and a module
    // may declare the codepoint collation over it.
    assert_eq!(
        both("", "", Some(CI)),
        format!("{main_insensitive} | {insensitive}")
    );
    assert_eq!(
        both("", &codepoint, Some(CI)),
        format!("{main_insensitive} | {sensitive}")
    );
    assert_eq!(
        both(&codepoint, "", Some(CI)),
        format!("{main_sensitive} | {insensitive}")
    );
}

#[test]
fn two_libraries_with_two_default_collations() {
    let libraries = Libraries(vec![
        (
            "urn:a",
            "module namespace a = 'urn:a'; import module namespace b = 'urn:b';
             declare default collation 'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive';
             declare function a:eq() { 'A' = 'a' };
             declare function a:through() { b:eq() };",
        ),
        (
            "urn:b",
            "module namespace b = 'urn:b';
             declare function b:eq() { 'A' = 'a' };",
        ),
    ]);
    assert_eq!(
        run(
            "import module namespace a = 'urn:a'; import module namespace b = 'urn:b';
             a:eq(), b:eq(), a:through(), 'A' = 'a'",
            &libraries
        ),
        "true false false false"
    );
}
