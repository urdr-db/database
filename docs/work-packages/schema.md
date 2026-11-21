# Track: XML Schema awareness

An XML Schema (XSD) is a document that describes what a valid document of some kind looks like: which elements it has, in what order, and what their values are. A dictionary schema can say that every `entry` has one `lemma`, that `@num` is a positive integer and that `date` holds an `xs:date`. Two things follow from it:

- **Validation** checks a document against the schema and reports where it breaks the rules.
- **Typed data.** Validation also labels every element and attribute with its type. A label is a *type annotation*. After it, `price > 10` compares numbers instead of text, `order by date` sorts dates, and a query can ask for "any element of type `my:address`". Without a schema every value is `xs:untypedAtomic`: plain text that the query converts on the fly.

An everyday picture: a schema is a blank form with labelled boxes ("date of birth", "amount in CZK"). Validation is the clerk checking that every box is filled in correctly. The annotation is the clerk's stamp on each box saying what kind of value it holds, so whoever reads the form later treats "03/04" as a date and "100" as an amount, not as text.

Today `urdr-xml-validate` is an empty crate. The query engine rejects `import schema` (`XQST0009`), knows only the built-in `xs:` types, and the QT3 runner fails every test whose environment loads a schema. This track makes Urdr a schema-aware processor in the QT3 sense: the optional features `schemaImport`, `schemaValidation` and `typedData` (invariant 12).

Decision 20 placed validation in Phase 2, with Update and XSLT. The maintainer started this track early (November 2026). It runs next to the Phase 1 conformance work and does not change the Phase 1 gate.

## What it brings into scope

Counted on the QT3 suite at the pinned commit (`crates/urdr-qt3-runner/qt3-commit.txt`), visible and holdout together, totals only:

| Tests | Count |
| --- | --- |
| Need `schemaImport`, `schemaValidation` or `typedData` | 843 |
| Need no schema feature, but their environment loads a schema (for example `atomic`, `qname`, the `fn-json-to-xml` schema) | 303 |
| Need `staticTyping` (not in this track, see SA-D5) | 75 |

The 843 are mostly XQuery (108 also run as XPath). Only 20 name an XSD version (14 for 1.0, 6 for 1.1). The largest test sets are `prod-CastableExpr` (163), `prod-SchemaImport` (140), `prod-CastExpr.schema` (130) and `prod-ValidateExpr` (86).

The validator itself is measured on the W3C XML Schema test suite (`w3c/xsdtests`): about 14,000 schema tests ("is this schema valid?") and 25,000 instance tests ("is this document valid against it?"), of which about 2,000 apply to XSD 1.1 only. Like the XML conformance suite, it is downloaded by a script at a pinned commit and never committed.

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| SA-D1 | Which XSD version the validator follows | Decided (decision `xsd-version`): XSD 1.1 in full from the start, including assertions and type alternatives, with XPath in schemas run through a trait the engine implements |
| SA-D2 | Whether stored documents keep type annotations | Proposed: no. Types exist in memory, after `validate` or in QT3 environments. Collections may require valid documents on store, but stored nodes stay untyped |
| SA-D3 | Where schemas come from | Proposed: schemas are stored in the database and registered by target namespace; location hints never reach the file system or the network |
| SA-D4 | Which schema languages this track covers | Proposed: XSD only. RELAX NG, Schematron and DTD validation get their own track, since they check documents but do not type them |
| SA-D5 | Whether static typing is in scope | Proposed: no. The optional `staticTyping` feature stays unsupported |

Each is put to the maintainer with its options and pitfalls; a decided one gets a file in `docs/decisions/` and its row here is updated.

Settled earlier and binding here: XML Schema 1.1 rules for atomic types (decision D15); one parser, analyzer and runtime for every language version (invariant 11); optional features named as in QT3 and reported in the handshake (invariant 12); W3C error codes with spans (invariant 13); file system and network off by default (invariant 15); stored documents round-trip exactly (invariant 21).

## Scope

