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
   further. The resolver's `library` method gets the `at` hints as
   written and the importing module's static base URI; each module it
   returns may carry a place (`LibrarySource::location`), which becomes
   that module's static base URI and names it in errors inside it
   (`StaticError::location`, with line and column, and
   `StaticError::import_span`, the main module's import that led there).
   A host that gives a reason for finding nothing gets `XQST0059` with
   that reason.
3. Walks every expression, resolves names **in place** (each
   `Name::uri` is set; the empty string means no namespace) and checks
   scopes.

`analyze_program(src, &static_context, &resolver)` parses and analyzes a
query and returns the main module with the analyzed library modules, which
the planner needs to lower calls into them.

The result is the same AST with names resolved (decision D14: annotate the
parser's AST rather than build a second tree). The planner lowers it into its
own plan representation.

### Stack per nesting level

The walk over the expressions recurses once per nesting level of the
query, as parsing and planning do, and a stack overflow aborts the whole
process. So the function that looks at the kind of an expression only
chooses, and each kind is analyzed by a function of its own: a level
holds what its own kind needs and not room for every kind. In a debug
build that brought a level from 27 to 40 KB of stack down to 2 to 4 KB,
and the deepest nesting the parser accepts (395 nested `for` expressions)
from 14.9 MiB, close to the 16 MiB of the server's query threads, to
1.0 MiB. A release build needed 0.4 MiB before and after.
`crates/urdr-xq-analyze/tests/nesting_stack.rs` analyzes each kind of
nesting at that depth with 4 MiB of stack in a debug build and 1 MiB in
a release build. The XQuery an XSLT stylesheet compiles to nests deeply,
and tests run it on threads with 2 MiB.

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
| `XQST0034`, `XQST0049` | Function or variable declared twice, or a one-argument function named like a simple type of the in-scope schemas, whose constructor function has that name |
| `XQST0039`, `XQST0089`, `XQST0103`, `XQST0094` | Clashing or unbound variable names in functions and FLWOR clauses |
| `XQST0040`, `XQST0071`, `XQST0022`, `XQST0085` | Invalid direct element constructors |
| `XQST0045`, `XQST0106`, `XQST0116`, `XQST0125` | Reserved namespaces and annotation misuse |
| `XQST0032`, `XQST0038`, `XQST0055`, `XQST0065`, `XQST0067`, `XQST0068`, `XQST0069`, `XQST0099`, `XQST0111` | Prolog setting declared twice (or unknown default collation) |
| `XQST0097`, `XQST0098`, `XQST0114` | Invalid decimal formats |
| `XQST0047`, `XQST0048`, `XQST0059`, `XQST0088`, `XQST0113` | Module import problems |
| `XQST0108`, `XQST0109`, `XQST0110` | Invalid output declarations |

The analysis stops at the first error. Where an expression holds more than
one, which is reported is up to the processor; in `instance of`, `treat
as`, `cast as` and `castable as`, the type is checked before its operand,
so `local:f() instance of xs:NMTOKENS` is `XPST0051` even without a
function `local:f`.

Built-in function signatures come from `urdr-xq-functions`, generated from the
Functions and Operators 3.1 function catalog and tagged with the language
version each function first appears in. Constructor functions (`xs:integer`)
and the built-in types come from the table in `urdr-xq-analyze`.

## Language versions

A query is compiled for one language version, the `version` of the static
context (`urdr_xq_syntax::Version`): 3.1 by default, or 1.0 (XQuery 1.0 and
XPath 2.0) or 3.0. A host that runs queries written for an older version
sets it, and sets the same version in the dynamic context
(`DynamicContext::version`), because a few run-time rules changed too. A
version declaration may name the query's version or an older one
(`xquery version "1.0"` runs as 3.1 in a 3.1 context); a newer one is
`XQST0031`.

In an older version:

- Syntax added later is `XPST0003`: arrays, maps, lookups, `=>`, string
  constructors and empty enclosed expressions (`text {}`, a function body
  `{ }`) need 3.1; `||`, `!`, inline functions and function references,
  `switch`, `try`/`catch`, `group by`, `count`, window clauses,
  `allowing empty`, annotations, `Q{uri}local` names, function tests,
  `declare context item`, `declare decimal-format`, default values of
  external variables, unions of types in a `case` clause and computed
  namespace constructors need 3.0. In XPath 2.0 there is no `let`. In
  XQuery 1.0 a FLWOR expression has its `for` and `let` clauses first, then
  at most one `where` and one `order by`, and a version declaration must
  name a version. The `exponent-separator` decimal-format property needs
  3.1, and before 3.1 a pragma name needs a namespace prefix (`XPST0081`).
- Reserved function names follow the version: `switch`, `function` and
  `namespace-node` are reserved from 3.0, `map` and `array` from 3.1, so
  XQuery 1.0 can call a function named `switch()`. XQuery 1.0 did not
  restrict the names of declared functions, and `namespace-node()` is a
  kind test only from 3.0.
- Functions added later are `XPST0017`, and so are arities added later
  (`fn:round#2`, `fn:string-join#1` and `fn:data#0` came in 3.0,
  `fn:tokenize#1` in 3.1).
- Before 3.1, `fn:error#1` takes an `xs:QName` (so `error(())` is
  `XPTY0004`), `fn:string-join` joins strings only, and a
  `fn:format-number` picture has no exponent (`9.9e9` is `FODF1310`).
- XQuery 1.0 and XPath 2.0 cast only to atomic types (a list type,
  `xs:anySimpleType` or an unknown type is `XPST0051`), cast a string to
  `xs:QName` or `xs:NOTATION` only when it is a literal (otherwise
  `XPTY0004`, and `castable as` is false), and cannot convert an untyped
  argument to `xs:QName`, of a built-in or a user function
  (`XPTY0004` rather than 3.0's `XPTY0117`).
- In XQuery 1.0 an option name needs a prefix (`declare option opt "v"`
  is `XPST0081`); 3.0 puts an unprefixed one in the
  `http://www.w3.org/2012/xquery` namespace.
- In XQuery 1.0 a prolog variable is in scope only after its declaration,
  in later declarations and the query body (`XPST0008` before it). A
  variable whose initializer depends on the variable itself, through
  functions or other variables, is a static error (`XQST0054`) even if
  nothing uses it; from 3.0 on the cycle is reported only when the variable
  is evaluated (`XQDY0054`). A library module that depends on itself
  through other modules (a declaration in one refers to a declaration in
  another, and so on back) is `XQST0093`.

XPath 1.0 compatibility mode is a separate feature and is not affected by
the version.

## XPath 1.0 compatibility mode

A host that runs XPath written for XPath 1.0, as an XSLT 1.0 stylesheet
does, sets `DynamicContext::xpath1_compatibility` (XPath 3.1, sections
3.1.5.2, 3.5 and 3.7.2). It is off by default, and it changes only how a
query runs, not how it compiles:

- A built-in function given several items where it expects at most one
  takes the first. An argument where a string is expected becomes
  `fn:string` of it, and an argument where a number is expected becomes
  `fn:number` of it (a number keeps its type). The empty sequence stays
  empty where a string parameter allows it, so `upper-case(())` is still
  `""`, but it becomes `NaN` where a number is expected, as `fn:number(())`
  is: `substring('abc', ())` is `""` and `round(())` is `NaN`.
- Each operand of an arithmetic or unary expression is its first atomic
  value; a string, boolean, decimal, float or untyped value is converted
  with `fn:number`. An empty operand makes the result `NaN`, so `() + 1` is
  `NaN` rather than the empty sequence.
- In a general comparison, a single boolean operand turns the other
  operand into its effective boolean value. `<`, `<=`, `>` and `>=` compare
  numbers (`'10' > '9'` is true). With `=` and `!=`, a number compared with
  anything compares as a number, a string or two untyped values compare as
  strings, and an untyped value compared with another type is cast to it.

Value comparisons, `to`, and user-declared functions are not affected.
Index rewrites of general comparisons assume the 3.1 rules, so a host
should not combine the mode with database indexes.

The pragma `urdr:xpath1-compatibility` turns the mode on (`yes`) or off
(`no`) for one expression, whatever the host set:
`(# urdr:xpath1-compatibility yes #) { substring(current-date(), 1, 2) }`.
A function called inside it keeps the mode of the code around its own
body. XSLT uses it for an element whose `[xsl:]version` differs from the
stylesheet's (XSLT 3.0, section 3.9). The pragmas `urdr:default-collation`
(see `collations.md`), `urdr:copy-namespaces`, `urdr:copy-base-uri`,
`urdr:construction` and `urdr:static-base-uri` (see `evaluation.md`)
are the others recognized. Other pragmas are not
recognized, and their extension expression runs its body as written.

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
- The update typing errors (XQuery Update 1.0, section 4.5), where an
  operand of an updating expression may not be what the update needs:
  - `XUTY0004` where the nodes `insert` inserts may hold an attribute
    after a node that is not one. Atomic values count as text. The members
    of a sequence are checked in order; one member whose type holds both
    attributes and other nodes, more than once, fails, since the inferred
    type keeps no order;
  - `XUTY0005`, `XUTY0006`, `XUTY0008` and `XUTY0012` where the target of
    `insert into`, `insert before` or `after`, `replace` and `rename` may
    be more than one item, or an item of a kind the expression does not
    change;
  - `XUTY0007` where `delete` may be given an item that is not a node;
  - `XUTY0010` and `XUTY0011` where a replacement may hold an attribute
    for a target that is not one, or another node for an attribute;
  - `XUTY0013` where a `copy` clause may not be given exactly one node;
  - `XUTY0022` where `insert into` may insert attributes into what may
    be a document node, checked before the target's own type;
  - `XPTY0004` where the new name of `rename` may not be one `xs:QName`,
    `xs:string` or `xs:untypedAtomic`.

A path from a value of type `item()`, such as an external variable
declared without a type, selects what it would select from a node of any
kind.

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

- **Schemas, in part (SA-05).** The in-scope schema definitions are the
  host's (`StaticContext::schema`, how XPath gets a schema) and those an
  XQuery module imports. `import schema` asks the host's
  `ModuleResolver::schema` for the components of a target namespace: no
  schema found is `XQST0059` (with the host's reason when it gives one,
  `SchemaImportError::NotFound`), an invalid one `XQST0012`, the same
  namespace imported twice `XQST0058`, and a host that offers no schema
  import keeps raising `XQST0009` (the default). `import schema default
  element namespace` sets the default element namespace. Their types can
  then be named wherever a built-in type can: atomic types (and unions of
  them, from version 3.0) in sequence types and as cast targets, list
  types as cast targets, any type in `element(N, T)` and
  `attribute(N, T)`, and simple types as constructor functions;
  `schema-element(N)` and `schema-attribute(N)` need a global
  declaration of `N`. `urdr_xq_analyze::Program::schemas` gives them to
  the planner, which evaluates them (SA-06, see `evaluation.md`). The
  same namespace imported twice is reported before either import is
  looked for. A union type counts as atomic only when it is pure: no
  facets, and only atomic or pure union members. A module that imports
  a library module must have in scope every schema type, and every
  element and attribute declaration of `schema-element()` and
  `schema-attribute()`, that the library's public function signatures
  and variable types name (`XQST0036`, XQuery 1.0 only).
  `validate type T` needs `T` in scope (`XQST0104`).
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

## XQuery Update

With `StaticContext::update`, the analyzer also checks the static rules of
the XQuery Update Facility 3.0: which expressions are updating, simple or
vacuous and where each may stand (`XUST0001` and the rest). See
[update.md](update.md).

## XQuery Full Text

The analyzer also resolves names inside full-text selections and checks
the static rules of XQuery and XPath Full Text 3.0 (`FTST0019` and the
rest). See [xquery-full-text.md](xquery-full-text.md).
