# Validation (`urdr-xml-validate`)

This crate will check documents against XSD 1.1, RELAX NG, Schematron and
DTD schemas (decision `schema-languages`), and give validated documents
their types. The plan is the "schema awareness and validation" track in
`docs/work-packages/schema.md`. This page says what works today.

## XSD: reading schemas (SA-01, first part)

`xsd::load` takes schema documents, parsed by `urdr-xml-parse`, and builds
one `xsd::Schema` from them: the schema's components with every name
resolved. Components point at each other by index into the schema's
tables, so an element whose type contains the same element needs no
reference cycle. Every type in the table has a `TypeAnnotation`, the
object that validated nodes will link to (decision `type-annotations`).

What it reads so far, which is what the QT3 `atomic` schema needs:

- global and local element declarations (`name`, `ref`, `type`, an inline
  simple or complex type, `form`, `minOccurs`, `maxOccurs`, `nillable`);
- global and local attribute declarations and uses (`name`, `ref`, `type`,
  an inline simple type, `form`, `use`), and the four built-in `xsi:`
  attributes;
- named and anonymous simple types (SA-02): restrictions with every facet
  (`xs:assertion` through SA-09's trait, below), lists and unions, `final`
  and `finalDefault`;
- named and anonymous complex types with `xs:sequence`, `xs:choice` and
  `xs:all` (nested), `mixed` and `final`. A particle with
  `maxOccurs="0"` is no particle at all, as XSD 1.1 says;
- complex types derived from other types (SA-01): `xs:complexContent`
  extending or restricting a complex type, and `xs:simpleContent`
  extending a simple type or a type with simple content, or restricting a
  type with simple content (with facets, and an inline simple type) or
  with mixed content that may be empty. An extension's content is its
  base's followed by its own (an all group extending an all group makes
  one all group), with its base's attributes and the union of the
  attribute wildcards (`cos-ct-extends`); a restriction keeps the base's
  attributes it neither declares again nor prohibits. A base may contain
  an element of the type derived from it: that type gets its content
  once its base has one;
- named model groups (`xs:group`) and attribute groups
  (`xs:attributeGroup`), and references to them. A group may hold an
  element whose type refers to the group again, but not a reference to
  itself (`mg-props-correct.2`); an all group may only be a whole content
  model or be added to another all group (`cos-all-limited`). Attribute
  groups may refer to each other in a circle: as XSD 1.1 says, a type
  gets the union of their attributes, once each. Two different
  declarations of one attribute name in a type are an error
  (`ct-props-correct.4`, `ag-props-correct.2`);
- wildcards (`xs:any`, `xs:anyAttribute`) with `namespace` (`##any`,
  `##other`, `##local`, `##targetNamespace` and URIs), `notNamespace`,
  `notQName` (names, `##defined`, `##definedSibling`) and
  `processContents`. A name in `notQName` must be in a namespace the
  wildcard allows (`wc-props-correct.4`). A type's attribute wildcard is
  the intersection of its own and those of the attribute groups it
  refers to, with the type's own `processContents`;
- `defaultAttributes` on `xs:schema`: every complex type of that document
  gets the attribute group it names, unless it says
  `defaultAttributesApply="false"`;
- the built-in types, including the list types `xs:NMTOKENS`,
  `xs:IDREFS` and `xs:ENTITIES`. A schema document for the XSD namespace
  itself (the schema for schema documents) may define a type with the
  name of a built-in one, as it does for `xs:anyType`; the built-in type
  stands and the definition is not read;
- several schema documents with the same or different target namespaces,
  with names resolved across them;
