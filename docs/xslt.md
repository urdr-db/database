# Inside XSLT (`urdr-xslt`)

This page is for people changing Urdr's XSLT 3.0 support. To run
stylesheets, see the guide page
[Running XSLT stylesheets](guide/xslt.md). The plan and its acceptance
tests are in `docs/work-packages/xslt.md`; conformance is measured with
the W3C suite ([testing/xslt30](testing/xslt30.md)).

## One engine for XQuery and XSLT

XSLT and XQuery share most of their machinery: XPath expressions, the
data model, the function library, serialization. Urdr has **one**
runtime for both (architecture invariant 11). A stylesheet is not
interpreted by an XSLT-only engine. It is **compiled into an XQuery
syntax tree** that the shared analyzer, planner and evaluator then run
(decision `xslt-shared-engine`).

An everyday comparison: rather than hire a second cook who only reads
French recipes, Urdr translates each French recipe into the kitchen's
own format, so the one cook, and every trick the kitchen has learned,
works for both. Concretely, stylesheets get the query planner's index
use and optimizations for free, and a fix to the evaluator fixes both
languages. Two alternatives were turned down. An interpreter calling the
XPath evaluator per expression would have duplicated the runtime.
Translating to XQuery *text* would have lost error positions and could
not express modes, `next-match` or tunnel parameters cleanly.

## The pipeline

```text
stylesheet text
  └─ tree.rs         read each module with urdr-xml-parse, keep source positions
  └─ compile.rs      static processing, includes/imports, element syntax checks
       ├─ static_eval.rs  use-when, static parameters, shadow attributes
       ├─ names.rs        the XSLT 3.0 element and attribute vocabulary
       ├─ xpath.rs        every expression parsed by urdr-xq-syntax
       └─ pattern.rs      match patterns, checked against the pattern grammar
  └─ analyze.rs      whole-stylesheet checks: unique names, references resolve
  └─ generate.rs     the stylesheet becomes an XQuery main module's syntax tree
  └─ transform.rs    analyze, plan, evaluate on the shared engine;
                     take out xsl:result-document outputs
  └─ output.rs       xsl:output and character maps → serializer parameters
```

1. **Reading** (`tree.rs`). Each module is parsed with `urdr-xml-parse`.
   Comments and processing instructions are dropped, and whitespace-only
   text is stripped except inside `xsl:text` or under
   `xml:space="preserve"`. Every element and attribute value keeps its
   place in the text, so any later error can point there.
