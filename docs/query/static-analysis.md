# Static analysis

`urdr-xq-analyze` runs after the parser (`urdr-xq-syntax`) and before
planning. It answers "does this query make sense?" where the parser only
answers "is it grammatical?": does every function and variable exist, is
every namespace prefix declared, are prolog settings given at most once.

## What it does

`analyze(&mut module, &static_context, &resolver)`:

1. Builds the module's static context: the host's context
   (`StaticContext`: namespaces, default namespaces, external variables,
   base URI, collations, decimal formats), then the prolog's namespace
   declarations, settings and declarations.
2. Loads every `import module` through a `ModuleResolver`, parses and
   analyzes the library modules, and makes their public functions and
   variables visible. Modules may import each other; all files with the
   same target namespace are declared before any of them is analyzed
   further.
3. Walks every expression, resolves names **in place** (each
   `Name::uri` is set; the empty string means no namespace) and checks
   scopes.

`analyze_program(src, &static_context, &resolver)` parses and analyzes a
query and returns the main module with the analyzed library modules, which
the planner needs to lower calls into them.

The result is the same AST with names resolved (decision D14: annotate the
parser's AST rather than build a second tree). The planner lowers it into its
own plan representation.

### XML 1.1

Queries follow XML 1.0 by default. A host that sets `StaticContext::xml11`
(and `DynamicContext::xml11` at run time) gets the XML 1.1 rules the
XQuery specification leaves to the implementation: in the query text, NEL
(U+0085) and LS (U+2028) are line ends, alone or after `\r`, and character
references may name C0 control characters other than NUL; direct element
constructors may undeclare a prefix (`xmlns:p=""`) instead of raising
`XQST0085`, after which the prefix is unbound (`XPST0081`) inside.
`fn:codepoints-to-string` then accepts C0 controls, and `fn:parse-xml`
reads documents that declare XML 1.1 by the 1.1 rules. Names are the same
in both, as in the fifth edition of XML 1.0.

## Errors raised

All static errors of XQuery 3.1 and XPath 3.1 that need no static typing,
for example:

| Code | Meaning |
| --- | --- |
| `XPST0008` | Unknown variable, or unknown type or element declaration in a test |
| `XPST0017` | No function with this name and number of arguments |
| `XPST0051` | Unknown or non-atomic type where an atomic type is needed |
| `XPST0080` | Cast to an abstract type (`xs:anyAtomicType`, `xs:NOTATION`, `xs:anySimpleType`) |
| `XPST0081` | Undeclared namespace prefix |
| `XQST0033`, `XQST0066`, `XQST0070` | Conflicting or forbidden namespace declarations |
| `XQST0034`, `XQST0049` | Function or variable declared twice |
| `XQST0039`, `XQST0089`, `XQST0103`, `XQST0094` | Clashing or unbound variable names in functions and FLWOR clauses |
| `XQST0040`, `XQST0071`, `XQST0022`, `XQST0085` | Invalid direct element constructors |
| `XQST0045`, `XQST0106`, `XQST0116`, `XQST0125` | Reserved namespaces and annotation misuse |
| `XQST0032`, `XQST0038`, `XQST0055`, `XQST0065`, `XQST0067`, `XQST0068`, `XQST0069`, `XQST0099`, `XQST0111` | Prolog setting declared twice (or unknown default collation) |
| `XQST0097`, `XQST0098`, `XQST0114` | Invalid decimal formats |
| `XQST0047`, `XQST0048`, `XQST0059`, `XQST0088`, `XQST0113` | Module import problems |
| `XQST0108`, `XQST0109`, `XQST0110` | Invalid output declarations |

Built-in function signatures come from `urdr-xq-functions`, generated from the
Functions and Operators 3.1 function catalog and tagged with the language
version each function first appears in. Constructor functions (`xs:integer`)
and the built-in types come from the table in `urdr-xq-analyze`.

## The static typing feature

`urdr_xq_plan::check_static_types(&plan)` applies the optional static
typing feature (XQuery 3.1, section 2.2.3.1) to a lowered plan. A host that
wants it calls it after lowering; nothing calls it by default. It infers a
static type for each operator, as a set of item types and a range of item
counts, and raises errors pessimistically: where an operand's type does not
guarantee that the operation succeeds, not only where it is sure to fail.

- `XPTY0004` for:
  - an argument whose type does not match the parameter type under the
    function conversion rules (atomization, casting of untyped values,
    numeric and URI promotion);
  - a function item passed where a function type is expected that it is
    not a subtype of. An inline function without a declared result type
    gets its body's type;
  - an operand of an arithmetic operator, unary sign, `to`, a value
    comparison or `cast` that may be more than one item, or of a type the
    operator does not take;
  - values a comparison may not be able to compare;
  - an effective boolean value that may not be defined, in `if`, `where`,
    `and`, `or`, `satisfies`, `fn:boolean` and `fn:not`;
  - a value that may not match a variable's or function's declared type.
- `XPST0005` for an axis step that can only select the empty sequence,
  such as `@a/child::node()`, `/..` or `self::b` on an element named `a`.

Built-in functions take their types from the Functions and Operators
catalog, except where the result follows the argument's type (`fn:head`,
`fn:exactly-one`, `fn:data`, and `fn:avg`, `fn:min`, `fn:max` and
`fn:sum`, as in the Formal Semantics). Some operators are not modelled:
`switch`, `typeswitch`, `try`, lookups, dynamic and partial function
calls, window clauses and computed namespace constructors. Their type is
unknown, and no error is raised from an unknown type, so the pass never
reports an error the inference cannot show. Their operands are still
checked.

## Not covered

- **Schemas.** Urdr is not schema-aware yet: `import schema` raises
  `XQST0009`, and only built-in types are known.
- **Static typing** is optional (below); by default type errors are
  raised at run time.
- **`fn:error`.** Static error codes a query raises itself at run time are
  dynamic errors.

## Acceptance test

`crates/urdr-xq-analyze/tests/qt3_static.rs` runs every applicable QT3
XQuery 3.1 and XPath 3.1 test through the parser and analyzer:

- every test whose expected result is only static errors must fail with an
  expected code (1,577 of 1,577 at the pinned QT3 commit);
- no other test may get a static error it does not list (28,512 analyzed
  clean).

Tests whose environment needs a schema (299) are skipped, and 21 tests
whose expected static error is raised by `fn:error` are counted separately.