- `xs:include` and `xs:import`, through a `SchemaResolver` the caller
  supplies (`xsd::load_with`): the crate opens no files and no URLs. An
  included document without a target namespace takes the including
  document's ("chameleon" include), and so do the unqualified names it
  refers to. Each document is read once, so include and import cycles end
  (the TEI's `tei_all.xsd` and its examples namespace import each other).
  A document is the same document when the resolver gives the same tree
  for it, or a tree with the same base URI: the browser's and the
  editor's resolvers parse a document again each time it is named. A
  schema is read from
  at most 1,024 documents (`xsd::MAX_DOCUMENTS`), and includes and imports
  nest at most 64 documents deep (`xsd::MAX_DEPTH`), so a hostile chain of
  documents cannot exhaust memory or the stack.
  A location the resolver does not find is not an error by itself;
  references to what it would have declared are (`src-resolve`). A
  location that names something other than well-formed XML is
  (`src-include.1`, `src-import.2`), as are an included document with
  another target namespace (`src-include.2.1`), an import of the
  document's own namespace (`src-import.1.1`) and an imported document
  with another namespace than the import names (`src-import.3.1`). An
  import of the XML namespace that the resolver cannot find declares
  `xml:lang`, `xml:space`, `xml:base` and `xml:id` as the W3C's schema
  document for that namespace does. A reference into a namespace that
  was imported from a location the resolver did not give is reported
  unsupported rather than `src-resolve`, since the document there might
  declare it;
- default and fixed values (`@default`, `@fixed`) on element and
  attribute declarations and attribute uses, each checked against its
  type when the schema is read (`a-props-correct.2`, `e-props-correct.2`;
  for an element of mixed content any text, if the content may be empty,
  `cos-valid-default.2.1`). Not both on one declaration
  (`src-attribute.1`, `src-element.1`); a default needs an optional
  attribute, and a prohibited one takes neither (`src-attribute.2`); a
  reference keeps a declaration's fixed value (`au-props-correct.2`);
- identity constraints (`xs:unique`, `xs:key`, `xs:keyref`, and
  references to them with `ref`), with selectors and fields in XSD 1.1's
  subset of XPath: paths of child steps, `.`, `*` and `prefix:*`, an
  optional leading `.//`, the `child::` and `attribute::` axes, a final
  attribute step in fields, and `|`. Unprefixed element names take
  `xpathDefaultNamespace` (on the selector or field, else on
  `xs:schema`). A keyref must refer to a key or unique constraint with as
  many fields (`c-props-correct`); an expression outside the subset is
  `c-selector-xpath` or `c-fields-xpaths`;
- conditional inclusion (`vc:minVersion`, `vc:maxVersion`,
  `vc:typeAvailable`, `vc:typeUnavailable`, `vc:facetAvailable`,
  `vc:facetUnavailable`), as an XSD 1.1 processor.

- substitution groups (`substitutionGroup`, with several heads as XSD
  1.1 allows), abstract elements, and the `block` and `final` of element
  declarations and complex types (with `blockDefault` and
  `finalDefault`). A member without a type of its own takes its first
  head's. A member's type must be derived from each head's type without a
  method the head's `final` forbids (`e-props-correct.4`), and no element
  may be in its own group (`e-props-correct.6`). Where a content model
  names a head, an element may be the head (unless abstract) or any
  member that is not abstract and that the head does not block: a head
  whose `block` says `substitution` takes no members, and one that blocks
  `extension` or `restriction`, or whose type does, takes no member whose
  type is derived by that method. Element Declarations Consistent and
  Unique Particle Attribution count every member a head does not block,
  abstract ones too, as XSD 1.1 says (bug 4337), and `##definedSibling`
  excludes the members too.

- `xs:redefine` and `xs:override`, through the same resolver. A
  redefinition replaces the component of the same name in the redefined
  document (and the documents it includes), and refers to the original
  where it names itself: a type's `base`, a group's or attribute group's
  reference. A redefined type must be derived from its original
  (`src-redefine.5`); a group or attribute group refers to its original
  at most once, with a group's reference occurring exactly once
  (`src-redefine.6.1.1`, `6.1.2`, `7.1.1`), and one that does not refer to
  it must restrict it (`6.2.2`, `7.2.2`). A redefinition must name a
  component the document defines. Redefinitions inside a redefined
  document are redefined in turn. An override replaces the component of
  the same kind and name outright, and takes the overridden document's
  defaults (`defaultAttributes`, `blockDefault` and the like), as if
  copied into it (§4.2.5); one that matches nothing is ignored, and an
  enclosing override wins over an inner one. A document both included
  and redefined or overridden, or redefined twice, is reported
  unsupported.

- open content: `xs:openContent` in a complex type (`interleave`,
  `suffix` or `none`) and `xs:defaultOpenContent` for every complex type
  of its document (on types with empty content only with
  `appliesToEmpty="true"`). An extension keeps its base's open content,
  with the union of the two wildcards if it has its own; a suffix cannot
  extend an interleave (`cos-ct-extends.1.4.3.2.2.3`). A type with empty
  content and open content has element-only content. A restriction's
  open content is checked with its content model: every sequence of
  children the restriction allows, through either, its base must allow
  too. `mode="none"` with a wildcard is `src-ct.6`.

Abstract complex types are read too, and notation declarations
(`xs:notation`, with a public or a system identifier, `src-notation`). A
value of `xs:NOTATION` or a type derived from it must name a declared
notation, and `xs:NOTATION` is only used through a type that restricts it
by enumeration: an element, attribute or simple content whose type is
`xs:NOTATION` itself, or a list or union with it as a member, breaks
`enumeration-required-notation`. Everything else (`targetNamespace` on
local declarations and the rest) gives
`SchemaErrorKind::Unsupported`,
never a schema that silently leaves it out. A schema that breaks a rule the reader checks gives
`SchemaErrorKind::Invalid` with the name of the constraint, as the
specification writes it (for example `src-resolve` or
`p-props-correct.2.1`).

Each schema document is checked against the schema for schema documents
for the elements the reader reads: only the attributes it allows, with
values of their types (names, IDs unique in the document, occurrence
counts, `form`, `use`, booleans, derivation sets, `xml:lang`, the
conditional inclusion attributes), and children in the order it gives;
`xs:appinfo` and `xs:documentation` may hold anything. Each complex type's
content model, and each named model group's, is checked for Element Declarations Consistent (one name,
one type) and Unique Particle Attribution (no child can match two
particles), the latter by exploring the sets of states the model's
automaton can be in, each read once, so the check takes time in
proportion to the sets and their moves; models of more than 5,000 states
are not checked for it yet. A content model that appears in many places
(every type that refers to one named group has a copy) is checked once:
`tei_all.xsd`, with 885 models of which 573 differ, compiles in about
0.4 s. A QName in a namespace
other than the document's target, XSD or XSI namespace needs an
`xs:import` of that namespace in the same document (`src-resolve.4.2`).
Global components are built in document order, so a schema with several
problems always reports the same one.

