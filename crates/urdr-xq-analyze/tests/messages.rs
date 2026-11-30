//! Error messages say what is wrong in the query's own words and how to
//! fix it: function names as written, the numbers of arguments a
//! function takes, "did you mean" for slips, and where to declare a
//! prefix.

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_syntax::{Language, Version};

fn error(language: Language, q: &str) -> (&'static str, String) {
    let ctx = StaticContext::new(language, Version::default());
    match analyze_query(q, &ctx, &NoModules) {
        Ok(_) => panic!("{q}: no error"),
        Err(e) => (e.code(), e.message().to_owned()),
    }
}

fn xquery(q: &str) -> (&'static str, String) {
    error(Language::XQuery, q)
}

fn xpath(q: &str) -> (&'static str, String) {
    error(Language::XPath, q)
}

fn message(q: &str) -> String {
    xquery(q).1
}

#[test]
fn function_calls_say_how_many_arguments_a_function_takes() {
    assert_eq!(
        xquery("count(//a, 2)"),
        ("XPST0017", "count() takes 1 argument, not 2".to_owned())
    );
    assert_eq!(
        message("fn:concat('a')"),
        "fn:concat() takes at least 2 arguments, not 1"
    );
    assert_eq!(
        message("substring('a')"),
        "substring() takes 2 or 3 arguments, not 1"
    );
    assert_eq!(
        message("map:get(map {})"),
        "map:get() takes 2 arguments, not 1"
    );
    // A URI-qualified name of a built-in is shown with its usual prefix.
    assert_eq!(
        message("Q{http://www.w3.org/2005/xpath-functions}concat(1)"),
        "concat() takes at least 2 arguments, not 1"
    );
    // The query's own functions too.
    assert_eq!(
        message("declare function local:f($a) { $a }; local:f()"),
        "local:f() takes 1 argument, not 0"
    );
}

#[test]
fn unknown_functions_and_types_suggest_the_likely_name() {
    assert_eq!(
        message("substring-befor('a', 'b')"),
        "there is no function substring-befor(). Did you mean substring-before()?"
    );
    assert_eq!(
        message("declare function local:f($a) { $a }; f(1)"),
        "there is no function f(). Did you mean local:f()?"
    );
    assert_eq!(
        message("xs:intger('1')"),
        "there is no type xs:intger, so no function xs:intger() either. \
         Did you mean xs:integer?"
    );
    assert_eq!(
        message("nothing-like-this()"),
        "there is no function nothing-like-this()"
    );
    assert_eq!(
        message("1 instance of integer"),
        "integer is not a known atomic type. Did you mean xs:integer?"
    );
    assert_eq!(
        message("1 cast as xs:strin"),
        "xs:strin is not a known simple type. Did you mean xs:string?"
    );
}

#[test]
fn undeclared_variables_suggest_a_close_name_or_how_to_bind_it() {
    assert_eq!(
        message("let $abc := 1 return $abd"),
        "the variable $abd is not declared. Did you mean $abc?"
    );
    assert_eq!(
        xpath("$x + 1").1,
        "the variable $x is not declared. Bind it with let or for before it is used, \
         or declare it outside the expression (in XSLT, with xsl:variable or xsl:param)"
    );
}

#[test]
fn undeclared_prefixes_say_how_to_declare_them() {
    assert_eq!(
        xquery("//tei:div"),
        (
            "XPST0081",
            "namespace prefix 'tei' is not declared. Declare it at the top of the query: \
             declare namespace tei = \"http://www.tei-c.org/ns/1.0\";"
                .to_owned()
        )
    );
    assert_eq!(
        message("//foo:div"),
        "namespace prefix 'foo' is not declared. Declare it at the top of the query: \
         declare namespace foo = \"…its namespace URI…\";"
    );
    assert_eq!(
        message("declare namespace tei = 'urn:t'; //tie:div"),
        "namespace prefix 'tie' is not declared. Did you mean 'tei'?"
    );
    assert_eq!(
        xpath("//tei:p").1,
        "namespace prefix 'tei' is not declared. Declare it where the expression is used, \
         such as xmlns:tei=\"http://www.tei-c.org/ns/1.0\" on the stylesheet's root element"
    );
}

#[test]
fn declarations_say_what_to_write_instead() {
    assert_eq!(
        xquery("declare function f($a) { $a }; f(1)"),
        (
            "XQST0045",
            "the function f has no prefix, so it is in the namespace reserved for built-in \
             functions. A function you declare needs a prefix: name it local:f or give it \
             your own namespace"
                .to_owned()
        )
    );
    assert_eq!(
        xquery("import module namespace m = 'urn:m'; m:f()"),
        (
            "XQST0059",
            "no module with namespace 'urn:m' was found. Add at and the module's file to the \
             import, such as at \"file.xqm\""
                .to_owned()
        )
    );
}

#[test]
fn syntax_errors_say_how_to_fix_common_slips() {
    assert_eq!(
        xquery("let $x = 1 return $x"),
        (
            "XPST0003",
            "expected ':=', found '='. Use := to give a variable its value in let and declare \
             variable; a single = compares two values"
                .to_owned()
        )
    );
    assert_eq!(
        message("for $i in 1 to 3 retrun $i"),
        "expected 'return', found 'retrun'. Did you mean 'return'?"
    );
    assert_eq!(
        message("for $x in (1, 2) order $x return $x"),
        "expected 'return', found 'order'. Did you mean 'order by'?"
    );
    assert_eq!(
        message("if (1) then 2"),
        "expected 'else', found end of query. Every if needs an else branch: write else () \
         when nothing should be returned otherwise"
    );
    assert_eq!(
        message("map { 'a': 1, }"),
        "expected an expression, found '}'. A value is missing after the comma: remove the \
         comma before '}', or add the missing item"
    );
    assert_eq!(
        message("f(1,\n  [2, 3"),
        "expected ']', found end of query. The '[' at line 2, column 3 is never closed: add ] \
         where it should end"
    );
    // A bracket in a string or a comment does not count.
    assert_eq!(
        message("(: ( :) ('(', 1"),
        "expected ')', found end of query. The '(' at line 1, column 9 is never closed: add ) \
         where it should end"
    );
    assert_eq!(
        message("1 +"),
        "expected an expression, found end of query. The query ends too early: something is \
         missing at its end"
    );
    // XPath has no query: its text is an expression.
    assert_eq!(
        xpath("1 +").1,
        "expected an expression, found end of expression. The expression ends too early: \
         something is missing at its end"
    );
}
