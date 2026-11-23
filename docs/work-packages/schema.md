# Track: schema awareness and validation

An XML Schema (XSD) is a document that describes what a valid document of some kind looks like: which elements it has, in what order, and what their values are. A dictionary schema can say that every `entry` has one `lemma`, that `@num` is a positive integer and that `date` holds an `xs:date`. Two things follow from it:

- **Validation** checks a document against the schema and reports where it breaks the rules.
- **Typed data.** Validation also labels every element and attribute with its type. A label is a *type annotation*. After it, `price > 10` compares numbers instead of text, `order by date` sorts dates, and a query can ask for "any element of type `my:address`". Without a schema every value is `xs:untypedAtomic`: plain text that the query converts on the fly.

An everyday picture: a schema is a blank form with labelled boxes ("date of birth", "amount in CZK"). Validation is the clerk checking that every box is filled in correctly. The annotation is the clerk's stamp on each box saying what kind of value it holds, so whoever reads the form later treats "03/04" as a date and "100" as an amount, not as text.

XSD is one of four schema languages DH projects meet, and this track covers all four (decision `schema-languages`):

| Language | What it checks | Types the data? | Where it shows up |
| --- | --- | --- | --- |
| XSD (XML Schema 1.1) | structure and values | yes | QT3, XQuery `import schema` and `validate`, data exchange formats |
| RELAX NG | structure and values, in a simpler grammar | no | TEI's main schema (`tei_all.rng`, `.rnc`) |
| Schematron | rules written as XPath ("every `ref` points at an existing `@xml:id`") | no | TEI's ODD constraints, project house rules |
| DTD | structure and attribute types | IDs only | older documents, the `<!DOCTYPE>` line |

Only XSD gives queries typed values; the others answer "valid or not, and where it breaks". On top of typed values, the track adds static typing (decision `static-typing`): the query compiler checks types before a query runs, and rejects a query that could only fail.

Today `urdr-xml-validate` is an empty crate. The query engine rejects `import schema` (`XQST0009`), knows only the built-in `xs:` types, and the QT3 runner fails every test whose environment loads a schema. This track makes Urdr a schema-aware processor in the QT3 sense, with the optional features `schemaImport`, `schemaValidation`, `typedData` and `staticTyping` (invariant 12), and gives it RELAX NG, Schematron and DTD validation.

Decision 20 placed validation in Phase 2, with Update and XSLT. The maintainer started this track early (November 2026). It runs next to the Phase 1 conformance work and does not change the Phase 1 gate.

## What it brings into scope

Counted on the QT3 suite at the pinned commit (`crates/urdr-qt3-runner/qt3-commit.txt`), visible and holdout together, totals only:

| Tests | Count |
| --- | --- |
| Need `schemaImport`, `schemaValidation` or `typedData` | 843 |
| Need no schema feature, but their environment loads a schema (for example `atomic`, `qname`, the `fn-json-to-xml` schema) | 303 |
| Need `staticTyping` (SA-14) | 75 |

One more test runs only on processors without static typing; it stops applying once Urdr offers the feature.

The 843 are mostly XQuery (108 also run as XPath). Only 20 name an XSD version (14 for 1.0, 6 for 1.1). The largest test sets are `prod-CastableExpr` (163), `prod-SchemaImport` (140), `prod-CastExpr.schema` (130) and `prod-ValidateExpr` (86).

The validator itself is measured on the W3C XML Schema test suite (`w3c/xsdtests`): about 14,000 schema tests ("is this schema valid?") and 25,000 instance tests ("is this document valid against it?"), of which about 2,000 apply to XSD 1.1 only. Like the XML conformance suite, it is downloaded by a script at a pinned commit and never committed. The other languages have their own measures:

| Language | Suite | Size |
| --- | --- | --- |
| RELAX NG | James Clark's `spectest.xml` (in `relaxng/jing-trang`, BSD licence) | 385 test cases |
| Schematron | the Schematron conformance test suite of the SchXslt project, if a pinned copy can be fetched in CI; otherwise golden tests written in SA-12 | about 50 cases |
| DTD | the validity tests of the XML conformance suite, already in `testdata/xmlconf/` | 188 invalid, 766 valid documents |