A complex type's restriction is checked against its base type
(`derivation-ok-restriction`): an attribute it declares again stays
required if it was, keeps a fixed value and has a type derived from the
base's; any other attribute needs the base's attribute wildcard; its own
wildcard allows no more than the base's, and checks as strictly; empty or
simple content restricts content that may be empty. A content model
restricts another when every sequence of children it allows, the other
allows too, as XSD 1.1 defines it (§3.4.6.4), and each child an element
particle matches is matched in the base by a wildcard or by an element
particle whose declaration it restricts: not nillable unless that one is,
the same fixed value, at least the same `block`, a type derived from that
one's by restriction. A wildcard cannot restrict an element particle,
and keeps a `processContents` at least as strict. The reader checks this
by exploring the two models' automata side by side (an all group's state
is how often each of its particles matched); models of more than 5,000
states are reported unsupported for it.

A simple type's restriction is checked against its base type (XSD 1.1
Part 2, section 4.3): each facet must apply to the base type's variety and
primitive type (`cos-applicable-facets`), have a value of the right kind
(an enumeration value or a bound must be a value of the base type), and
narrow what the base allows, not widen it (`maxLength-valid-restriction`,
`whiteSpace-valid-restriction` and the like), including the bounds the
built-in integer types have and the facets a base type marks `fixed`.
The facets of one type must agree with each other (`minLength` at most
`maxLength`, the lower bound below the upper one, `fractionDigits` at most
`totalDigits`). A list's item type may be atomic or a union without lists
(`cos-st-restricts.2.1`); no user-defined type may derive directly from
`xs:anySimpleType` or `xs:anyAtomicType`, and `final` forbids the
derivations it names. Patterns are compiled in XML Schema's own dialect
of regular expressions (`urdr_xsd_regex::Regex::xsd`): no anchors, a
pattern matches the whole value, block names the processor does not know
match every character (as XSD 1.1 allows), and an unescaped `-` cannot
end a range.

## XSD: validating documents (SA-03, first part)

`xsd::validate` checks a document (or an element) against a schema,
strictly, starting from the global declaration of its element. It
returns a new tree over the same nodes: each validated node carries its
type, typed value, `nilled`, `is-id` and `is-idrefs`, through the
`TreeSource` methods of `urdr-xdm` (decision `type-annotations`). The new
tree has a tree identifier of its own, so its nodes are new nodes, as
XQuery's `validate` requires. Nothing is stored: types live in memory only
(decision `schema-types-in-memory`).

`is-id` and `is-idrefs` follow the typed value (XDM 3.1, sections 6.2.4
and 6.3.4): a node is an ID when its typed value is a single `xs:ID`, so
an element of a list of `xs:ID` holding two values is not one, nor is a
union value another member type accepted; it is an IDREFS node when any
value of its typed value is an `xs:IDREF`, such as `a` in a list of a
union of `xs:integer` and `xs:IDREF` holding `1 a`.

`xsd::builtin_schema()` is the schema of no schema documents: the
built-in types and the four `xsi:` attributes. Validating against it
accepts an element whose `xsi:type` names a built-in type.