- **Schemas:** XSD 1.1 documents with `include`, `import`, `redefine` and `override`; every component kind: element and attribute declarations, simple and complex types, model and attribute groups, wildcards, substitution groups, identity constraints (`unique`, `key`, `keyref`), notations. The XSD 1.1 additions are in from the start (decision `xsd-version`): assertions, conditional type assignment, open content, default attribute groups, `notQName` and `notNamespace` wildcards, `xs:all` groups with repeated particles, inheritable attributes and conditional inclusion (`vc:minVersion`). Schema errors are reported with the constraint they break.
- **User-defined simple types:** restriction with every facet, list and union types; casting and constructor functions for them in queries.
- **Validation** in strict, lax and skip modes, `xsi:type`, `xsi:nil`, default and fixed values, IDs and identity constraints. Its result is the set of annotations the data model needs: type, typed value, nilled, is-id and is-idrefs per node.
- **Queries:** `import schema`, the `validate` expression, user types in sequence types (`element(*, my:t)`, `schema-element(my:e)`, `instance of`, `typeswitch`, `treat as`, function signatures), typed atomization, and the functions that depend on it (`fn:data`, `fn:nilled`, `fn:id`, `fn:idref`, `fn:element-with-id`).
- **Database:** schemas stored and registered in the database; collections that check documents on store (SA-08).
- **Not in scope:** static typing (SA-D5); RELAX NG, Schematron and DTD validation (SA-D4); schema-aware XSLT (`docs/work-packages/xslt.md` waits for this track); `declare revalidation` in Update beyond `skip`; stored type annotations (SA-D2).

## How the parts fit

```
schema documents ──SA-01──▶ schema components ──SA-03──▶ annotated tree ──SA-04──▶ typed nodes in XDM
                              ▲                                                       │
              SA-02 user-defined simple types                                SA-05, SA-06 queries
                                                                                     │
                                                       SA-07 QT3 environments ◀──────┘
```

Everything that reads schemas and validates lives in layer 2 (`urdr-xml-validate`) and needs nothing from layers 3 and up. Identity constraints use the small XPath subset the XSD spec defines, implemented in the validator. Assertions and type alternatives need full XPath, so `urdr-xml-validate` defines a trait for compiling and running XPath inside schemas, and the query engine implements it on its own parser and evaluator (SA-09). The validator calls down into the trait and never depends on layer 5. Without an implementation, validation still works for every schema whose type alternatives stay inside the XPath subset and that has no assertions; a schema that needs more fails with an error that says so.

An assertion sees the element it belongs to with all its descendants, already typed. So the validator keeps an element's subtree in memory until its assertions have run; an assertion on the document element holds the whole document. Schemas without assertions keep the memory bound of SA-03.

User-defined types must be visible in layer 1, because atomic values carry them. The proposed shape: `AtomicType` stays the closed list of built-in types, and an atomic value gains an optional reference to a user-defined simple type (its name, its built-in base and its ancestors). Existing code that asks for the built-in type keeps working; code that needs the user type asks for it. Facet checking lives in `urdr-xsd-types`. The exact API is decided in SA-02 and put to the maintainer there.

## Slice first

Following decision 28, the first goal is a thin end-to-end slice before any package widens: the QT3 `atomic` environment works. `docs/atomic.xsd` is a small schema with one element per built-in type; the slice parses it (SA-01, only what it uses), validates `docs/atomic.xml` (SA-03, sequences and simple content only), gives the tree typed values (SA-04) and loads the environment in the runner (SA-07). The 201 QT3 tests on the `atomic` and `atomic-xq` environments then run on typed data. Every slice part is a normal pull request in its own package; an agent marks it "schema slice" in the title.

## Packages

### SA-00 XSD test suite harness
- **Crate:** `urdr-xml-validate` (tests only), `scripts/`.
- **Do:** `scripts/fetch-xsdtests.sh` downloads `w3c/xsdtests` at a pinned commit into `testdata/xsdtests/` (ignored by git), like `scripts/fetch-xmlconf.sh`; a test harness in `crates/urdr-xml-validate/tests/xsdtests.rs` reads `suite.xml`, runs schema and instance tests for XSD 1.1 (and the cases marked for both versions), and prints a report per contributor and test group; a CI job runs it and uploads the report. The report is the measure for SA-01 to SA-03.
- **Done when:** the harness runs the whole suite against the empty validator in CI and reports every case as failed or not applicable, in under five minutes on a CI runner.
- **Must not:** edit, filter or special-case the suite's test cases; any case left out is left out by a rule in the harness that the report states.