Real schemas are measured too. `testdata/fixtures/Sermo_de_die_iudicii.xml` names TEI's `tei_all` in `xml-model` processing instructions; a pinned TEI P5 release of it, in XSD, RELAX NG and Schematron, is fetched like the suites and checked against the fixture. `haller1_0001-0017.xml` names a project schema, `haller.xsd`, in `xsi:noNamespaceSchemaLocation`; it joins the checks once the maintainer provides it.

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| SA-D1 | Which XSD version the validator follows | Decided (decision `xsd-version`): XSD 1.1 in full from the start, including assertions and type alternatives, with XPath in schemas run through a trait the engine implements |
| SA-D2 | Whether stored documents keep type annotations | Decided (decision `schema-types-in-memory`): no. Types exist in memory, after `validate` or in QT3 environments. Collections may require valid documents on store, but stored nodes stay untyped |
| SA-D3 | Where schemas come from | Decided (decision `schema-sources`): stored in a database, or fetched over HTTPS from sites an admin lists and kept in the database until refreshed; never from the server's file system |
| SA-D4 | Which schema languages this track covers | Decided (decision `schema-languages`): all four, XSD, RELAX NG, Schematron and DTD validation, as decision 20 lists them |
| SA-D5 | Whether static typing is in scope | Decided (decision `static-typing`): yes, the optional `staticTyping` feature (SA-14) |
| SA-D6 | When static typing applies to a query | Decided (decision `static-typing`): sure-fail checks and "always empty" warnings for every query; strict typing when the query or request asks for it |
| SA-D10 | How an atomic value remembers a user-defined type | Decided (decision `user-type-values`, 21 Nov 2026): the value carries a link to its type, beside its built-in base; code that asks for the built-in type keeps working. The link is a small number into a process-wide list of schema-defined types, filled when a schema is compiled, so values stay 40 bytes; the list grows with distinct compiled schemas, which are cached |
| SA-D9 | Where "always empty" warnings show up | Decided (decision `static-typing`): in the language server and in `EXPLAIN` only; query results and the protocol do not change |
| SA-D7 | How queries run RELAX NG, Schematron and DTD validation | Decided (decision `validation-functions`): Urdr functions in `urn:urdr:validate`, giving a yes or no answer or a report; XSD keeps the standard `validate` expression |
| SA-D8 | How Schematron's XSLT parts run | Decided (decision `schematron-xslt-parts`): rules written in XPath run now on every query binding; the XSLT-only parts (`xsl:key`, `xsl:function`, `xsl:copy-of` in properties) come with the XSLT track |

Each was put to the maintainer with its options and pitfalls and has a file in `docs/decisions/`. Choices that come up inside a package go to the maintainer the same way and are added here.

Settled earlier and binding here: XML Schema 1.1 rules for atomic types (decision D15); one parser, analyzer and runtime for every language version (invariant 11); optional features named as in QT3 and reported in the handshake (invariant 12); W3C error codes with spans (invariant 13); file system and network off by default (invariant 15); stored documents round-trip exactly (invariant 21).

## Scope

- **Schemas:** XSD 1.1 documents with `include`, `import`, `redefine` and `override`; every component kind: element and attribute declarations, simple and complex types, model and attribute groups, wildcards, substitution groups, identity constraints (`unique`, `key`, `keyref`), notations. The XSD 1.1 additions are in from the start (decision `xsd-version`): assertions, conditional type assignment, open content, default attribute groups, `notQName` and `notNamespace` wildcards, `xs:all` groups with repeated particles, inheritable attributes and conditional inclusion (`vc:minVersion`). Schema errors are reported with the constraint they break.
- **User-defined simple types:** restriction with every facet, list and union types; casting and constructor functions for them in queries.
- **Validation** in strict, lax and skip modes, `xsi:type`, `xsi:nil`, default and fixed values, IDs and identity constraints. Its result is the set of annotations the data model needs: type, typed value, nilled, is-id and is-idrefs per node.
- **Queries:** `import schema`, the `validate` expression, user types in sequence types (`element(*, my:t)`, `schema-element(my:e)`, `instance of`, `typeswitch`, `treat as`, function signatures), typed atomization, and the functions that depend on it (`fn:data`, `fn:nilled`, `fn:id`, `fn:idref`, `fn:element-with-id`).
- **Static typing:** the static type of every expression and the static type errors of the `staticTyping` feature (SA-14).
- **DTD validation:** the validity constraints of XML 1.0: element content, attribute types and defaults, ID and IDREF, standalone; DTD-declared IDs feed `fn:id` (SA-10).
- **RELAX NG:** XML and compact syntax, the XSD datatype library, TEI's schemas (SA-11).
- **Schematron:** ISO Schematron with patterns, phases, abstract patterns, `let`, diagnostics and SVRL reports (SA-12).
- **Database:** schemas of every language stored and registered in the database, or fetched from the web and kept there (SA-D3); collections that check documents on store against any of them (SA-08).
- **Not in scope:** schema-aware XSLT (`docs/work-packages/xslt.md` waits for this track); `declare revalidation` in Update beyond `skip`; stored type annotations (SA-D2); NVDL and other schema languages.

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