Every schema also knows the attributes of the XML namespace (`xml:lang`,
`xml:space`, `xml:base`, `xml:id`, typed as the W3C's `xml.xsd` types
them) for lax assessment and for attribute wildcards, when its documents
do not declare them (maintainer's choice, 23 Nov 2026; XSD lets a
processor know components by built-in knowledge, and Saxon does the
same). So in `validate lax`, `xml:id` is an ID that an IDREF can point
at. They are not global declarations: a `ref` to `xml:lang` or
`schema-attribute(xml:lang)` still needs an import of the namespace, and
strict validation of an attribute a type does not allow is still an
error.

What it checks so far:

- content models: sequences, choices and all groups with their
  occurrence ranges, text in element-only content, empty content; open
  content takes a child the model cannot take at that point, anywhere
  (`interleave`) or once the model is complete and from then on
  (`suffix`). When the children do not fit (`cvc-complex-type.2.4`),
  validation still goes through them, so one pass reports every error:
  the children before the misfit against what they matched, the misfit
  itself laxly (what is inside it is checked), and the children after it
  against their global declaration when there is one and laxly
  otherwise. Nothing is reported unsupported there, as the element is
  invalid either way;
- wildcards: an element particle that matches a child takes precedence
  over a wildcard that also does, as in XSD 1.1, so the two never compete
  in Unique Particle Attribution (two wildcards that can match one name
  do). What a wildcard matches is checked as `processContents` says:
  `strict` needs a global declaration and validates against it, `lax`
  validates against one if there is one, `skip` checks nothing (the
  element and its descendants get `xs:anyType`, attributes stay untyped).
  An element a wildcard matches whose global declaration's type is not
  derived from that of an element particle with the same name in the
  content model, or in the models of the types it restricts, is invalid
  (`cvc-complex-type.5`, the dynamic Element Declarations Consistent
  check). Schema location hints are not followed,
  so in a document with a hint for a namespace the schema has no
  component of, an element or attribute a `strict` or `lax` wildcard
  matches without a declaration is reported unsupported: the hinted
  schema might declare it. A hint for a namespace the schema has names a
  schema the validator has already, and changes nothing;
- values of built-in and user-defined simple types, in elements, simple
  content and attributes, with QNames resolved against the element's
  namespaces: the type's whitespace facet first, then its lexical space,
  then its facets (`cvc-pattern-valid`, `cvc-enumeration-valid`,
  `cvc-maxLength-valid`, ...); a list item by item and then as a whole; a
  union by its first member type that accepts the value, whose whitespace
  facet also gives the string the union's own facets see;
- attributes: undeclared ones and missing required ones;
- default and fixed values: an absent attribute with a default or fixed
  value is added to the validated tree, after the element's own
  attributes, with its type and typed value. An attribute in a namespace
  takes a prefix the element has for that namespace; when it has none,
  the element gets a binding of a prefix it does not use (`ns0`, `ns1`
  and so on), which its descendants inherit (namespace fixup, XSD 1.1
  part 1, section 3.4.5.1). An empty element takes its
  declaration's value as its typed value (its string value stays empty,
  as there is no text node). A present value must equal a fixed one in
  the type's value space (`cvc-au.1`, `cvc-elt.5.2.2.2.2`; for mixed
  content the same string and no child elements), and an element with a
  fixed value cannot be nilled (`cvc-elt.3.2.2`). A value of a type
  derived from `xs:ENTITY` must name an unparsed entity the document
  declares (`cvc-datatype-valid.1`; the in-memory tree keeps them,
  decision `unparsed-entity-functions`), so in a tree without a document
  type declaration no such value is valid;
- `xsi:nil`, and abstract types and elements (`cvc-elt.2`);
- `xsi:type`: the type it names must exist (`cvc-elt.4.2`; the built-in
  list types `xs:NMTOKENS`, `xs:IDREFS` and `xs:ENTITIES` exist in every
  schema) and, where the
  element has a declaration, be derived from the declared type without a
  method the declaration's `block` or the declared type's `block` names
  (`cvc-elt.4.3`); the element is then validated against it, and a
  default or fixed value of the declaration must be a value of it
  (`cvc-elt.5.1.1`). An element a `lax` or `strict` wildcard matches, or
  the document element, may have no declaration and be validated by its
  `xsi:type` alone. The dynamic Element Declarations Consistent check
  uses the `xsi:type` when there is one;