### SA-01 Schema documents to components
- **Crate:** `urdr-xml-validate` (module `xsd::schema`). **Depends on:** SA-00.
- **Do:** read XSD 1.1 schema documents (as `urdr-xml-parse` trees) into an immutable component model, keeping the text of every assertion and type alternative for SA-09; apply conditional inclusion (`vc:minVersion`, `vc:maxVersion`); resolve QNames, `include`, `import`, `redefine` and `override` through a resolver the caller supplies (the crate opens no files and no URLs); check the schema component constraints, including Unique Particle Attribution and Element Declarations Consistent; compile content models into automata with counters, so `maxOccurs="5000"` does not unroll into 5,000 states; report schema errors with the constraint name and source position.
- **Done when:** 90% or more of applicable schema tests in the W3C suite give the expected verdict, counting the XSD 1.1-only tests whose schemas need no XPath beyond the subset; a fuzz target that parses random schema documents never panics; compiling the largest schema in the suite takes under one second.

### SA-02 User-defined simple types
- **Crates:** `urdr-xsd-types`, `urdr-xdm`. **Can start with SA-01.**
- **Do:** simple types derived by restriction with every facet (`length`, `minLength`, `maxLength`, `pattern` through `urdr-xsd-regex`, `enumeration`, `whiteSpace`, the four bounds, `totalDigits`, `fractionDigits`, `explicitTimezone`), list and union types; atomic values that carry a user-defined type (see "How the parts fit"); casting to and from them, `castable`, and the subtype relation used by `instance of`. Values of a derived type compare, hash and sort as values of their built-in base.
- **Done when:** the NIST and Microsoft datatype groups of the W3C suite pass at 95% or more of applicable cases (through SA-03 once it validates simple content; before that, through a harness that builds the types directly); property tests show casting a value to a user type and back gives the value back; the QT3 casting harness (`crates/urdr-xsd-types/tests/qt3_cast.rs`) gives the same results as before.
- **Must not touch:** the `Payload` representation of built-in values.

### SA-03 Validation and annotations
- **Crate:** `urdr-xml-validate` (module `xsd::validate`). **Depends on:** SA-01, SA-02.
- **Do:** validate a tree or a stream of parser events in strict, lax or skip mode, starting from a declaration, a type or the document element; `xsi:type`, `xsi:nil`, substitution groups and their blocks, wildcards with `processContents`, open content, default and fixed values, inheritable attributes, ID and IDREF, identity constraints and type alternatives with the XSD XPath subset; calls into SA-09's trait for assertions and full-XPath type alternatives; `xsi:schemaLocation` ignored unless the caller's resolver allows it. The result is an annotation per node (type, typed value, nilled, is-id, is-idrefs) plus the list of validation errors with paths, in a form the query engine maps to `XQDY0027`.
- **Done when:** 90% or more of applicable instance tests in the W3C suite give the expected verdict, counting the XSD 1.1-only tests that need no assertions; a fuzz target that validates random documents against the suite's schemas never panics; validating a 100 MB document from parser events holds memory in proportion to its depth and its IDs and keys, not its size.

### SA-04 Typed nodes in the data model
- **Crates:** `urdr-xdm`, `urdr-xml-parse` (module `tree`), and every `TreeSource` implementation. **Can start any time.**
- **Do:** add type annotation, typed value, nilled, is-id and is-idrefs to `TreeSource`, with default methods that give today's untyped answers (`xs:untyped`, `xs:untypedAtomic`, not nilled, no IDs), so the node store and test trees change nothing; an annotated in-memory tree built from a tree plus SA-03's annotations. Validating gives a new tree with new node identities, as the `validate` expression requires.
- **Done when:** the QT3 report has no changed result outside the schema tests; property tests show an annotated tree answers every annotation as SA-03 gave it, and an unannotated tree answers as before; the dictionary benchmark in `docs/benchmarks.md` shows no slowdown beyond noise.
- **Must not touch:** the `TreeSource` signature, except in one pull request that changes it and updates every implementation (rule from P1-01); the node store's on-disk format (SA-D2).