Nodes link to their type itself (decision `type-annotations`): `urdr_xdm::TypeAnnotation` has a variant per built-in type and one for schema-defined types, which implement the small `urdr_xdm::SchemaType` trait. User-defined types must be visible in layer 1, because atomic values carry them. The shape (decision `user-type-values`, SA-D10): `AtomicType` stays the closed list of built-in types, and an atomic value gains an optional reference to a user-defined simple type (its name, its built-in base and its ancestors). Existing code that asks for the built-in type keeps working; code that needs the user type asks for it. Facet checking lives in `urdr-xsd-types` (module `restriction`).

The four languages share one entry point in `urdr-xml-validate`: load a schema through the caller's resolver, then validate a tree or a stream of parser events against it and get errors with paths back. XSD adds annotations to that result, DTD adds IDs, the other two add nothing. Schematron and XSD assertions both run XPath through SA-09's trait.

## Slice first

Following decision 28, the first goal is a thin end-to-end slice before any package widens: the QT3 `atomic` environment works. `docs/atomic.xsd` is a small schema with one element per built-in type; the slice parses it (SA-01, only what it uses), validates `docs/atomic.xml` (SA-03, sequences and simple content only), gives the tree typed values (SA-04) and loads the environment in the runner (SA-07). The 201 QT3 tests on the `atomic` and `atomic-xq` environments then run on typed data. Every slice part is a normal pull request in its own package; an agent marks it "schema slice" in the title.

Slice status: the four parts have landed. Over the whole QT3 suite (visible and holdout together, totals only), loading environment schemas and validating their sources took XQ31 from 29,347 to 29,548 passing tests and XP31 from 21,616 to 21,679, with no test set passing fewer tests than before.

## Packages

### SA-00 Test suite harnesses
- **Crate:** `urdr-xml-validate` (tests only), `scripts/`.
- **Do:** fetch scripts like `scripts/fetch-xmlconf.sh` that download each suite at a pinned commit into `testdata/` (ignored by git): `w3c/xsdtests`, the RELAX NG `spectest.xml`, the Schematron conformance suite if a pinned copy is reachable from CI, and a pinned TEI P5 release of `tei_all`; harnesses in `crates/urdr-xml-validate/tests/` that run each suite, plus the validity tests of the XML conformance suite, and print a report per suite and test group; a CI job runs them and uploads the reports. XSD cases run for version 1.1 and for both versions. The reports are the measure for SA-01 to SA-03 and SA-10 to SA-12. Can land one suite per pull request, XSD first; the XSD harness is described in `docs/testing/xsdtests.md`.
- **Done when:** every harness runs its whole suite against the empty validator in CI and reports every case as failed or not applicable, all suites together in under five minutes on a CI runner.
- **Must not:** edit, filter or special-case the suite's test cases; any case left out is left out by a rule in the harness that the report states.
- **Status:** the XSD harness (`docs/testing/xsdtests.md`), the RELAX NG harnesses for `spectest.xml` and `compacttest.xml` (`docs/testing/rngtests.md`) and the TEI `tei_all` check (`docs/testing/tei.md`) are in.

