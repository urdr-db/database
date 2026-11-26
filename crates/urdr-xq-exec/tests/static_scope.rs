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
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = match analyze_program(q, &ctx, libraries) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let options = LowerOptions {
        libraries: &program.libraries,
        places: &[],
        schemas: &program.schemas,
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