### SA-05 Schemas in static analysis
- **Crates:** `urdr-xq-analyze`, `urdr-xq-plan`. **Depends on:** SA-01, SA-02.
- **Do:** in-scope schema definitions in the static context, from `import schema` in XQuery and from the static context API in XPath, through a schema resolver the engine supplies; user-defined type names everywhere a sequence type or cast target is allowed; `schema-element()`, `schema-attribute()` and `element(N, T)` with substitution groups; constructor functions for user-defined simple types; the static errors of schema import (`XQST0035`, `XQST0059`, `XQST0012`, `XPST0008`, `XPST0051`).
- **Done when:** every QT3 test in `prod-SchemaImport` that expects only a static error fails with an expected code; static analysis raises no error on any schema test that expects a value.

### SA-06 Schema-aware evaluation
- **Crates:** `urdr-xq-exec`, `urdr-xq-functions`. **Depends on:** SA-03, SA-04, SA-05.
- **Do:** the `validate` expression (strict, lax, `type`), with its dynamic errors (`XQDY0027`, `XQDY0061`, `XQDY0084`, `XQTY0030`); typed atomization (list types give several values, element-only content raises `FOTY0012`); sequence-type matching on annotations; `fn:data`, `fn:nilled`, `fn:id`, `fn:idref`, `fn:element-with-id`; comparisons, arithmetic, `order by` and `group by` on typed values; constructed elements under construction mode `preserve` and `strip`. The features `schemaImport`, `schemaValidation` and `typedData` are reported in the protocol handshake.
- **Done when:** with SA-07, 85% or more of the 1,146 QT3 tests this track brings in pass on the visible set, and the holdout rate is within 3 points of it; no other QT3 result changes.

### SA-07 Schema environments in the QT3 runner
- **Crate:** `urdr-qt3-runner`. **Depends on:** SA-03, SA-04.
- **Do:** load the `schema` files of an environment into the in-scope schema definitions; validate `source` documents marked `validation="strict"` or `"lax"`; offer `schemaImport`, `schemaValidation` and `typedData` as the processor's features; update `docs/testing/qt3.md`.
- **Done when:** every environment in the catalog that loads a schema loads without error, and its sources validate as the catalog says.
- **Must not:** change the catalog, the holdout split or the grading of any test.

### SA-08 Schemas in the database
- **Crates:** `urdr-catalog`, `urdr-engine`. **Depends on:** SA-06, SA-D2, SA-D3. **Review** if it changes permissions.
- **Do:** store schema documents in a database and register them by target namespace (SA-D3); the engine's schema resolver for queries; a collection option that checks documents on store (strict, lax or off), with the errors returned to the caller and the document rejected when invalid; the operations in the engine API, then on the protocol, the HTTP API and the shell in follow-up pull requests in their own lanes.
- **Done when:** a scenario test through the TypeScript client stores a schema, sets a collection to strict, has an invalid document rejected with its errors and a valid one accepted, and runs `import schema` with `validate { doc(...) }` getting typed values back; stored documents still round-trip exactly (invariant 21).

### SA-09 XPath in schemas: assertions and type alternatives
- **Crates:** `urdr-xml-validate` (the trait), `urdr-xq-exec` (its implementation). **Depends on:** SA-01 for the trait, SA-03 and SA-04 for running assertions on typed subtrees.
- **Do:** the trait in `urdr-xml-validate` that compiles an XPath expression with a schema's namespaces and default namespace and runs it on a node, with `$value` bound for assertion facets; its implementation on the query engine's parser and evaluator, with the XPath 2.0 rules XSD 1.1 asks for (no context outside the subtree, no `fn:doc`, implicit timezone from the caller); `xs:assert`, the `xs:assertion` facet and full-XPath `xs:alternative` tests; static errors in schema XPath reported as schema errors when the schema loads. The QT3 runner and the W3C suite harness use the implementation, so their reports count assertions.
- **Done when:** 85% or more of the W3C suite's assertion and type alternative cases give the expected verdict; a property test shows that an assertion's result does not depend on anything outside the element's subtree.
- **Must not:** make `urdr-xml-validate` depend on any layer 5 crate.

## Order

SA-00 first. SA-01, SA-02 and SA-04 then run in parallel; SA-03 needs SA-01 and SA-02; SA-07 needs SA-03 and SA-04; SA-05 can start once SA-01 and SA-02 give a component model; SA-09 starts with its trait as soon as SA-01 exists and runs alongside SA-05 and SA-06, which close the QT3 part; SA-08 comes last. The slice above cuts across SA-01, SA-03, SA-04 and SA-07 and comes before each widens.