### SA-01 Schema documents to components
- **Crate:** `urdr-xml-validate` (module `xsd`; what it reads so far is in `docs/xml/validation.md`). **Depends on:** SA-00.
- **Do:** read XSD 1.1 schema documents (as `urdr-xml-parse` trees) into an immutable component model, keeping the text of every assertion and type alternative for SA-09; apply conditional inclusion (`vc:minVersion`, `vc:maxVersion`); resolve QNames, `include`, `import`, `redefine` and `override` through a resolver the caller supplies (the crate opens no files and no URLs); check the schema component constraints, including Unique Particle Attribution and Element Declarations Consistent; compile content models into automata with counters, so `maxOccurs="5000"` does not unroll into 5,000 states; report schema errors with the constraint name and source position.
- **Done when:** 90% or more of applicable schema tests in the W3C suite give the expected verdict, counting the XSD 1.1-only tests whose schemas need no XPath beyond the subset; a fuzz target that parses random schema documents never panics; compiling the largest schema in the suite takes under one second.
- **Status:** reads what `docs/xml/validation.md` lists, including simple types (with SA-02), `xs:include` and `xs:import` through `xsd::SchemaResolver`, named model and attribute groups, wildcards, default and fixed values, and complex types derived by extension and restriction (with the check that a restriction allows only what its base does), identity constraints, substitution groups and abstract elements, `xs:redefine`, `xs:override`, open content, assertions and type alternatives (with SA-09), and notations. The Unique Particle Attribution check reads each set of states once and checks each distinct content model once, so `tei_all.xsd` compiles in about 0.4 s instead of 57 s.

### SA-02 User-defined simple types
- **Crates:** `urdr-xsd-types`, `urdr-xdm`. **Can start with SA-01.**
- **Do:** simple types derived by restriction with every facet (`length`, `minLength`, `maxLength`, `pattern` through `urdr-xsd-regex`, `enumeration`, `whiteSpace`, the four bounds, `totalDigits`, `fractionDigits`, `explicitTimezone`), list and union types; atomic values that carry a user-defined type (see "How the parts fit"); casting to and from them, `castable`, and the subtype relation used by `instance of`. Values of a derived type compare, hash and sort as values of their built-in base.
- **Done when:** the NIST and Microsoft datatype groups of the W3C suite pass at 95% or more of applicable cases (through SA-03 once it validates simple content; before that, through a harness that builds the types directly); property tests show casting a value to a user type and back gives the value back; the QT3 casting harness (`crates/urdr-xsd-types/tests/qt3_cast.rs`) gives the same results as before.
- **Must not touch:** the `Payload` representation of built-in values.
- **Status:** first part landed: `urdr-xml-validate` reads restrictions with every facet but `xs:assertion`, lists and unions, and validates values against them, with facet checking in `urdr_xsd_types::restriction` and patterns in `urdr_xsd_regex::Regex::xsd`. The NIST and Microsoft datatype groups pass at 96% to 98% of applicable cases through SA-03. Values link to their user-defined type (`AtomicValue::schema_type`, SA-D10) beside their nearest built-in type. Casting to user types, constructor functions and `instance of` on them come with SA-05 and SA-06, when queries can name them.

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
- **Status:** first part: the analyzer takes in-scope schema definitions from the host (`StaticContext::schema`) and from `import schema` through `ModuleResolver::schema`, with `XQST0009`, `XQST0012`, `XQST0058` and `XQST0059`, and accepts their type and declaration names in sequence types, casts, constructor functions, `element(N, T)`, `schema-element()` and `schema-attribute()`. The planner and runtime (SA-06) and the QT3 runner's resolver (SA-07) are next.

### SA-06 Schema-aware evaluation
- **Crates:** `urdr-xq-exec`, `urdr-xq-functions`. **Depends on:** SA-03, SA-04, SA-05.
- **Do:** the `validate` expression (strict, lax, `type`), with its dynamic errors (`XQDY0027`, `XQDY0061`, `XQDY0084`, `XQTY0030`); typed atomization (list types give several values, element-only content raises `FOTY0012`); sequence-type matching on annotations; `fn:data`, `fn:nilled`, `fn:id`, `fn:idref`, `fn:element-with-id`; comparisons, arithmetic, `order by` and `group by` on typed values; constructed elements under construction mode `preserve` and `strip`. The features `schemaImport`, `schemaValidation` and `typedData` are reported in the protocol handshake.
- **Done when:** with SA-07, 85% or more of the 1,146 QT3 tests this track brings in pass on the visible set, and the holdout rate is within 3 points of it; no other QT3 result changes.
- **Status:** first part: plans name schema types through `urdr_xq_plan::SchemaTypeRef` (from `LowerOptions::schemas`): casts and constructor functions to schema simple types, atomic and union schema types in sequence types, `element(N, T)` and `attribute(N, T)` with schema types, `schema-element()` and `schema-attribute()`. Second part: the `validate` expression (strict, lax, `type`) with `XQTY0030`, `XQDY0027`, `XQDY0061`, `XQDY0084` and `XQST0104`, function conversion to schema types, and `XQST0036` for XQuery 1.0. With SA-07, 31,396 XQ31 tests pass (from 30,645), about 92% of the 820 the schema features bring in. Third part: the validated tree leaves out the whitespace of element-only content, and `fn:string-length` and `fn:normalize-space` atomize an argument (`FOTY0012`). Fourth part: construction mode `preserve` as the default, with `XQTY0086`. Also `fn:deep-equal` compares typed values and content varieties (`urdr_xdm::ContentVariety`). Strict `validate` raises `XQDY0084` for an element without a top-level declaration even when it has `xsi:type`. `fn:json-to-xml` with `validate: true()` validates against the in-scope schema for the `fn` namespace, or W3C's schema built in. `fn:analyze-string` results are typed by the F&O schema, in scope or built in (not for XSLT, which is not schema-aware). Not done yet: the features in the protocol handshake.

