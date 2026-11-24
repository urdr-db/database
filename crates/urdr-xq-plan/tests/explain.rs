//! The `EXPLAIN` text: one line per operator, indented by depth, with a
//! label that names what the operator does. Shells, the HTTP API and
//! Studio show this text to users, so every kind of operator must get a
//! readable label rather than a debug dump.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{explain, lower};
use urdr_xq_syntax::{Language, Version};

fn text(q: &str) -> String {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    explain(&lower(&module).unwrap())
}

/// Asserts that each of `expected` is a line of the plan, ignoring
/// indentation.
fn has_lines(q: &str, expected: &[&str]) {
    let plan = text(q);
    let lines: Vec<&str> = plan.lines().map(str::trim).collect();
    for e in expected {
        assert!(
            lines.contains(e),
            "no line {e:?} in the plan of {q}:\n{plan}"
        );
    }
}

const X: &str = "declare variable $x external; ";

#[test]
fn operands_are_indented_below_their_operator() {
    assert_eq!(
        text(&format!("{X}$x[1] + 2")),
        "Arithmetic +\n  Filter\n    Variable $x external\n    Literal xs:integer \"1\"\n  Literal xs:integer \"2\"\n"
    );
}

#[test]
fn node_tests() {
    has_lines(
        &format!(
            "{X}$x/(document-node(), element(), attribute(), text(), comment(), \
             processing-instruction(), processing-instruction(t), node(), \
             document-node(element(a)), *, *:a, a, Q{{u}}a)"
        ),
        &[
            "AxisStep child::document-node()",
            "AxisStep child::element()",
            "AxisStep attribute::attribute()",
            "AxisStep child::text()",
            "AxisStep child::comment()",
            "AxisStep child::processing-instruction()",
            "AxisStep child::processing-instruction(t)",
            "AxisStep child::node()",
            "AxisStep child::document-node(a)",
            "AxisStep child::*",
            "AxisStep child::*:a",
            "AxisStep child::a",
            "AxisStep child::Q{u}a",
        ],
    );
}

#[test]
fn comparisons() {
    has_lines(
        &format!(
            "{X}($x = 1, $x != 1, $x < 1, $x <= 1, $x > 1, $x >= 1, \
             $x eq 1, $x ne 1, $x lt 1, $x le 1, $x gt 1, $x ge 1, \
             $x is $x, $x << $x, $x >> $x)"
        ),
        &[
            "GeneralComparison =",
            "GeneralComparison !=",
            "GeneralComparison <",
            "GeneralComparison <=",
            "GeneralComparison >",
            "GeneralComparison >=",
            "ValueComparison eq",
            "ValueComparison ne",
            "ValueComparison lt",
            "ValueComparison le",
            "ValueComparison gt",
            "ValueComparison ge",
            "NodeComparison is",
            "NodeComparison <<",
            "NodeComparison >>",
        ],
    );
}

#[test]
fn functions_and_calls() {
    has_lines(
        &format!(
            "declare function local:f() {{ 1 }}; {X}(fn:count#1, xs:integer#1, \
             xs:error#1, xs:NMTOKENS#1, local:f#0, function($a) {{ $a }}, $x(1), \
             substring(?, 1), local:f(), math:pi(), map:size($x), array:size($x))"
        ),
        &[
            "Program (1 functions)",
            "FunctionRef count#1",
            "FunctionRef xs:integer#1",
            "FunctionRef xs:error#1",
            "FunctionRef xs:NMTOKENS#1",
            "FunctionRef #0",
            "InlineFunction/1",
            "DynamicCall/1",
            "PartialApply/1",
            "FunctionRef substring#2",
            "UserCall #0/0",
            "Call math:pi#0",
            "Call map:size#1",
            "Call array:size#1",
        ],
    );
}