- members of substitution groups in place of their heads (see above);
- IDs and IDREFs, the XSD 1.1 way: every value of a type derived from
  `xs:ID` or `xs:IDREF` counts, also inside lists and unions; an ID belongs
  to the element that holds it as an attribute or child (an ID in the
  document element's own content belongs to none), so one element may
  repeat an ID, two may not; every IDREF must name an ID. Only when
  validation starts at a document node: an element validated on its own
  (XQuery's `validate` of an element, XSLT's validation of constructed
  elements, revalidation after an update of a parentless element) may
  refer to IDs outside it (decision [`validate-idrefs`](../decisions/validate-idrefs.md));
- identity constraints, once an element and everything in it is
  validated: the selector's elements must have distinct values of the
  fields for a unique constraint (`cvc-identity-constraint.4.1`), and for
  a key a value for every field too (`4.2.1`, `4.2.2`), none of them from
  a nillable element (`4.2.3`). Values compare in their value space, as
  lists item by item, and defaulted attributes count. A field may select
  at most one node, with a simple type (`cvc-identity-constraint.3`).
  Elements and attributes a `skip` wildcard matched are left out. Each
  value of a keyref must be one of the key or unique constraint it refers
  to, on the same element or on elements below it; a value two elements
  below have does not count (`4.3`);
- content of `xs:anyType`, validated laxly: elements and attributes with a
  global declaration are validated against it, the rest is `xs:anyType`
  and `xs:untypedAtomic`.

Atomic values in a typed value keep the nearest built-in type of the
type that accepted them as `type_annotation()` (`xs:token` for a
restriction of `xs:token`), which decides how they compare, sort and
cast, and link to the user-defined atomic type itself through
`schema_type()` and `annotation()` (decision `user-type-values`): for a
list, the item type; for a union, the member type that accepted the
value. The link is a small number into a process-wide list of
schema-defined atomic types (`urdr_xdm::SchemaTypeId`), filled when a
schema is loaded, so values stay as small as values of built-in types.

Typed values follow the data model: element-only content has none
(`typed_value` gives `None`, and atomizing it is `FOTY0012`), mixed and
`xs:anyType` content gives the string value as `xs:untypedAtomic`, a
nilled element gives the empty sequence.

The validated tree leaves out the text children of an element whose type
has element-only content. They can only be whitespace (other text makes
the element invalid), and construction from a PSVI ignores them (XDM 3.1,
section 6.2.4). So `child::node()` of such an element gives no text nodes,
and the string values of it and of every element around it do not
contain that whitespace. Comments and processing instructions stay.

A simple type counts as derived from a union only when the union has no
facets of its own (§3.16.6.3): a restriction of a union may reject values
its members accept.

A content model is matched by a nondeterministic automaton built from
it, so matching takes time in proportion to the children times the
model's size, whatever the model. `minOccurs` and `maxOccurs` are
expanded into copies; a model that would need more than 100,000 states is
reported unsupported until SA-01 compiles models into automata with
counters.

Errors name the constraint (`cvc-complex-type.2.4`, `cvc-datatype-valid.1`,
...) and the path of the node. Each step of the path gives the node's
position among its siblings of the same name, such as
`/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[2]/@n`,
so that an editor can find it in the text. Schema location hints are not
followed inside the validator. The protocol's
`Validate` request reads the location hints itself to pick the schema
(decision `validate-request`).

## XPath in schemas (SA-09, the trait)

XSD 1.1 assertions and type alternatives, and Schematron rules, are
written in full XPath. This crate cannot use the query engine (it sits in
a lower layer), so `xpath::XPathCompiler` is the trait through which a
validator compiles an expression (with the schema's namespaces, default
element namespace and the variables it may use, such as `$value`) and
`xpath::CompiledXPath` runs it on a context item, giving a sequence or its
effective boolean value. The query engine implements it
(`urdr_xq_exec::SchemaXPath`); a caller without an implementation passes
none, and a schema that needs full XPath then fails with an error that
says so.

### Assertions

`xsd::load_with_xpath` reads a schema as `load_with` does and compiles its
assertions through the implementation it is given; `load` and `load_with`
report a schema with assertions as unsupported. An assertion whose XPath
has a static error makes the schema invalid (`as-props-correct`). The
XPath sees the namespaces in scope where the assertion is written, and
`xpathDefaultNamespace` (on the assertion, else on `xs:schema`) gives the
default namespace of element names. One limit for now: an assertion that
names one of the schema's own types (`instance of my:type`) is reported as
unsupported, because the schema's types are not yet in the XPath static
context.

- An `xs:assertion` facet holds when its test is true with the value
  bound to `$value` (a list type's whole list) and no context item. A
  restriction keeps its base's assertion facets. A value that fails one
  breaks `cvc-assertions-valid`.
- An `xs:assert` on a complex type holds when its test is true with the
  element as context item. A type keeps its base's assertions, by
  extension and by restriction. Like an everyday inspector who is handed
  one parcel and not the whole truck, the test sees a tree of its own: the
  element, its attributes and descendants with their types, and nothing
  outside them (no parent, no siblings, no document). The element itself
  has the type `xs:anyType` there, since its own validation is not over;
  comments and processing instructions are left out (bug 13935).
  `$value` is the element's typed value when its type has simple content,
  else empty. A failing test, or one that raises an error, breaks
  `cvc-assertion`. Assertions run once the rest of the document is valid.

XPath in a schema reads no documents and no collections; the default
collection is empty.

### Type alternatives

An element declaration may carry a type table: `xs:alternative` children,
each a test and a type (by `@type` or inline), the last one possibly
without a test as the default. Think of a sorting desk that looks only at
the label on a parcel, never inside it: when an element is validated, the
first alternative whose test holds gives its type, else the default's, else
the declared type. The test sees the element with its attributes and
nothing else: no children, no parent, everything untyped. It also sees the
attributes the element inherits: an attribute is inheritable when its
attribute use says so (`inheritable="true"`), else its declaration; the
nearest ancestor's copy counts, and an attribute the element has itself
hides an inherited one of the same name. A test that raises an error does
not hold. An `xsi:type` must then name a type derived from the selected
one. Selecting `xs:error`, the type with no valid instances, makes the
element invalid (`cvc-type.1`).

The reader checks that each alternative's type is `xs:error` or derived
from the declared type (`e-props-correct.7`); that like-named element
particles of one content model, and an element particle and the global
declaration a strict or lax wildcard of the model takes, have equivalent
type tables (`cos-element-consistent`: the same tests, written alike in
the same static context, selecting the same types); and that a
restriction keeps whether each attribute is inheritable
(`derivation-ok-restriction.2.1.4`). Tests are compiled when the schema
loads, as for assertions.

## RELAX NG (SA-11)

RELAX NG is the schema language TEI publishes its main schemas in
(`tei_all.rng`). A RELAX NG schema is a grammar: patterns say which
elements, attributes and text may appear where, and in what order. Unlike
XSD it gives the data no types; it only answers "valid or not, and where
not".

`rng::load` reads a schema in XML syntax from a document or element node;
`rng::load_with` also finds the documents that `include` and
`externalRef` name through an `rng::Resolver` (the crate opens no files
and no URLs itself). Relative `href`s are resolved against the base URI of
the element that holds them, `xml:base` included. The reader:

- checks the syntax of section 3 of the specification: which elements,
  attributes and children are allowed, NCNames and QNames (names follow
  XML 1.0 before its fifth edition, so a name cannot start with a
  combining mark), and `datatypeLibrary` URIs;
- simplifies the schema as section 4 says: annotations (elements and
  attributes in other namespaces) are dropped, `ns` and `datatypeLibrary`
  are inherited, `externalRef` and `include` are replaced by what they
  name (with `start` and `define` overridden inside `include`), `div`
  disappears, definitions of one name are combined by `choice` or
  `interleave`, nested grammars and `parentRef` are resolved;
- reports an incorrect schema with the reason and the place: references to
  undefined names, loops through `include` or `externalRef`, a definition
  that refers to itself without an element in between, unknown datatypes
  and invalid values (also in definitions nothing refers to), and the
  restrictions of section 7 (prohibited paths, data mixed with other
  content, the same attribute twice, `interleave` with the same element
  or text on both sides).

Datatypes: the built-in library (`string`, `token`) and the XML Schema
datatypes (`http://www.w3.org/2001/XMLSchema-datatypes`) with their
facets as parameters (`length`, `minLength`, `maxLength`, `pattern`, the
four bounds, `totalDigits`, `fractionDigits`); `enumeration` and
`whiteSpace` are not parameters in RELAX NG and are errors. `value`
compares in the datatype's value space (`010` equals `+10` as an
integer), with QName values resolved against the schema's namespaces.
Annotations such as `a:defaultValue` are read past, never applied. The
ID, IDREF and default-value checks of the separate DTD compatibility
specification are not done.

`rng::validate` checks a document or element node. It matches by
derivatives (James Clark's algorithm): each start tag, attribute, piece of
text and end tag turns the pattern into the pattern for what may still
follow. Patterns are shared and their derivatives remembered in the
schema, so a schema gets faster with use; validations against one schema
take turns. On an error, validation goes on as if the offending part were
absent, so one run reports every problem, each with the path of the
element or attribute and what was expected, for example:

```text
/TEI/teiHeader[1]/bogus[1]: element 'bogus' is not allowed here; expected fileDesc
/book/@year: the value 'MCDX' of attribute 'year' is not valid
/book: element 'book' lacks required attributes: year
```

### Compact syntax

`rng::load_compact` reads a schema in compact syntax (`.rnc`, the form
`element foo { attribute bar { text }, empty }`). It is translated into
the XML syntax, as Annex C of the specification defines, and read by the
same reader, so both forms behave the same. The translation handles
`namespace`, `default namespace` and `datatypes` declarations (`xml` and
`xsd` are predeclared), `\x{…}` escapes, literals in all four quote
styles joined with `~`, escaped identifiers (`\element`), `include` with
overrides and `external` (with `inherit`), and annotations, which are
checked (no repeated or `xmlns` attributes, no RELAX NG names, no elements
on a value or after the schema's top pattern) and dropped. A syntax error
gives the line and column. The documents a compact schema includes are
compact too; the resolver gives their text through
`Resolver::resolve_compact`.

### Measures

All 385 schema cases and 580 documents of James Clark's test suite give
the expected verdict, and all 87 cases of its compact syntax suite are
read exactly as their XML form (`docs/testing/rngtests.md`). TEI P5's
`tei_all.rng` (4.12.0) loads in about 0.25 seconds and validates
`testdata/fixtures/Sermo_de_die_iudicii.xml` in about 6 ms the first time
and under 1 ms after (release build); `tei_all.rnc` gives the same
results (`docs/testing/tei.md`).

## Schematron (SA-12)

Schematron checks what grammars cannot: rules written in XPath, such as
"every `@target` points at an existing `@xml:id`". A schema holds
*patterns*; a pattern holds *rules*; a rule names the nodes it applies to
(its `context`, such as `tei:ref`) and holds *checks*. An `assert`
complains when its test is false, a `report` speaks up when its test is
true. Within a pattern a node is checked by the first rule whose context
matches it. *Phases* choose which patterns run. TEI's schemas carry
Schematron rules inside the RELAX NG grammar.

`schematron::load` reads an ISO Schematron schema (2020 edition) from its
`sch:schema` element; `schematron::load_embedded` collects the rules
embedded in a RELAX NG grammar, as in `tei_all.rng`. Both take an
`xpath::XPathCompiler`, which the query engine implements (SA-09), and an
`rng::Resolver` for the files `sch:include` and `sch:extends` name. The
reader handles:

- patterns, rules, `assert` and `report` with `id`, `role`, `flag`, `see`,
  `subject` and `xml:lang`; `value-of` and `name` in messages (`name`
  gives the context node's name, or with `path` the value of that
  expression);
- `let` at every level, with `value` or with element content (the
  variable is then the content). Variables of the schema, of the phase
  that runs and of the patterns are global; a rule's are local to the
  rule. Two global variables may not share a name, except that a phase's
  variable replaces one of the schema's (decision `schematron-variables`,
  following SchXslt);
- phases (`#ALL`, `#DEFAULT` and `defaultPhase`), abstract patterns
  (`is-a` with `param`), abstract rules (`extends rule`, only within the
  same pattern), `include` and `extends href` (recursively, relative to
  the including file), diagnostics and properties;
- a pattern's `documents` expression: the pattern runs on the documents it
  names, found through the resolver given to `schematron::validate_with`;
- every query binding: `xpath` and `xpath2` run as XPath 2.0, `xpath3` as
  XPath 3.0, `xpath31` and the XSLT bindings (`xslt`, `xslt2`, `xslt3`) as
  XPath 3.1, whose function library took in the XSLT functions schemas
  use, such as `generate-id`. In the XSLT bindings `current()` is the node
  the rule is checking. The other parts that need XSLT itself (`xsl:key`, `xsl:function`,
  `xsl:copy-of` in a property) fail with an error naming the element,
  until the XSLT track provides them (decision `schematron-xslt-parts`).

A static error in an expression (an unknown variable or function, a syntax
error) makes the schema incorrect, with the element's path.
`schematron::validate` runs a phase (`Options::phase`) and returns a
`Report`: the active patterns, the rules that fired and the messages, in
document order. `Report::is_valid` is false when any failed assert or
successful report remains, ignoring those whose `role` is `warning`,
`warn`, `info`, `information` or `nonfatal` (decision `schematron-validity`). `Report::to_svrl` writes the report as
SVRL, with locations such as `/Q{}book[1]/Q{}chapter[2]/@Q{}n`. A dynamic
error in an expression stops the run with the expression and the node.

Each rule's context runs as an expression over the whole document, so a
schema with many rules walks the document many times: `tei_all.rng`
embeds 96. A rule whose context can only match elements or attributes of
certain names (`tei:span`, `tei:rt/@to`, `(tei:a | tei:b)[@n]`, judged by
local name) is not run at all when the document uses none of those names.
It could select nothing there, so the report is the same. Contexts that
may match other names (`tei:*[@when]`, `node()`, a variable) always run.
On a 5 MB TEI document this makes the Schematron part of a `tei_all.rng`
check about three times faster.

With the query engine's XPath, 45 of the 50 cases of the Schematron
conformance suite pass (`docs/testing/schematron.md`), and TEI's own rules
from `tei_all.rng` run on the TEI fixture in about 50 ms (debug build).

## DTD (SA-10)

A DTD declares which elements a document has, what each may contain and
which attributes it takes. The parser keeps every declaration it reads
as a `urdr_xml_parse::doctype::DocumentType`, given by
`Parser::document_type` or `parse_document`. It does not validate
(decision `dtd-validation`). `dtd::validate(&doctype, &node)` checks a
document or element against the declarations and returns every validity
error, each with a path such as `/doc/p[2]/@id`.

It checks the validity constraints of XML 1.0:

- **The declarations:** each element type and notation is declared once.
  Mixed content and enumerations name nothing twice. An element type has
  at most one `ID` and one `NOTATION` attribute, and no `NOTATION`
  attribute if it is `EMPTY`. An `ID` attribute is `#IMPLIED` or
  `#REQUIRED`. Defaults fit their types, and notations named by
  attributes and unparsed entities are declared.
- **Elements:** the root element is the type the document type
  declaration names, and every element type is declared. `EMPTY` elements
  have no content. Mixed content holds only the listed elements. Element
  content holds only whitespace between children that match the content
  model. Models are matched by a small automaton; DTD models have no
  counters, so matching takes time in proportion to the children.
- **Attributes:** every attribute is declared, including namespace
  declarations. Values fit their types: names, name tokens, enumerations
  and notations. `#FIXED` values match, `#REQUIRED` attributes are
  present, IDs are unique, every IDREF names an ID, and `ENTITY` values
  name unparsed entities. In a document read with namespaces, `ID`,
  `IDREF`, `ENTITY` and `NOTATION` values have no colon.
- **What only the parser sees:** CDATA sections, character references
  and entity references where the DTD allows none, parameter-entity
  nesting, undeclared entities, and the standalone declaration. The
  parser notes these in `DocumentType::problems`, and `validate` reports
  them.

Names are compared as written (`prefix:local`). XML 1.0 defines validity
before namespaces, so namespace declarations count as attributes. A
tree does not record where a namespace was declared, so the validator
treats the bindings an element has and its parent lacks as declared
there. A redundant redeclaration of the parent's binding goes unseen.

The external subset and external parameter entities are read only
through the caller's `EntityResolver` (invariant 16). When part of the
DTD was not read, `DocumentType::complete` is `false` and validation
fails with an error that says so.

In a document parsed for the query (`fn:parse-xml`, a file or a web
address), attributes declared `ID`, `IDREF` and `IDREFS` already reach
`fn:id` and `fn:idref` through the parser's `AttributeType`, with or
without validation. A stored document does not keep these types yet, so
there only `xml:id` counts (`docs/storage/nodestore.md`, "Not yet").

`urdr-xml-validate/tests/dtd_conformance.rs` runs the `valid` and
`invalid` tests of the XML conformance suite (`docs/testing/dtd.md`):
956 of 957 give the expected verdict.

## Checking a document against its hints (`check`)

The rules for checking a document against the schemas it names live in
`check`, so the server's `Validate` request (`urdr-engine`) and Urðr
Studio's offline check (`urdr-validate-wasm`, decision
`offline-validation`) follow the same ones:

- `all_hints` reads the hints in the order written: `xml-model`
  processing instructions, the document element's `xsi:` attributes,
  then the DOCTYPE. `kind_of` names each hint's language from
  `schematypens`, then `type`, then the file extension.
- `plan` orders the checks: every XSD hint together as one schema, then
  the others one by one. A RELAX NG grammar runs the Schematron rules it
  carries, unless a Schematron hint names the same grammar (as TEI
  documents do), which runs them instead.
- `language_of` reads a schema document's real language from its element,
  since documents in the wild name an XSD with RELAX NG's namespace.
- `schematron_rules` reads standalone rules or the rules a grammar
  embeds.
- `xsd_issues`, `rng_issues`, `schematron_issues` and `dtd_issues` turn
  each validator's errors into `Issue`s, with paths in the form XSD gives
  them (`canonical`) and Schematron roles as severities.

Finding, downloading and caching the schema documents stays with the
caller: the server reads the database and its schema sites, the browser a
project's files and the web.