### SA-07 Schema environments in the QT3 runner
- **Crate:** `urdr-qt3-runner`. **Depends on:** SA-03, SA-04.
- **Do:** load the `schema` files of an environment into the in-scope schema definitions; validate `source` documents marked `validation="strict"` or `"lax"`; offer `schemaImport`, `schemaValidation` and `typedData` as the processor's features; update `docs/testing/qt3.md`.
- **Done when:** every environment in the catalog that loads a schema loads without error, and its sources validate as the catalog says.
- **Must not:** change the catalog, the holdout split or the grading of any test.
- **Status:** done: environment schemas load and validate their sources; XPath expressions get the environment's schema in scope, XQuery modules import it by namespace (and the schema for the XML form of JSON by the functions namespace); the runner offers `schemaImport`, `schemaValidation` and `typedData`.

### SA-08 Schemas in the database and from the web
- **Crates:** `urdr-catalog`, `urdr-engine`, `urdr-security`. **Depends on:** SA-06. **Review:** it adds the list of schema sites to `urdr-security`.
- **Do:** store schema documents of every language in a database and register them by target namespace or name; find schemas through every kind of location hint: `xsi:schemaLocation`, `xsi:noNamespaceSchemaLocation`, `xml-model` processing instructions (as TEI documents use them) and DOCTYPE system identifiers, with relative hints resolved against the document's URI inside the database; fetch schemas over HTTPS from listed sites (decision `schema-sources`), keep the copy in the database and reuse it until an admin refreshes it, with size and time limits and no addresses inside the server's own network; the admin's list of sites in `urdr.toml` (`[schemas] hosts`, `--allow-schema-host`), separate from the query sandbox's `hosts` and needing no `network` grant, and shell and API commands to list and refresh the cached copies; the engine's schema resolver for queries and validators; a collection option that checks documents on store against a registered schema of any language (strict, lax or off), with the errors returned to the caller and the document rejected when invalid; the operations in the engine API, then on the protocol, the HTTP API and the shell in follow-up pull requests in their own lanes.
- **Status:** first part: the list of schema sites and the address checks (`urdr_security::schema_sites`), the engine's own HTTPS downloader (`fetch`), the server-wide store of downloaded copies (`#schemas` under the engine's root, decision cards of 23 Nov 2026: one store for the server, any validating user may cause the first download within the store's limits, our own client on rustls), `Sources` as the one resolver validators use for stored and web schemas, `Session::schema_copies`, `refresh_schemas` and `forget_schema`, and `[schemas] hosts` / `--allow-schema-host` in the server. Second part: sites administrators add while the server runs (`#schemas/sites.json`, `urdr.toml`'s stay fixed), protocol 1.4 `ManageSchemas` and `SchemaState`, the TypeScript client's `listSchemas`, `addSchemaSite`, `removeSchemaSite`, `refreshSchemas` and `forgetSchemas`, and Studio's **Admin › Schema sites**. Third part: protocol 1.7 `Validate` checks every hint in its own language, RELAX NG (XML and compact syntax, with embedded Schematron), Schematron and DTD, read through `Sources` from stored documents and binary resources or web copies, in the server, the HTTP API, the shell and both clients. Fourth part: queries the server runs import XML Schemas (`import schema ... at`, audit item 1, decision `query-schema-import`): locations name stored schemas (relative ones against the context document) or schemas on listed sites, read through `Sources` with the caller's permissions; a query never agrees to plain `http:` and uses only copies the server already keeps; compiled schemas are kept server-wide in `urdr_engine::schema_cache`, found again by the fingerprints of every schema document read, which are checked as the caller reads them before each use. Fifth part: the Validate request keeps compiled XML Schemas and RELAX NG grammars in the same cache, and kept schemas are checked by the stored documents' versions (`Resources::stamp`) instead of their content, so `tei_all.rng` checks in 13 ms instead of 350 ms. Next: listing and refreshing copies on the HTTP API and in the shell; registration by namespace; the collection option.
- **Done when:** a scenario test through the TypeScript client stores a schema, sets a collection to strict, has an invalid document rejected with its errors and a valid one accepted, and runs `import schema` with `validate { doc(...) }` getting typed values back; a second scenario validates the TEI fixture against `tei_all.rng` named by its location hint, served by a local test web server and fetched only once; a schema on a site the admin has not listed is refused with `urdr:PERM0001`; stored documents still round-trip exactly (invariant 21).