#[test]
fn maps_arrays_and_lookups() {
    has_lines(
        &format!("{X}(map {{ 1: 2 }}, [1, 2], array {{ 1, 2 }}, $x?*, $x?a, $x?1, $x?($x))"),
        &[
            "Map/1",
            "SquareArray",
            "CurlyArray",
            "Lookup *",
            "Lookup a",
            "Lookup 1",
            "Lookup (expr)",
        ],
    );
}

#[test]
fn types_casts_and_validation() {
    has_lines(
        &format!(
            "{X}($x instance of xs:integer, $x treat as xs:integer, \
             $x cast as xs:integer?, $x castable as xs:integer, \
             $x cast as xs:NMTOKENS, $x cast as xs:numeric, $x castable as xs:error?, \
             validate {{ $x }}, validate lax {{ $x }}, validate type xs:integer {{ $x }})"
        ),
        &[
            "InstanceOf",
            "TreatAs",
            "Cast xs:integer?",
            "Castable xs:integer",
            "Cast xs:NMTOKEN+",
            "Cast xs:numeric",
            "Castable xs:error?",
            "Validate",
            "Validate lax",
            "Validate type Q{http://www.w3.org/2001/XMLSchema}integer",
        ],
    );
}

#[test]
fn control_flow() {
    has_lines(
        &format!(
            "{X}(switch ($x) case 1 return 2 default return 3, \
             typeswitch ($x) case xs:integer return 1 default return 2, \
             try {{ $x }} catch * {{ 1 }}, if ($x) then 1 else 2, \
             some $a in $x satisfies $a, every $a in $x satisfies $a, \
             $x and $x, $x or $x, position(), last(), .)"
        ),
        &[
            "Switch",
            "Typeswitch",
            "TryCatch",
            "If",
            "Some",
            "Every",
            "In $a",
            "Satisfies",
            "And",
            "Or",
            "Position",
            "Last",
            "ContextItem",
        ],
    );
}

#[test]
fn constructors() {
    has_lines(
        &format!(
            "{X}(<a b='{{$x}}'>{{$x}}</a>, element {{$x}} {{}}, attribute {{$x}} {{}}, \
             processing-instruction p {{}}, namespace p {{'u'}}, document {{$x}}, \
             text {{$x}}, comment {{$x}})"
        ),
        &[
            "Element a",
            "Attribute b",
            "Element (computed)",
            "Attribute (computed)",
            "ProcessingInstruction p",
            "Namespace p",
            "Document",
            "Text",
            "Comment",
        ],
    );
}

#[test]
fn operators_on_values_and_sequences() {
    has_lines(
        &format!(
            "{X}($x || 'a', $x union $x, $x intersect $x, $x except $x, \
             -$x, +$x, 1 to $x, $x ! 1)"
        ),
        &[
            "Concat",
            "SetOperation union",
            "SetOperation intersect",
            "SetOperation except",
            "Unary -",
            "Unary +",
            "Range",
            "SimpleMap",
        ],
    );
}

#[test]
fn flwor_clauses() {
    assert_eq!(
        text(&format!(
            "{X}for $a at $p in $x let $b := $a where $b count $c \
             order by $b group by $g := $b return $g"
        )),
        "Flwor
  For $a at $p
    Variable $x external
  Let $b
    LocalVariable $a
  Where
    LocalVariable $b
  Count $c
  OrderBy
    LocalVariable $b
  Let $g
    LocalVariable $b
  GroupBy $g
  Return
    LocalVariable $g
"
    );
}

#[test]
fn window_clauses_show_start_and_end_conditions() {
    assert_eq!(
        text(&format!(
            "{X}for tumbling window $w in $x start when true() end when false() return $w"
        )),
        "Flwor
  TumblingWindow $w
    Variable $x external
    Call fn:true#0
    Call fn:false#0
  Return
    LocalVariable $w
"
    );
    has_lines(
        &format!(
            "{X}for sliding window $w in $x start $s when true() \
             only end $e when false() return $w"
        ),
        &["SlidingWindow $w", "Call fn:true#0", "Call fn:false#0"],
    );
}