2. **Static processing** (`compile.rs`, `static_eval.rs`), in document
   order as the specification orders it. Shadow attributes (`_select`
   and so on) are evaluated. Elements whose `use-when` is false are
   dropped; a top-level element in no namespace that its `xsl:use-when`
   drops is no `XTSE0130`, because it is not there (section 3.13.1).
   Static parameters and variables are evaluated, on the shared
   XPath engine, and converted to their `as` type as a function argument
   is. A static parameter with no value and a type the empty sequence
   does not match is `XTDE0700`; one whose default does not match its
   type is `XTDE0050` (a variable's is `XTTE0570`). `xsl:include` and `xsl:import` bring in their modules,
   imports with lower precedence.
3. **Syntax checks** (`names.rs`). Every XSLT element is checked against
   appendix D of the specification: where it may appear, its attributes
   and their values, and its content. Errors carry W3C codes such as
   `XTSE0010`.
4. **Expressions** (`xpath.rs`, `pattern.rs`). Every expression, pattern,
   sequence type and attribute value template is parsed by
   `urdr-xq-syntax`. Their texts, scattered over attributes and modules,
   are copied into one buffer and each is parsed from its own range of
   it, so parser and analyzer spans map back to line and column in the
   right module. A pattern is parsed as XPath and then checked against
   the narrower pattern grammar. The parsed expression no longer shows
   parentheses, so a predicate pattern must start its text with `.`
   (after any comments): `(.[...])` is `XTSE0340`, as is `/key(...)`.
5. **Cross-checks** (`analyze.rs`): names that must be unique (accumulators
   included, `XTSE3350`), references that must resolve (templates,
   attribute sets, character maps, modes), rules tying an element to its
   parent or siblings, the collations of keys (`XTSE1210`, `XTSE1220`)
   and the accumulators that declarations of one mode name
   (`XTSE0545`). An unknown XSLT instruction without `xsl:fallback` is
   `XTSE0010` even in forwards-compatible mode, and modules may not
   disagree on `input-type-annotations` (`XTSE0265`).
6. **Generation** (`generate.rs`). This is where XSLT becomes XQuery:
   - each **template** becomes a function in a private namespace, taking
     the node it runs on, the focus position and size, a map of
     parameters and a map of tunnel parameters;
   - each **mode** becomes a dispatcher function that tries the rules'
     patterns best first, then falls back to the mode's built-in rule.
     A mode with eight or more rules that name an element is a
     `typeswitch` with a case for each of those names, which calls a
     function trying only the rules that can match an element of that
     name; the engine finds the case of an element by its name instead
     of trying the cases in order
     ([evaluation](query/evaluation.md#evaluation-p1-03-decision-27)).
     For an array the built-in rule of `text-only-copy`, `shallow-copy`
     and `shallow-skip` applies templates to its members. The built-in
     rules of `shallow-copy` and `deep-copy` make copies, with the type
     annotations kept. An element or document node is always a new node;
     a text node, attribute or other node is copied where it may be
     delivered as it is (the `#copies` entry of the tunnel map: in
     temporary output state, and for the initial template or mode when
     the result is raw, by `TransformOptions::raw` or an output
     definition with `build-tree="no"`), and left to the constructor of
     the result tree otherwise, which copies it anyway. The
     `shallow-copy` rule copies an untyped element whole, as `deep-copy`
     does, when no rule of the mode can match a node inside it: always
     when the mode has no rules, and when every rule names the elements
     it matches (at most four names) and the element holds none of them.
     That is looked for once per element the rule reaches, and stops at
     the first one found. A streamed mode, a mode with `typed` or with
     `warning-on-no-match`, and a mode with any rule for other nodes
     (`text()`, `@*`, `*`) copy node by node as before;
     A mode with `typed="yes"` or `"strict"` raises `XTTE3100` for every
     element and attribute, which are all untyped here;
   - a pattern step whose predicates do not depend on position (no
     `position()` or `last()`, and a value that cannot be a number) is
     tested on the node alone, as `self::node()[...]`; one with a
     positional predicate is tested by selecting the
     candidates from the node's parent and checking that the node is
     among them, so positional predicates count siblings. Testing every
     node against all its siblings made applying templates to the many
     children of one element quadratic; a node without
     a parent is tested on its own against a one-step pattern such as
     `b[@x]` (section 5.5.3), and a parentless namespace node against
     `namespace::*`; an error while testing a pattern means the item does
     not match (section 5.5.4). A step that is a union, `x/(a|b)/y`, is
     tested as one path per alternative, and so is a union filtered by
     predicates that do not depend on position, `(a|b)[p]//y` as
     `a[p]//y` and `b[p]//y`; other patterns are tested by selecting
     every match in the document and checking that the node is one of
     them;
   - a template in a **union pattern** becomes one rule per alternative,
     each with its own next rule, which is how `xsl:next-match` works.
     `xsl:apply-imports` goes on to the rules of lower import precedence
     that come from modules imported into the stylesheet level of the
     current rule (section 6.8): each declaration records the lowest
     precedence among those modules (`Declaration::imports_from`), and
     the rules between it and the level's own precedence are the ones
     tried, so a module imported beside the level is not reached;
     a mode's rules are tested best first, and when eight or more of
     them each match elements of one name (the last step of the pattern
     is `child::` with a name test), a map built once per run (`mx{i}_{k}`)
     takes the element's name to a function that
     tests only the rules naming it, together with the rules that name
     no element, in the same order. Rules that name no element are also
     written once as a chain of segments (`mg{i}_{k}_{s}`), and a name's
     function calls the segment of those ranked below its last rule, so
     the generated code grows with the rules and the names, not their
     product. In such a mode a text node tries only the rules whose
     patterns can match one (the last step is `text()` or `node()`, or
     the pattern is not a path of steps, such as `.[...]`), in their
     order, and then does what the built-in rule does with a text node,
     without a call for each segment; a streamed mode, a mode with
     `warning-on-no-match` and `on-no-match="fail"` still call the
     built-in rule. A mode with `on-multiple-match="fail"` or
     `warning-on-multiple-match` keeps the chain of all rules;
     named templates receive the caller's current mode and rule through
     hidden entries in the tunnel map, but only those that use them:
     a named template with `apply-templates mode="#current"`,
     `next-match` or `apply-imports`, or one that calls such a template
     by name. Other calls pass the tunnel map as it is, and a call with
     no tunnel parameters of its own does not merge a new map;
   - `xsl:function`, global variables and parameters become prolog
     declarations; sequence constructors become sequences, `let`
     clauses and constructors. Global variables are declared each after
     those its declaration refers to. Only a reference the declaration
     leaves free counts: a name bound inside it, by `for`, `let`, `some`,
     `every`, the parameter of an inline function, or a local
     `xsl:variable` or `xsl:param` before the reference, is that binding
     and not the global variable, even when the global variable has the
     same name (`<xsl:variable name="i" select="for $i in 1 to 3 return
     $i * 2"/>`). A free reference to the variable in its own declaration
     is `XPST0008` (section 9.5), a circle of free references `XTDE0640`. A static variable is given the value it
     had when the stylesheet was compiled, as a static parameter is, so
     a variable of higher import precedence that is not static and has
     the name of a static one its expression used does not change it.
     The compiled stylesheet keeps those values in the form that
     crosses threads (`static_eval::KeptStatics`, decision
     `values-per-thread`), since it may be kept for requests that run
     on other threads, and each run reads them as values of its own.
     An attribute value template makes each expression's value into a
     string as simple content with a space between items (section 5.6),
     so adjacent text nodes join without a space; with XSLT 1.0
     behaviour only the first item of the atomized value is used
     (section 5.6.1). A function declared
     `new-each-time="no"` is marked `memo`: a call whose arguments
     hold only nodes and atomic values reuses the result of an earlier
     call with identical arguments (the same nodes, atomic values of the
     same type and equal by `op:same-key`) for the rest of the run, so
     the same nodes come back (section 10.3.2). `cache="yes"` on a
     function that is not declared deterministic (it is proactive by
     default, so each call must behave as if it ran the body) is marked
     `memo-unobserved`: a result is kept only when the call made no new
     node and wrote no `xsl:message`, so that reusing it cannot be told
     from a second run. New nodes are counted across all threads, so
     work elsewhere can keep a result from being kept, never the other
     way round;
   - `xsl:key`, `xsl:attribute-set`, `xsl:for-each-group`, `xsl:iterate`,
     `xsl:number` and `xsl:analyze-string` are generated from XQuery
     templates with holes for the stylesheet's own expressions;
     `xsl:analyze-string` calls the engine function
     `urdr:analyze-string`, which allows a regex that matches an empty
     string, as XSLT 3.0 does (decision `analyze-string-zero-length`).
     Templates called in `xsl:matching-substring` read the captured
     substrings for `regex-group()` from a hidden `#regex` tunnel entry,
     which `xsl:non-matching-substring` removes. A key indexes namespace
     nodes only when one of its patterns can match one (its last step is
     on the namespace axis or tests `namespace-node()`). A key whose
     values compare by codepoints and that is not `composite` is built
     once per tree as a map, in a function the evaluator keeps the
     result of (`%Q{urn:urdr:internal}memo`); `key()` then looks the
     values up and checks the nodes found with the same comparison as
     the tree walk, so it gives the walk's answer without reading the
     whole tree on every call. Numbers are filed as `xs:double`, strings,
     untyped values and URIs as strings, other types under one shared
     entry. When every alternative of every pattern of a key names the
     elements it matches (`a | n:b[@n]`), the map is built from those
     elements only, each still tested against the patterns, instead of
     from every node and attribute of the tree. Other keys walk the tree
     on each call. `xsl:number
     level="any"` without `from` indexes the nodes it may count once per
     tree in the same way (`nx{i}`, kept with `memo`). With a `count`
     pattern that refers to no variable, the index is a map from the
     `generate-id` of each node the pattern matches to its number; a
     node the pattern does not match is found by a binary search
     (`nbefore`) in the array of the counted nodes. With the default
     `count` (nodes of the kind and name of the node numbered), one pass
     lists the tree's elements by name (`nx{i}e`; `nx{i}o` lists the
     other nodes by kind, when one of them is numbered), and the map
     from `generate-id` to number is made per name, the first time a node
     of that name is numbered (`nx{i}p`), so numbering one kind of
     element does not number every node of the tree. `level="single"` and
     `"multiple"` index each parent's counted children the same way
     (`ns{i}`), so the place of a node among its siblings is a lookup
     instead of a count of the siblings before it. Without `from`, no
     start of the numbered range is looked for and the nodes counted are
     found from the node numbered upwards, instead of by testing each of
     its ancestors on each call: with the default `count` they are the
     node itself (`"single"`) or, for an element, it and its ancestors
     of the same name (`"multiple"`); with a `count` pattern, a
     generated function (`nm{i}`) gives the place of the nearest counted
     node (`"single"`), or the numbers of the node's parent followed by
     its own place, kept with `memo` so the ancestors shared by many
     numbered nodes are tested once (`"multiple"`). An attribute or
     namespace node, a `from`
     pattern with `level="any"`, or a pattern with variables counts the
     nodes before it, as before. The numbers are written by one call of
     `urdr:format-numbers`, which reads the format tokens, the
     separators, `lang`, `ordinal` and the grouping attributes natively
     instead of in generated XQuery (about 40 µs for each `xsl:number`
     before). A number given with `value` is `xs:integer(round(number($V)))`
     (section 12.1) for strings, untyped values and doubles; an
     `xs:integer` is taken as it is and an `xs:decimal` is rounded as a
     decimal, so a value past 2^53 keeps its digits, which `fn:number`
     would change (decision
     [`xsl-number-exact-integers`](decisions/xsl-number-exact-integers.md)).
     The exceptions page lists this as a departure;
   - a computed attribute or element name with the prefix `xmlns` and a
     `namespace` attribute is made without that prefix, so the
     constructor picks another. A name written without a value template
     (`<xsl:attribute name="class">`), with a fixed `namespace` or none,
     is resolved when the stylesheet is compiled; a wrong one is still
     checked, and reported, when its instruction runs. A name worked out
     at run time that has no prefix, the usual case, is checked as an
     `xs:NCName` and made in the namespace given, the default namespace
     (elements) or none (attributes), all known when the stylesheet is
     compiled; only a name with a prefix, or a wrong one, is taken apart
     and looked up in the namespaces in scope;
   - the content of an element that may hold attributes made by
     instructions goes through `urdr:attributes-first`, which applies
     XSLT's rules for them (section 11.1.3): a later attribute replaces
     an earlier one of the same name, and an attribute after other
     content is `XTDE0410`. The element constructor applies these rules
     itself while it builds the content into the element, so the content
     is not collected first and the nodes in it are not copied
     (`Lead` in `urdr-xq-exec`'s `construct.rs`);
   - `xsl:result-document` leaves a marker map in the result. Markers
     rise past element constructors, and `transform.rs` lifts them out
     as secondary results; a marker in the content of another (a nested
     `xsl:result-document`) becomes a result document of its own. The
     generated code does nothing for the rising: a stylesheet with an
     `xsl:result-document` is lowered with the marker's key as
     `LowerOptions::rising_maps`, and the engine's element constructor
     then leaves a marker out of the content and gives it after the
     element. So the elements of such a stylesheet are built in place
     like any others (before, the content of each element that applies
     or calls templates was computed first and tested for markers, and
     its nodes were copied into the element). A marker that would end
     in a document node (`xsl:document`) is the error it was. With
     `validation` or `type`, the instruction also validates its content
     as a document where it stands, so that an `xsl:try` around it
     catches an invalid result; `transform.rs` validates the tree it
     builds, which is the one that keeps the annotations. A result is
     named by its `href` resolved against the base output URI: that is
     the base URI of its document node (the base output URI itself for
     the principal result), two results with the same one are
     `XTDE1490`, and one that names the base output URI is the principal
     result, as an empty `href` is. Without a base output URI the `href`
     counts as written. A result written to a URI the stylesheet also
     read is `XTDE1500`: when the stylesheet has an `xsl:result-document`,
     `transform` notes the URI of each document or text `fn:doc`,
     `fn:document` and `fn:unparsed-text` read (`ReadDocuments`, around
     the host's documents) and compares the results' URIs with them when
     the transformation ends. Only the same absolute URI counts, and the
     principal result is not checked. The markers are not part of a
     template's result: a template with `as` whose body may hold them
     checks its type on the other items and passes the markers on.
     In a stylesheet that also has an `xsl:try`, a result document that
     was finished stays when a later error is caught (decision
     `result-documents-in-try`), though the error drops the value of the
     `xsl:try` and the markers in it. There each marker goes through
     `urdr:result-document` with its resolved URI once its content is
     evaluated: the evaluator notes it for the run and raises `XTDE1490`
     at that call for a URI that is taken, so an `xsl:catch` sees the
     error with the place of the instruction. The module ends with one
     more map, whose `#finished-result-documents` entry is
     `urdr:result-documents()`; `transform.rs` takes it out of the
     result and adds the markers the result no longer has. A marker
     carries its URI under `uri`, which tells those apart. A stylesheet
     without `xsl:try` is generated as before, and its second result
     with one URI is found when the transformation ends;
   - `current-output-uri()` reads another hidden tunnel entry, set to the
     base output URI for the initial template or mode and to the
     resolved `href` inside `xsl:result-document`. The content of a
     variable or parameter, a sort key or a merge key passes the tunnel
     on without it and with a `#temporary` and a `#copies` entry
     (temporary output state), and a tunnel that has the `#temporary`
     entry already is passed on as it is: the three entries only change
     together; in functions, global variables, keys and patterns the call
     is simply `()`. `xsl:result-document` in temporary output state is
     `XTDE1480`, known statically in variables and functions and from
     the `#temporary` entry in a template. Its markers also rise out of
     the content of attributes, text, comments, processing instructions
     and namespace nodes, where they are not part of the value;
   - a computed `order`, `data-type` or `collation` on `xsl:sort` is
     evaluated once around the instruction; a computed order becomes two
     `order by` keys, one per direction, of which only the chosen one is
     not empty, and a computed collation sorts strings by
     `collation-key`;
   - `xsl:on-completion` runs as the body of an inline function called at
     once, so its focus is absent;
   - the entry point `Entry::Mode(None)` is the default mode and
     `Entry::Mode(Some(xsl:unnamed))` the unnamed mode. Another mode must
     be public (`XTDE0045`); the default mode is always eligible. In a
     package, a mode without `xsl:mode` is public when template rules
     name it (bug 29827) and private when only `xsl:apply-templates`
     does;
   - accumulators apply only to the trees section 18.2.2 says. The
     initial match selection takes those its initial mode's
     `use-accumulators` names (none without an `xsl:mode` declaration),
     and so does a document `xsl:source-document` or an `xsl:merge-source`
     reads. Every accumulator applies to other trees: temporary trees and
     documents from `doc`, `document` and `collection`. The generated code
     marks a restricted tree with `urdr:use-accumulators`, and
     `accumulator-before` and `accumulator-after` check it with
     `urdr:accumulator-applicable` (`XTDE3362` when the accumulator does
     not apply). A streamed document is read whole, so an accumulator not
     declared streamable may apply to it too, which the specification
     allows. A copy made with `copy-accumulators="yes"` keeps the nodes
     themselves (below), so it keeps their accumulators. The copies that
     `fn:copy-of` and `fn:snapshot` make, and validated copies with
     `copy-accumulators="yes"`, are recorded with
     `urdr:copy-accumulators`; `accumulator-before` and `accumulator-after`
     on a node of such a copy read the values of the node it was copied
     from (found with `urdr:accumulator-original`), and only the
     accumulators that apply to the original apply to the copy;
   - circularities that would otherwise recurse until the stack runs out
     are errors: an accumulator rule that needs its own accumulator's
     value at the node it is computing, directly or through other
     accumulators, is `XTDE3400`, and a key whose pattern or `use` needs
     the key itself is `XTDE0640`. A value that is known already, such as
     the value before a node in a rule of the node's end phase, is no
     circularity. A rule whose `select` asks for its own value wherever
     it fires (`$value + accumulator-before('a')` in a start rule of `a`:
     a call in an operand of arithmetic or of `,`, with the rule's own
     focus) is reported when the stylesheet is compiled, which section
     18.2.1 allows; a call under a condition, in a path or in a predicate
     is left to the run. The values of an accumulator for a tree are found in
     one visit of the tree, the first time one is asked for: `acc{i}-all`
     returns a map from the `generate-id` of each node to its values
     before and after, and the evaluator keeps it (`memo`), so a thousand
     calls of `accumulator-before` read a 200 KB document once (they took
     75 seconds when each call walked from the root, now 0.2). When a
     rule fails, or asks for its own accumulator while the tree is being
     visited, the call falls back to that walk, which stops at the node
     asked for: the values before a failing node are still found, and
     the error is raised at the node that has it. `accumulator-before`
     and `accumulator-after` without a context item are `XTDE3350`, and a
     value that does not match the accumulator's `as` is `XPTY0004`. The
     generated code computes each accumulator value and
     each key's index through `urdr:guard`. An error in a pattern still
     means no match, but these two pass through. A local variable nothing
     refers to is not evaluated, so a circularity through it is no error;
     its expression is still compiled, for its static errors;
   - `xsl:copy` with `select` clears the current template rule, as the
     other instructions that change the focus do, so `xsl:next-match` or
     `xsl:apply-imports` inside it is `XTDE0560`;
   - an attribute set is a function `as{i}($ctx, $pos, $last, $tunnel)`.
     Its attributes are evaluated with the focus of the instruction that
     uses the set, so `position()` and `last()` are the caller's (section
     10.2.2), and the current mode and current template rule stay the
     caller's (section 6.8): `mode="#current"`, `xsl:next-match` and
     `xsl:apply-imports` in a set work as in a named template, through
     the same entries of `$tunnel`. A set passes no tunnel parameters on
     (section 10.1.3), so `$tunnel` holds nothing else. Only a set that
     uses one of these instructions, `xsl:call-template` or another such
     set gets the caller's state; the others get a constant map;
   - a pattern has no captured substrings: `regex-group()` in a pattern
     is the empty string, also in `group-starting-with` inside
     `xsl:matching-substring` (section 5.5.4);
   - `element-available` with an unprefixed name uses the default
     namespace declared where the expression is (`xmlns="..."`), so
     `element-available('value-of')` is true on an element that makes
     the XSLT namespace the default;
   - inside `xsl:try`, the errors the engine raises in its own terms
     have their XSLT codes, so that `xsl:catch errors="err:XTDE0450"`
     and the like catch them: a function item in element content
     (`XTDE0450`), an attribute or namespace in a document node
     (`XTDE0420`), conflicting namespaces (`XTDE0430`, `XTDE0440`), a
     circular variable (`XTDE0640`), sort keys that cannot be compared
     (`XTDE1030`). Outside `xsl:try` the transformation maps them when it
     ends, as before;
   - `xsl:try` with `rollback-output="no"` cannot take back what it
     wrote (decision `try-without-rollback`). In final output state,
     what an instruction of its body delivers counts as written when
     the instruction ends, and an error in a later instruction that one
     of its `xsl:catch` clauses would catch is raised as `XTDE3530`,
     which an `xsl:try` further out can catch. The error is still caught
     when nothing was written yet, in temporary output state (a
     variable, a function, a template called from one), with `select`,
     and with `xsl:on-empty` or `xsl:on-non-empty` in the body. The
     generator gives each instruction of such a body a variable that
     says whether one before it delivered anything
     (`committed_constructor`), and reads the output state from a flag
     in the tunnel parameters. The result is still held until the
     `xsl:try` ends;
   - `xsl:catch` tells where the error was raised: `$err:module` is the
     URI of the stylesheet module, `$err:line-number` and
     `$err:column-number` the line and column in it, both from 1. For an
     error in an expression that is where the failing part of the
     expression is written. For an error an instruction raises itself (a
     value that does not match `as`, `xsl:message terminate="yes"`, an
     invalid name, a failed validation) it is the start tag of the
     instruction, of the `xsl:variable` or `xsl:param`, or of the
     `xsl:template` whose result or context item is wrong. A function
     result or argument of the wrong type is an error of the function
     call, and an error in the target expression of `xsl:evaluate` one of
     the `xsl:evaluate`. The three are empty where no place is known, as
     for an error of a stylesheet that `fn:transform` runs. The evaluator asks
     `DynamicContext::error_places` with the span of the failing
     operator: a span inside the expression texts is an expression, and
     the generator gives the code of each instruction a span past them
     that numbers the instruction (`Generated::places`). The code that
     gives an engine error its XSLT code has no place, so the error it
     raises again keeps the place of the first;
   - `xsl:merge`: a source with `for-each-source` and `streamable="yes"`
     merges snapshots of the selected nodes, whether or not it is
     streamed (section 15.4), so the ancestors of an item are there and
     their other children are not. An input that is not in order is
     `XTDE2220` at the group the merge has reached when it meets the
     item out of order: the groups before it run first, so an error in
     one of them is the one reported. `for-each-source` takes strings
     (`XPTY0004` for other values), and a type error in reading an input
     keeps its code instead of becoming `XTTE2230`;
   - `xsl:source-document` with an `href` that is not a valid URI is
     `FODC0005`, and `document()` and `xsl:source-document` accept a
     fragment identifier that names an element by its ID;
   - a static expression may read the stylesheet's own modules with
     `doc('')` or `doc('module.xsl')`: they are the modules as compiled,
     found in `StaticScope::modules`. No other document can be read
     while the stylesheet is compiled;
   - a static expression can call `fn:transform` (decision
     `static-expressions-transform`): the host's processor runs it
     (`CompileOptions::static_host`), within the limits the host gives,
     and a stylesheet that did so is not kept in the compile cache.
     Without a processor the function has none (`urdr:NIMP0001`). The
     called stylesheet's static expressions may do the same, eight
     deep; deeper is `urdr:LIMT0002`, which is what a stylesheet that
     transforms itself there gets;
   - a function that a transformation returns with raw delivery can be
     called while the run that made it is kept (`KeptRun`, see
     [evaluation](query/evaluation.md)). `run_kept` evaluates a raw
     result with `evaluate_kept`, and `call_transform_kept`, behind
     `Transformer::transform_kept`, hands the run to the caller when the
     result holds a function, in a map or an array too. A query or a
     stylesheet that called `fn:transform` holds it until it ends. A
     static variable's value is evaluated the same way
     (`static_eval::evaluate_keeping`) and the compiler holds the run
     until the stylesheet is compiled, so later static expressions can
     call the function. The compiled stylesheet then takes the runs
     over (`Stylesheet::kept`) and holds them as long as it and its
     copies live, so a template can call the function of a static
     variable, on any thread: one a transformation returned, or an
     inline function that reads other static variables. Such a call
     runs in the kept run, with the access, the stop signal and the
     limits of the compilation, so a stylesheet that keeps a run is not
     kept in the compile cache either. A used package's static
     variables are evaluated again when the stylesheet runs;
   - `xsl:evaluate` in a stylesheet that imports a schema evaluates with
     the schema's types when `schema-aware` is true (`xpath:evaluate`
     takes it as the boolean option `schema-aware`);
   - `xsl:global-context-item` becomes a check in front of the entry
     point: `XTDE3086` when a required context item is missing,
     `XTTE0590` when it is not of the declared type. The declarations of
     the modules must agree (`XTSE3087`, types compared without spans).
     With `use="absent"` each global variable's value is the body of a
     function item called at once, so its focus is absent. The global
     variables of a used package always run that way, because a library
     package has no global context item, and a used package that
     declares `use="required"` is `XTTE0590`;
   - `xsl:context-item` checks the template's context item with
     `instance of`, without converting it (`XTTE0590`); with
     `use="absent"` the body runs without a focus. Its static rules
     (`XTSE0020`, `XTSE3088`) are in `analyze.rs`;
   - a template parameter converts a supplied value to its type with
     `XTTE0590` and its default with `XTTE0600`. A parameter with an
     `as` type that excludes the empty sequence and no default is
     implicitly mandatory: when no value is given it raises `XTDE0700`,
     and in `xsl:iterate` it is the static error `XTSE3520`;
   - `xsl:map` merges its content with duplicates rejected: an item that
     is not a map is `XTTE3375`, a repeated key `XTDE3365`;
   - an instruction or variable whose base URI differs from the code
     around it (an `xml:base` in the stylesheet) runs under the pragma
     `urdr:static-base-uri`, so that `resolve-uri`, `doc` and the nodes it
     constructs use that base URI;
   - a copy keeps the base URI of its original, not that of the
     instruction (section 11.9.1). The engine's deep copy does that for
     `xsl:copy-of`, `fn:copy-of` and validated copies. The element or
     document constructor of `xsl:copy`, of the built-in `shallow-copy`
     rule and of the ancestors `fn:snapshot` rebuilds runs under the
     pragma `urdr:copy-base-uri`, which names the node copied; a
     document copied that way also keeps its unparsed entities. An
     element with an `xml:base` attribute of its own resolves it against
     the base URI of the instruction. `xsl:copy` of a text node,
     attribute or other node copies it where the result may be delivered
     as it is (a variable or template with `as`, a function, and at
     run time the `#copies` entry of the tunnel map), as `xsl:copy-of`
     does;
   - a literal result element carries the stylesheet's namespaces as
     namespace nodes, the default namespace included when its own name
     has a prefix. `inherit-namespaces="no"` on it, `xsl:element` or
     `xsl:copy` makes the content first and copies it in under the
     pragma `urdr:copy-namespaces preserve, no-inherit`. `xsl:copy` of
     an element takes the element's namespaces from
     `urdr:in-scope-namespaces`, one call that gives them in the order
     the element declares them, so the copy declares them in that order
     too;
     `copy-namespaces="no"` on `xsl:copy` leaves out the element's own
     namespaces, and on `xsl:copy-of` copies each node with
     `transform with {}` under `no-preserve`. With
     `copy-accumulators="yes"` that copy is not made, since a copy would
     lose the accumulator values, so the nodes keep their namespaces.
     Where the result of `xsl:copy-of` is kept as it is (a variable,
     template or function with an `as` type), it is copied with
     `transform with {}` too, so that the copies are new nodes; a copied
     document node keeps its unparsed entities. In a template without
     `as` that is known only when it runs: the template may be called
     for the content of a variable or function with `as`, or for a raw
     result, so there `xsl:copy-of` copies when the tunnel map has the
     `#copies` entry and hands over the nodes themselves when a
     constructor is about to copy them. The content of an
     `xsl:result-document` that sets `build-tree="no"` itself is not
     told so: its copies are made only when the whole result is raw;
   - `xsl:evaluate` calls the engine function `xpath:evaluate` (decision
     `xsl-evaluate`) with the element's namespaces and
     `xpath-default-namespace`, or the in-scope namespaces of the
     `namespace-context` node; its base URI and default collation; the
     parameters as variables, a `with-params` entry winning over an
     `xsl:with-param` of the same name; the context item; the
     stylesheet functions with public or final visibility as function
     items; and, as the `function-lookup` option, a function that gives
     the XSLT functions by name and arity, which `fn:function-lookup`
     in the target expression asks for what the engine does not have
     (decision `evaluate-function-lookup`). The target expression cannot
     call those by name (section 10.4.1), and a private function of the
     stylesheet is found neither way. It checks the attributes first (`XTTE3210`, `XTTE3170`,
     `XTTE3165`, `XTDE0030`), turns a static error of the target
     expression into `XTDE3160` and converts the result to the `as`
     type;
   - `fn:stream-available` is true when `fn:doc-available` is, and
     also when the resource is XML as far as the start tag of its
     outermost element (`urdr:xml-starts`), which is as far as the
     function looks (section 18.1.3): a document that goes wrong later
     is found out when it is read;
   - `fn:transform` in a stylesheet runs on the processor the caller
     passes in `TransformOptions::transformer` (the QT3 runner passes its
     own); without one it is `urdr:NIMP0001`, as in a stylesheet that
     `fn:transform` itself runs;
   - `fn:load-xquery-module` in a stylesheet loads the XQuery library
     modules the caller offers in `TransformOptions::modules` (the QT3
     runner offers the resources of a test's environment whose media
     type is `application/xquery`, by their URIs); without them the
     function is switched off (`FOQM0006`), as in every static
     expression, which calls nothing of the host. A stylesheet that
     `fn:transform` runs gets the modules its host offers for it
     (`TransformHost::modules`, none by default). The engine offers the
     modules stored in the databases to every stylesheet it runs, as it
     does to queries (decision
     [`stylesheet-query-modules`](decisions/stylesheet-query-modules.md));
   - `exsl:node-set` (EXSLT's common module), which XSLT 1.0
     stylesheets such as DocBook's call on result tree fragments, returns
     nodes as they are and other items as text nodes;
     `function-available('exsl:node-set')` is true;
   - `exsl:document` (EXSLT's common module, the `xsl:document` of the
     XSLT 1.1 draft), with which the same stylesheets write their
     chunks, is compiled as `xsl:result-document` (decision
     `exsl-document`): same attributes, with `version` read as
     `output-version`; its `xsl:fallback` children are left out, and
     `element-available('exsl:document')` is true. The namespace must
     be among the extension namespaces, as for any extension
     instruction; otherwise the element is a literal result element;
   - in backwards- or forwards-compatible mode, a call to a function in
     a namespace that neither the engine nor the stylesheet has functions
     in raises `XTDE1425` when it is evaluated, not `XPST0017` when the
     stylesheet is compiled, so calls guarded by `function-available`
     work (sections 3.9 and 24.1.2). An extension instruction runs the
     content of its `xsl:fallback` children. A reserved namespace in
     `extension-element-prefixes` is `XTSE0800` when an element in that
     namespace is used as an instruction, and `XTSE0085` otherwise;
   - `xsl:comment` puts a space after each `-` that another `-` follows
     or that ends the text, and `xsl:processing-instruction` one between
     the `?` and `>` of `?>`, where XQuery's constructors would raise an
     error (sections 11.6 and 11.7);
   - `fn:copy-of` becomes a typeswitch that constructs a copy of each
     node, and `fn:snapshot` rebuilds the node's ancestors, outermost
     first, with their names, attributes and namespaces, puts a copy of
     the node in the innermost one, and returns that copy from the new
     tree (for an attribute or a namespace node, the one of the same
     name on the copied parent). The copied node keeps its type
     annotation, as with `fn:copy-of`; the rebuilt ancestors are
     `xs:anyType`. A node without a parent is copied as
     by `fn:copy-of`, and items that are not nodes pass through;
   - `fn:unparsed-entity-uri` and `fn:unparsed-entity-public-id` call the
     engine functions `urdr:unparsed-entity-uri` and
     `urdr:unparsed-entity-public-id` (decision `unparsed-entity-functions`) with
     the context node or the second argument, after checking that there
     is a node and that its root is a document node (`XTDE1370`,
     `XTDE1380`). A reference such as `unparsed-entity-uri#1` becomes an
     inline function that keeps the context node of the reference;
   - references to the XSLT functions (`copy-of#1`, `current#0`,
     `system-property#1`, `key#2` and the rest) become inline functions
     that call them, capturing the context item where the function reads
     it (`key#2` searches the document of the context item the reference
     was made with).
     Those whose focus does not exist inside a function item
     (`current#0`, `current-group#0` and the merge functions) raise
     their dynamic error when called. `fn:function-lookup` looks up the
     XSLT functions by name and arity first and passes other names to
     the engine. A static expression can refer to
     `available-system-properties#0` and look it up in the same way; the
     other XSLT functions take a name that must be a string literal
     there. In a used package it finds the package's own functions
     as the package declares them (private ones under their hidden
     names, overridden ones without the override), built-in functions,
     and nothing else. `function-available` with a name outside the
     standard namespaces, or with a computed arity, is decided when it
     runs, so it finds stylesheet functions; outside `use-when` it also
     knows the functions XSLT adds (`current`, `key` and the rest);
   - simple content (attribute values, text value templates, comments,
     processing instructions) merges adjacent text nodes before joining
     the items with the separator (section 5.7.2). One built-in function,
     `urdr:simple-content`, does it for each `xsl:value-of`,
     `xsl:attribute`, comment and processing instruction. Content that
     can only be text nodes made from one string each (literal text,
     `xsl:text` and `xsl:value-of`, in sequence or under `xsl:if` and
     `xsl:choose`) is not built as nodes at all: the instruction takes
     the strings joined, as the merged text node would hold them;
   - `xsl:for-each-group` with the codepoint collation (no `collation`,
     or the codepoint collation by name) finds its groups with one
     built-in function, in one pass over the keys of the population:
     `urdr:group-by` for `group-by` without `composite`, and
     `urdr:group-adjacent` for `group-adjacent`. A key that is plainly
     one atomic value for every item (a call of `string`, `lower-case`,
     `count` and the like, `||`, a comparison with `=`) is handed to
     the function as it is; any other key as one array for each item,
     since an item may then have no key or several. With another collation,
     and for composite `group-by` keys, generated code compares each
     key with the keys of the groups found so far. Without `xsl:sort`
     the groups are not sorted at all;
   - sort keys are evaluated with the sorted item as the context item,
     its position as `position()` and the population size as `last()`.
     `lang` and `case-order` without a `collation` choose the UCA
     collation with that language and `caseFirst`, for `xsl:sort` and
     `xsl:merge-key` alike. A computed `collation` on `xsl:merge-key` is
     evaluated once; string keys are then sorted and grouped by their
     `collation-key`, kept beside the key that `current-merge-key()`
     returns;
   - a mode's `warning-on-no-match` and `warning-on-multiple-match` call
     `fn:trace` with a warning label. The `Messages` sink keeps them in
     order with the `xsl:message` output, as `Note::Warning`
     (`Messages::take_all`; `take` and `take_warnings` take one kind).
     The engine returns them as messages that start with `warning: `.
     The built-in rules the streaming executor applies itself report
     none;
   - engine errors whose XQuery code differs from the one XSLT names
     are mapped in `transform.rs`: a namespace node for the default
     namespace on an element in no namespace is `XTDE0440`, bad
     document content `XTDE0420`, sort keys that cannot be compared
     `XTDE1030`, and a function result of the wrong type `XTTE0780`.
   - `key()` searches only trees whose root is a document node
     (`XTDE1270`), and `current-grouping-key()` in a group made by
     `group-starting-with` or `group-ending-with` is `XTDE1071`;
   - `document()` resolves a relative reference against the base URI of
     its second argument; without one, against the base URI of the node
     that holds the reference, and for a string against the
     stylesheet's. Where that node has no base URI, as a parentless text
     node or a source parsed without one, the reference is `XTDE1162`.
     The server and the offline transformer give a source that is sent
     without a place the stylesheet's base URI (decision
     `sent-source-base-uri`). Spaces in the reference are escaped;
   - `current()` where there is no context item, as in a function body
     or a named template the transformation starts in without a source,
     is `XTDE1360` when the call is evaluated;
   - with XSLT 1.0 behaviour, `xsl:value-of` with a `separator` keeps
     every item, and a key declared in that mode compares its values as
     strings. Attribute value templates, variable values and sort keys
     take the first item of a sequence; in the engine, `to` takes the
     first item of each operand and `subsequence` converts its
     arguments to numbers.
7. **Running** (`transform.rs`). The generated module is analyzed,
   planned and evaluated like any query. The static errors of
   expressions are found here, in `prepare`, before anything runs: a
   variable that is not declared or not in scope (`XPST0008`), a
   function that does not exist (`XPST0017`), a type that cannot fit
   (`XPTY0004`). So a tool that checks a stylesheet without running it
   calls `read_stylesheet` and then `prepare`. Such an error says where
   the expression is written (`XsltError::location`: module, line and
   column), found from its span the same way as the place `xsl:catch`
   gives, and the message names a variable as the stylesheet writes it
   (`$err:code`). Source documents are built with
   the stylesheet's `xsl:strip-space` rules applied while parsing
   (`space.rs`), so stripped text nodes never exist and node identity and
   document order stay as the parser made them. Whitespace-only text in
   an element whose type the document's DTD declares with element
   content (`<!ELEMENT list (item*)>`) is left out too, whatever the
   stylesheet declares, unless `xml:space="preserve"` is in force
   (decision `source-element-content`). In a validated source,
   whitespace stays in an element whose type annotation is a simple type
   or a complex type with simple content, whatever the stylesheet
   declares (section 4.4.2): stripping it could make the element
   invalid. Stripping happens while parsing and validation needs the
   whole document, so a host that validates a source reads it twice:
   once with no rules, to validate it and take `SimpleContent::of` the
   result, then with `parse_validated_source`, which strips by the rules
   but for those elements, and it validates that tree for the
   annotations. The suite runner does so. Sources the engine parses for
   a transformation are not validated, and `xsl:source-document` with
   `validation` validates the document after stripping; documents a query reads and
   stored documents keep it. With `build-tree`, the
   raw result becomes a document node as `xsl:document` would make it,
   or, when the output definition sets an `item-separator`, by the
   serializer's sequence normalization: the separator between items,
   atomic values as text (section 2.3.6). Where the whole result is the
   principal result and becomes a tree as it is (the stylesheet has no
   `xsl:result-document`, raw results are not asked for, and there is no
   `item-separator`), the engine builds the result straight into that
   document node (`evaluate_to_document`) instead of handing over a
   sequence whose nodes are then copied into one. The tree is the same.
   Of two errors, one in an item that cannot be part of a tree and a
   later one of the stylesheet's, the first is now reported.
8. **Output definitions** (`output.rs`). `xsl:output` and the attributes
   of `xsl:result-document` become serializer parameters. Without a
   `method`, a result whose first element is an `html` in no namespace
   takes `html`, and one in the XHTML namespace takes `xhtml` (except in
   the principal result of a 1.0 stylesheet), otherwise `xml`. A
   `parameter-document` on `xsl:output` is read with the module loader
   when the stylesheet is compiled; one on `xsl:result-document` is read
   with `fn:doc` when the instruction runs. Its parameters override the
   attributes of the same element. `use-character-maps` on
   `xsl:result-document` adds to the maps of the output definition. A
   zero-length `doctype-system` or `doctype-public` is the same as none,
   so it can override an imported value (erratum E31). An
   `item-separator` of `#absent` is no separator, and on
   `xsl:result-document` it takes away the one of the output definition
   (sections 25.1 and 26); in a parameter document `#absent` is the
   string. A `format` that no
   `xsl:output` declares is `XTDE1460` when the instruction runs, whether
   or not its result is serialized, and when the stylesheet is compiled
   if the format is fixed. Named output definitions are local to their
   package: a used package keeps its own under hidden names. The
   whitespace rules are local to their package as well (section 4.3):
   `xsl:strip-space` and `xsl:preserve-space` of a used package decide
   the stripping of the documents that `doc`, `document`, `collection`,
   `xsl:source-document` and `xsl:merge-source` read from the code of
   that package, and of no others, so one URI can name two document
   nodes in one transformation. `SpaceRules::of` gives the top-level
   package's rules, which the source documents also follow, and
   `SpaceRules::of_package` those of a used package. Only where a used
   package's rules differ from the top-level ones (`SpaceRules::same_as`)
   does anything change: the generator then puts every expression that
   may read a document by URI, and those instructions, in the pragma
   `urdr:documents N` (`Gen::with_documents`), 0 for the code of the
   top-level package; `run` asks the host for the documents of each
   such set (`TransformOptions::package_documents`, a
   `PackageDocuments`) and hands them to the evaluator
   (`DynamicContext::document_sets`). A function item keeps the set of
   the package that made it, and an `xsl:evaluate` compiles its
   expression for the set of its instruction. A host that offers no
   `PackageDocuments` gives a used package the documents of the
   top-level one. The predicates of a pattern are not wrapped: a
   `doc()` there reads the top-level package's documents. A host
   whose documents are trees already, built without regard for the
   rules, calls `rebuild_documents` on its options (`rebuilt.rs`,
   decision `strip-space-read-documents`): each document node read is
   then serialized and parsed again with the rules of the code that
   reads it, once for each set of rules, kept for the transformation
   and counted toward its memory limit; rules that strip nothing give
   the host's own trees. The engine does so for the `Transform` request
   and for `fn:transform` (`TransformHost::documents_keep_whitespace`).
   The offline transformer has its documents as text and parses them
   with `parse_source`. `parse_source_on` is `parse_source` on as many
   threads as the caller says: a large document is read in parts side
   by side ([parser](xml/parser.md#on-several-threads-divide-module)),
   with the same tree and the same errors; a document that is validated
   or has a document type declaration is read on one. On several threads (decision `query-cores`) a
   turn of a divided loop is given a document the host has at hand
   without waiting for the turns before it
   (`AvailableDocuments::doc_at_hand`), and the sets `transform` puts
   around the host's documents pass that on once they have done their
   own part for the document: `ReadDocuments` has noted its URI, the
   copy without type annotations exists (`input-type-annotations="strip"`),
   the copy built with the whitespace rules exists. The first read of a
   document through any of them is made in turn, as on one thread. Decimal
   formats and namespace aliases are local to their package too: the
   unnamed decimal format of a used package is a hidden named one
   (`package::unnamed_format`) that its two-argument `format-number`
   calls name, and a literal result element is renamed by the aliases
   of the package it is written in (`Settings::package`). Two attributes
   of a literal result element that an alias gives the same name are
   `XTSE0813`. Attribute sets that use each other in a circle are
   `XTSE0720` within one package and `XTDE0640`, when they are used,
   across packages. An overriding component must have the same type as
   the one it overrides (`XTSE3070`); two union types with the same
   member types count as the same, and a used package's schema imports
   join the using package's.

## Schema awareness

Urdr is a schema-aware XSLT processor (`schema.rs`, X-04).
`xsl:import-schema` reads its schema documents through the stylesheet's
module loader, from `schema-location` or from an `xs:schema` element
inside the declaration. A namespace with neither names a schema Urdr
knows: the built-in types, or the schemas of the `fn` namespace for the
XML form of JSON and `fn:analyze-string`. All imported documents are
compiled into one schema (`Stylesheet::schema`), assertions included,
which is the in-scope schema definitions of every expression, pattern
and sequence type. `XTSE0215` reports a `schema-location` together with an
inline schema or an inline schema of another namespace, `XTSE0220` a
schema that cannot be read or is not valid.

Which declarations count, and which documents they read (section 3.15):

- Of the declarations for one namespace (or for no namespace), only
  those in the module with the highest import precedence are used; an
  imported module's declaration for the same namespace is ignored.
- A document that two declarations name, or that a declaration names
  and another imported document includes or imports, is read once, so
  importing the same schema twice is no conflict. Two different
  documents that define the same component are `XTSE0220`.
- The document at `schema-location` must have the declaration's
  `namespace` as its target namespace, and none when the declaration has
  no `namespace`: `XTSE0220` otherwise, as for the `xs:import` of the
  specification's synthetic schema document.
- `schema-location` is a hint. A host can know schemas by their target
  namespaces (`ModuleLoader::schema_documents`); a declaration for a
  namespace the host knows imports the host's documents and does not
  read its `schema-location`. No host of Urdr's own does this yet: the
  XSLT test runner uses it for the schemas a test's environment lists.

The `validation` and `type` attributes (and `xsl:validation`, `xsl:type`
and `default-validation`) become `generate::Validation`:

- `strip`, the default, builds untyped nodes, as the prolog's
  `declare construction strip` does;
- `preserve` wraps the constructor in the pragma `urdr:construction
  preserve`, so copies keep their types, and its content in `strip`;
- `strict`, `lax` and `type` pass the nodes the instruction made to
  `urdr:validate` (see [functions](guide/functions.md)), which validates
  elements, documents and attributes as XSLT does: an element without
  cross-checking its IDs, an attribute on its own. Its errors become
  `XTTE1510` (strict), `XTTE1512` (no declaration), `XTTE1515` (lax),
  `XTTE1540` (a type), `XTTE1550` (a document without one element),
  `XTTE1555` (a document whose IDs or IDREFs fail), `XTTE1545` (an
  attribute validated on its own against a QName or NOTATION type, which
  has no namespaces to resolve it) and `XTTE1535` (an attribute given a
  complex type). An element with a bad `xsi:type` is `XTTE1510` even
  under `lax`, since XML Schema assesses it strictly. Identity
  constraints belong to their element, so they fail with the mode's code.
- `preserve` also raises `XTTE0950` for a copy that would lose the
  namespaces its QName or NOTATION content needs: an element copied with
  `copy-namespaces="no"`, or such an attribute copied on its own.

`type="xs:untyped"` builds untyped nodes. `type="xs:untypedAtomic"`
validates an element as an `xs:string` (so one with element children or
attributes is `XTTE1540`) and annotates it `xs:untypedAtomic`; an
attribute has that annotation as it is built (section 25.4.2). Neither
is a schema type.

Validation looks for the declaration of a node in the stylesheet's own
schema first and then in the schemas the host has loaded
(`TransformOptions::validation_schemas`, handed on as
`DynamicContext::validation_schemas`, decision `validate-host-schemas`),
so `validation="strict"` on `xsl:source-document` or `xsl:copy-of` can
validate a document whose schema the stylesheet does not import (section
25.4: schema components may be located in other ways). A type the
stylesheet names still needs `xsl:import-schema`. An unprefixed type name is in the `xpath-default-namespace`.
`xsl:attribute` with a complex type is `XTSE1530`. `xsl:copy` validates
its copy too. `xsl:copy-of validation="strip"` makes untyped copies
itself where the enclosing constructor keeps types (a temporary tree, or
`default-validation="preserve"`); elsewhere that constructor strips them.
Under `strip` a copy keeps the `is-id` and `is-idrefs` properties of the
original, so `id()` and `idref()` still find it: the stylesheet is
lowered with `LowerOptions::strip_keeps_ids`, which XQuery leaves off.
`fn:copy-of` copies as `xsl:copy-of validation="preserve"` does.

`xsl:result-document` with `validation` or `type` validates the result
tree in `transform`, after it is built: `XTTE1550` for a document without
exactly one element child, `XTTE1512` for `strict` without a declaration
(or `xsi:type`) of the element, then the codes above. The instruction
raises the same errors itself first, where `xsl:try` can catch them. On

`xsl:source-document` and `xsl:merge-source` (with `for-each-source`;
elsewhere `XTSE0020`) `validation` and `type` validate the documents read.

`type` and `validation` together are `XTSE1505`, a type that is neither
built in nor imported `XTSE1520`. A temporary tree keeps the types of the
nodes its content made (section 9.4). Patterns such as
`schema-element(E)` and `element(E, T)` have priority 0.25, and
`element(*, T)` 0. A mode with `typed="yes"`, `strict` or `lax` raises
`XTTE3100` for an untyped element or attribute, one with `typed="no"`
`XTTE3110` for a typed one. In a mode with `typed="strict"` or `"lax"`
an element name that begins a pattern (`E`, `//E`, `E/F`) means
`schema-element(E)` when the schema declares `E`; under `strict` an
undeclared name is `XTSE3105`. `schema-attribute(A)` patterns match on
the attribute axis. `input-type-annotations="strip"` in any module strips
the types of the source documents: the initial match selection, the
global context item and every document `doc()`, `document()` and
`collection()` read, each tree through one untyped view
(`urdr_xdm::strip_type_annotations`) so that its nodes stay identical.
`element(*, U)` and `attribute(*, U)` for a union type `U` without facets
also match nodes of its member types. `type-available` knows the atomic
types, `xs:anyType`, `xs:anySimpleType`, `xs:untyped`, the built-in list
types and the imported schema's types; an unprefixed name is in the
`xpath-default-namespace`.

A cast to a schema type derived from `xs:QName` or `xs:NOTATION` (`cast
as`, `castable as` or the constructor function) runs inside the pragma
`urdr:namespaces`, which gives it the namespaces of the stylesheet element
(see [evaluation](query/evaluation.md)). `xs:QName` and `xs:NOTATION`
values cast to such types as they are, and a NOTATION casts to `xs:QName`.
An untyped value that a general comparison compares with an `xs:QName`
(`@ref = node-name(.)`) is cast with the namespaces of the element the
expression is written on, and an unprefixed one is in the
`xpath-default-namespace`: the transformer gives the evaluator the
namespaces of each expression (`DynamicContext::expression_namespaces`),
which `XPathText` records as the stylesheet is compiled.
`system-property('xsl:is-schema-aware')` is `yes`.

## Streamability

`streamability/` implements the streamability analysis of section 19
(X-05). It runs when `CompileOptions::streamability` is set, after the
static checks, and raises `XTSE3430` for a construct declared
streamable that is not guaranteed streamable:

- template rules of a mode declared with `streamable="yes"` (the last
  `xsl:mode` declaration of a name wins), their match patterns
  (which must be motionless) and their bodies (grounded, with at most
  one consuming operand);
- `xsl:source-document streamable="yes"` and streamed `xsl:merge-source`;
- `xsl:accumulator streamable="yes"`: the `initial-value` and each rule's
  `select` or content, type-adjusted to the accumulator's `as`;
- stylesheet functions with a `streamability` category (`absorbing`,
  `inspection`, `filter`, `shallow-descent`, `deep-descent`, `ascent`);
  a category on a function without parameters is `XTSE3155`. The body
  must have the posture its category names: grounded for `absorbing`
  and `inspection`, striding for `filter` and `shallow-descent`,
  crawling for `deep-descent`, climbing or grounded for `ascent`;
- an instruction with XSLT 1.0 behaviour (an effective `version` below
  2.0) in any of these: it is roaming and free-ranging, whatever the
  instruction is (section 3.9.1);
- streamable attribute sets used from such constructs.

The analysis follows the spec's rules: each construct gets a posture
(grounded, climbing, striding, crawling, roaming) and a sweep
(motionless, consuming, free-ranging), combined by the general
streamability rules over the operand usages (absorption, inspection,
transmission, navigation) of every built-in function and instruction.
`streamability/builtins.rs` lists the usages of the F&O 3.1 and XSLT 3.0
functions. Where the spec leaves room, Urdr chooses:

- type-adjusted posture uses the transmission usage for node and item
  types, so `filter` and descent functions can return their argument;
- `//x[p]` with a non-positional `p` is read as `descendant::x[p]`;
- `except` and `intersect` with a motionless right operand keep the
  posture of the left operand;
- an extension function absorbs its arguments;
- a call to an `ascent` function is grounded only when its first
  argument is itself grounded, and climbing otherwise. The rule's text
  asks this of the posture the general rules give the call, which is
  never anything but grounded for an inspected argument: read so, the
  rule's last case could not apply, and a caller could navigate down
  from an ancestor the function returned;
- the union of two striding paths of child steps of the same length from
  the same start is striding, since none of its nodes contains another
  (the spec's note on `(author | editor)` allows this);
- `xsl:copy select` with a streamed selection is assessed as
  `xsl:for-each` is, since its content runs at most once, where the spec
  makes the content a higher-order operand;
- one branch of `xsl:fork` may return streamed nodes when the other
  branches are grounded and motionless;
- `some` and `every` may range over streamed nodes (a striding or
  crawling `in` expression) when the `satisfies` test, with the variable
  standing for one streamed node, is grounded and motionless: it may
  read the node's name and attributes but not its content, as the
  predicate of `exists(E[C])` may. The spec gives the `in` expression
  the navigation usage, which makes any such quantifier free-ranging.

The last four go beyond the spec's rules, as section 19.10 allows a
processor to; the test suite's streaming tests rely on them. The union
rule fails `sx-union-202`, which expects the spec's `XTSE3430`, while
seventeen other tests need it.

The analysis is off by default. `fn:transform` runs it only when the
call asks for a processor that supports streaming (`requested-properties`
with `xsl:supports-streaming` true). Without it, a
construct declared streamable that is not guaranteed streamable is
accepted and run on the whole document. A streamable attribute set that
uses one not declared streamable is `XTSE0730`. The analysis only decides which
stylesheets are accepted, not how they run.

## Streaming executor

`stream/` streams a document through a stylesheet in bounded memory
(X-05, decision [`xslt-streaming-executor`](decisions/xslt-streaming-executor.md)).
`Streamer::new(stylesheet, mode)` prepares a stylesheet to stream from a
streamable mode, or answers `None` when it cannot, and the host then
runs the stylesheet on the whole document as before.
`Streamer::run` reads the input from any `std::io::Read` and writes the
principal result to any `std::io::Write` as it is made.

The executor reads parser events and keeps a stack of the open
elements. For each node it must apply a rule to, it builds a *spine*: a
small tree of the open ancestors with their attributes and the node
itself without children. It runs the node's mode on the spine with the
shared engine, from a module generated for streaming
(`generate::StreamGen`, `generate_with`), and writes the result:

- A template rule whose only `xsl:apply-templates` selects the children
  (`select` absent, `node()` or `*`, without `xsl:sort` or
  `xsl:with-param`), inside literal result elements, `xsl:element`,
  `xsl:copy`, `xsl:if` and `xsl:choose`, and whose other instructions do
  not look below the node, is *hole-shaped*. On the spine, its
  `xsl:apply-templates` gives a `hole` marker
  (`http://urdr.dev/ns/xslt-stream`). The executor writes the result up
  to the hole, streams the children in the hole's mode, then writes the
  rest when the node ends.
- Any other rule gives a `burst` marker on the spine. The executor reads
  the node whole into a tree, below its ancestors (so `..`, ancestors'
  attributes and `base-uri()` still work), and runs the mode on it as
  usual.
- Built-in rules: when no rule's pattern can match a node (by kind and
  local name of the pattern's last step), the executor applies the
  mode's `on-no-match` itself, without the engine: text-only copies,
  shallow and deep copies and skips stream the node's events straight to
  the output.

So memory is bounded by the depth of the document and the largest node
a rule reads whole. A 1 GB document of five million small records,
filtered by a rule that reads one record in seven whole, streams in
224 seconds with a peak of under 10 MB; read whole, a tenth of it
(100 MB) already takes about 600 MB. `tests/stream_memory.rs` checks the bound on Linux.

The writer serializes as `urdr-xml-serialize` does (the same escaping,
empty-element tags, namespace declarations), so the output is the
output of the run on the whole document. The executor declines, and the
host runs the whole document, when the stylesheet uses accumulators,
`xsl:result-document`, `xsl:merge` or `xsl:fork`, `position()` or
`last()` in a template rule, or schema awareness, or when its output
method is not `xml` or `text` or it sets serialization parameters other
than `omit-xml-declaration` and `standalone`.
`xsl:source-document streamable="yes"` and streamed `xsl:merge-source`
read their documents whole as well. With these limits,
`system-property('xsl:supports-streaming')` answers `yes` (decision
`source-element-content` records the choice). Whitespace stripping
(`xsl:strip-space`, `xml:space`, and the whitespace of DTD element
content, below) applies to streamed and burst nodes.
The executor streams files and other byte streams, and the server
streams documents stored in the database: `Streamer::start` returns a
`StreamRun` that takes parser events one at a time, and the engine feeds
it the events of the stored document's chunks, read a few at a time on
one snapshot (`urdr-engine`, `stored_stream.rs`; see
[nodestore](storage/nodestore.md)). A stored document of 100 MB streams
through a filter in about 55 MB with a small page cache; what grows is
the document's chunk directory, about 4 MB per 100 MB.

## `disable-output-escaping`

`xsl:text` and `xsl:value-of` with `disable-output-escaping="yes"` make
their text node with `urdr:unescaped-text`, which marks it to be
serialized as it is (decision `disable-output-escaping`). The mark
survives being copied into the result tree, by literal result elements
and by `xsl:copy-of`, and the streaming executor honours it too. In
temporary output state the attribute has no effect: inside a variable,
a function or a key it is plain text, and a template called from one
checks the tunnel map, as `xsl:result-document` does.
`CompileOptions::ignore_disable_output_escaping` ignores the attribute
everywhere.

## Embedded stylesheets

A stylesheet can sit inside the document it transforms. `read_stylesheet`
given a URI with a fragment identifier, such as `file:///doc.xml#style1`,
reads the document and compiles the `xsl:stylesheet`, `xsl:transform` or
`xsl:package` element whose `id` (or any element whose `xml:id`) is
`style1`, or raises `XTSE0165` when there is none. The embedded module
sees the namespaces its ancestors declare, but their attributes, such as
`xsl:xpath-default-namespace`, have no effect. Finding the stylesheet
from the document's `xml-stylesheet` processing instruction is up to the
caller. A module whose `xsl:stylesheet` or `xsl:transform` has a false
`use-when` is read as an empty module, embedded or not. The `href` of
`xsl:include` and `xsl:import` may name an embedded module in the same
way (`href="doc.xml#style1"`).

## External entities in stylesheets

An element of a stylesheet module that is written in an external entity
has that entity's location as its base URI (XML Base, section 4.2), so
an `href` in it, `static-base-uri()` and `xml:base` are resolved from
where the entity is, not from the module that refers to it. The module
loader (`ModuleLoader`) reads the entities, so they are found wherever
modules are. The same holds for the elements of documents parsed into
memory: `fn:base-uri` of an element in an external entity is the
entity's location ([parser](xml/parser.md)).

## XML 1.1

Stylesheets and the documents a transformation reads are XML 1.0 by
default. `CompileOptions::xml11` reads stylesheet modules that declare
`version="1.1"` by the XML 1.1 rules, where `xmlns:p=""` takes the prefix
`p` out of scope for the elements below it. `TransformOptions::xml11`
lets `fn:parse-xml` read documents that declare XML 1.1 by its rules and
`fn:codepoints-to-string` return the C0 controls XML 1.1 allows; the host
decides how it reads source documents. To write those characters,
`xsl:output` needs `version="1.1"`; with XML 1.0 output they are
`SERE0006`. `fn:transform` called from a query runs as XML 1.0.

## `fn:transform` and the database

`call.rs` implements `fn:transform` for queries. It reads the options
map, compiles and runs the stylesheet, and builds the result map. It
does not read anything itself: a **host** (`TransformHost`) supplies how
modules and the documents a stylesheet names are read. In the server,
the host is the engine (`urdr-engine`, `transform.rs`; see
[engine](engine.md)). A stylesheet's base URI there is
`urdr:/database/path`, so `xsl:import`, `xsl:include` and relative
`doc()` resolve inside the database, with the caller's permissions. As
for queries, every document a stylesheet names with a literal URI is read
before it runs, in one snapshot per database. `document()` with a literal
address, alone or against `document('')`, becomes `fn:doc` with the
address resolved against the module when the stylesheet is compiled, so
it is read ahead too; a document named by an address the stylesheet
computes is read when it is first asked for, in the same snapshot
(decision `late-reads`).

The stylesheet is given by exactly one of `stylesheet-location`,
`stylesheet-node`, `stylesheet-text` and `package-name`. A package named
with `package-name` is found by the host's `PackageLoader`, the one
`xsl:use-package` uses (`TransformHost::packages`, asked with
`stylesheet-base-uri` or else the base URI of the call): the highest
version in the range `package-version` gives, or the highest of all
(`package::choose`). `package-location`, `package-node` and
`package-text` are read as their `stylesheet-` counterparts are, since
the outermost element says whether the module is a package. A package or
version the host does not have is `FOXT0002`, as a stylesheet that
cannot be read is (until 26 Nov 2026 both were `FOXT0003`; decision
[`fn-transform`](decisions/fn-transform.md)).

## Adding an instruction

A new instruction usually touches `names.rs` (its syntax), `compile.rs`
or `analyze.rs` (its static rules), and `generate.rs` (what query tree it
becomes). If the query tree cannot express it, the missing piece goes
into the shared engine, agreed with the query-engine work first, rather
than into an XSLT-only path.

Where `generate.rs` writes a piece of the query as text
(`parse_template`), what differs from one use to the next goes into the
text's holes (`$Q{urn:urdr:xslt}_name`), not into the text. A text is
parsed once for a stylesheet and each use gets a copy of the parsed
expression with its own holes filled, so a text that is the same string
everywhere costs one parse: the TEI to HTML stylesheets ask for 773
texts, 181 of them different. The parsed texts are dropped when the
stylesheet's query is generated; nothing of one stylesheet is kept for
another.