### SA-09 XPath in schemas: assertions and type alternatives
- **Crates:** `urdr-xml-validate` (the trait), `urdr-xq-exec` (its implementation). **Depends on:** SA-01 for the trait, SA-03 and SA-04 for running assertions on typed subtrees.
- **Do:** the trait in `urdr-xml-validate` that compiles an XPath expression with a schema's namespaces and default namespace and runs it on a node, with `$value` bound for assertion facets; its implementation on the query engine's parser and evaluator, with the XPath 2.0 rules XSD 1.1 asks for (no context outside the subtree, no `fn:doc`, implicit timezone from the caller); `xs:assert`, the `xs:assertion` facet and full-XPath `xs:alternative` tests; static errors in schema XPath reported as schema errors when the schema loads. The QT3 runner and the W3C suite harness use the implementation, so their reports count assertions.
- **Done when:** 85% or more of the W3C suite's assertion and type alternative cases give the expected verdict; a property test shows that an assertion's result does not depend on anything outside the element's subtree.
- **Must not:** make `urdr-xml-validate` depend on any layer 5 crate.
- **Status:** the trait is in (`urdr_xml_validate::xpath`), and `urdr_xq_exec::SchemaXPath` implements it on the query engine. `xs:assert` and the `xs:assertion` facet are read through `xsd::load_with_xpath` and checked by the validator; the W3C suite harness uses them. Type alternatives (`xs:alternative`, with inheritable attributes and `xs:error`) are read and select types in the validator. Assertions and alternatives that name the schema's own types wait for those types to reach the XPath static context.

### SA-10 DTD validation
- **Crates:** `urdr-xml-parse` (keep element declarations, which the parser reads and drops today), `urdr-xml-validate` (module `dtd`). **Depends on:** SA-00.
- **Do:** the validity constraints of XML 1.0: element content models (with the same counter automata as SA-01), mixed content, attribute types, required and fixed attributes, defaults, ID uniqueness and IDREF targets, notations, the standalone declaration; external subsets loaded only through the caller's resolver (invariant 16); DTD-declared ID and IDREF attributes reported as is-id and is-idrefs, so `fn:id` finds them without XSD (through SA-04).
- **Done when:** 95% or more of the XML conformance suite's valid and invalid documents get the expected verdict; well-formedness results of `urdr-xml-parse` do not change.
- **Status:** done (`dtd` module, `docs/xml/validation.md`, decision `dtd-validation`): 956 of 957 valid and invalid tests of the XML conformance suite give the expected verdict (`docs/testing/dtd.md`), and the parser's well-formedness results are unchanged. DTD-declared IDs already reached `fn:id` through the parser.

### SA-11 RELAX NG
- **Crate:** `urdr-xml-validate` (module `rng`). **Depends on:** SA-00; SA-02 for the XSD datatype library.
- **Do:** RELAX NG in XML syntax and compact syntax (TEI publishes both); `include`, `externalRef` and `parentRef` through the resolver; the simplification of section 4 of the specification; the schema restrictions of section 7; matching by derivatives (the algorithm James Clark describes), with memoised patterns so large schemas such as `tei_all` stay fast; the built-in datatype library and the XSD datatype library with its facets. Annotations such as `a:defaultValue` are kept, not applied.
- **Done when:** 95% or more of `spectest.xml` gives the expected verdict; `tei_all.rng` and `tei_all.rnc` load and validate the TEI fixture with the same verdict and errors; validating the TEI fixture takes under 100 ms after the schema is loaded.
- **Status:** done (`rng` module, `docs/xml/validation.md`). Every case of `spectest.xml` gives the expected verdict and every case of `compacttest.xml` reads as its XML form; `tei_all.rng` and `tei_all.rnc` of TEI P5 4.12.0 give the TEI fixture the same verdict and errors, and validating it takes under 1 ms once loaded (`docs/testing/tei.md`). The TEI test skips when tei-c.org cannot be reached.

### SA-12 Schematron
- **Crate:** `urdr-xml-validate` (module `schematron`). **Depends on:** SA-00, SA-09 (the XPath trait).
- **Do:** ISO Schematron (2020 edition): patterns, rules, `assert` and `report`, `let` at every level, phases, abstract patterns and abstract rules, `include` and `extends`, diagnostics, properties, `value-of` and `name`; query bindings `xpath2`, `xpath3`, `xpath31`, `xslt2` and `xslt3`, all on SA-09's trait; the XSLT-only parts (`xsl:key`, `xsl:function`, `xsl:copy-of` in properties) fail with an error naming the construct until the XSLT track provides them (decision `schematron-xslt-parts`); results as SVRL.
- **Done when:** 90% or more of the conformance suite (or of the golden tests, if the suite cannot be pinned) passes; TEI's Schematron rules from `tei_all` run on the TEI fixture and give the same SVRL as a reference processor (the ISO skeleton or SchXslt on Saxon), recorded once as a golden file.
- **Status:** done (`schematron` module, `docs/xml/validation.md`): 45 of 50 conformance cases pass (90%, `docs/testing/schematron.md`); `tei_all`'s embedded rules run on the TEI fixture and on a document that breaks three of them, and give the same SVRL as SchXslt on Saxon, recorded as golden files (`docs/testing/tei.md`).

### SA-13 Validation in queries for RELAX NG, Schematron and DTD
- **Crates:** `urdr-xq-functions`, `urdr-engine`. **Depends on:** SA-08, SA-10 to SA-12, SA-D7.
- **Do:** `validate:rng`, `validate:schematron` and `validate:dtd` and their `-report` forms in `urn:urdr:validate` (decision `validation-functions`), with schemas given by name, URI or as nodes, and Schematron phases as an option; SVRL reports for Schematron and one Urdr report format for the others; reports as XML that can be returned as JSON (decision `xml-to-json`); documentation in `docs/query/`.
- **Done when:** golden tests for each function and language pass; the TEI scenario of SA-08 also runs from a query.
- **Status:** first part in (`docs/query/validation.md`): the four RELAX NG and Schematron functions with schemas given as nodes, or compact syntax as a string. Schemas by name or URI wait for SA-08, `validate:dtd` for SA-10.

### SA-14 Static typing
- **Crates:** `urdr-xq-analyze`, `urdr-xq-plan` (`EXPLAIN`), `urdr-xq-lsp` (warnings). **Depends on:** SA-05.
- **Do:** the static type of every expression, with schema types from SA-05. Two levels (decision `static-typing`): for every query, sure-fail checks that reject only expressions raising a type error whenever they are evaluated, and warnings for paths whose static type is empty, shown by `urdr-xq-lsp` and in `EXPLAIN` (SA-D9); on request (`declare option urdr:static-typing "on";` or the request option), the pessimistic static type errors of the `staticTyping` feature (`XPTY0004`, `XPST0005` and the others QT3 expects). The feature is reported in the handshake. A sure-fail check never rejects an expression the query could evaluate without error (invariant 11).
- **Done when:** 85% or more of the 75 `staticTyping` QT3 tests pass on the visible set, with the holdout within 3 points; no QT3 test that passed before fails with the sure-fail checks on; a property test shows that no query the checks reject evaluates without error on generated inputs; every query in the dictionary workload compiles with static typing on, or the report lists why not.

## Order

Three lanes run side by side once SA-00 has its XSD harness:

- **Typed queries:** SA-01, SA-02 and SA-04 in parallel; SA-03 needs SA-01 and SA-02; SA-07 needs SA-03 and SA-04; SA-05 can start once SA-01 and SA-02 give a component model; SA-09 starts with its trait as soon as SA-01 exists; SA-06 closes the QT3 part; SA-14 follows SA-05. The slice above cuts across SA-01, SA-03, SA-04 and SA-07 and comes before each widens.
- **Other validators:** SA-10 and SA-11 can start at once; SA-12 starts when SA-09's trait exists.
- **Database:** SA-08 once SA-06 is in, then SA-13.
