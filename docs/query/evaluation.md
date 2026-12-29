# Query plans and evaluation (`urdr-xq-plan`, `urdr-xq-exec`)

A query goes through four steps: parse (`urdr-xq-syntax`), analyze
(`urdr-xq-analyze`), **plan** and **evaluate**.

## Plans (P1-02)

`lower` turns the analyzed syntax tree into a tree of plan operators
(`Op`). Each operator does one job: produce a literal, take an axis step,
filter by a predicate, compare, and so on. Writing the query in this
smaller vocabulary lets later work rewrite it (for example replacing a
path step with an index lookup, P1-14) without touching the parser.

Rewrites applied today:

- `//x` is short for `/descendant-or-self::node()/child::x`. That visits
  every node twice, so it becomes `descendant::x` whenever the result
  cannot change, which is when each of `x`'s predicates keeps or drops a
  node whatever its position: it gives a boolean (`[@n = 'a']`) or only
  nodes (`[@n]`, `[author/name]`), and does not ask for the position or
  the size. `//x[1]` keeps the long form, because it means "the first `x`
  child of each parent", not "the first `x` in the document".
- Literals are parsed once, at planning time.

Planning recurses once per nesting level of the query, as parsing does,
and a stack overflow aborts the whole process. So `lower` keeps what one
level puts on the stack small: the function that looks at the kind of an
expression only chooses, and each kind (a conditional, a call, a `for`
clause, a pragma) is lowered by a function of its own, so a level holds
what its own kind needs and not room for every kind. The deepest nesting
the parser accepts (395 nested `if`, `for` or `try` expressions) is
lowered with 0.6 MiB of stack in a release build and 1.9 MiB in a debug
build. It took 3.1 MiB and 28 MiB before, more than the 2 MiB of a
default thread and, in a debug build, more than the 16 MiB of the
server's query threads. `crates/urdr-xq-plan/tests/nesting_stack.rs`
lowers each kind of nesting at that depth with 1 MiB of stack (4 MiB in
a debug build). The XQuery an XSLT stylesheet compiles to nests deeply
and is lowered the same way.

The engine keeps the last 512 plans it made, by query text, language and
(for XPath) the variables the host declares (`crates/urdr-engine/src/plans.rs`).
A query sent again, with the same or other external variable values, is
not parsed, analysed or planned again. A plan that imports a library
module or a schema is not kept, because it depends on what is stored
and on what the user may read; neither is one of a query over 16 KB.
Through the server, an exact lemma lookup at 1 GB spent about a tenth of
its CPU time compiling.

For each database a query reads, the engine lists the collections the
user may read and reads the documents and index hits in one job of the
database's thread. They were two jobs, and each job costs two thread
switches. With the kept plans, an exact lookup through the server went
from 0.283 to 0.266 ms at the median and from 0.92 to 0.73 ms at p99
(1 GB, one user).

### The path index hook

`use_path_index` rewrites a plan to use the always-on path index
(P1-14a). Think of the index as the index at the back of a book: for each
path, such as `/TEI/text/body/entry/@num`, it lists where those nodes are.
Instead of reading a whole document to find every `lemma`, the query
looks the path up.

The rewrite takes the longest start of a path that the index can answer:
a path from the document node (`/` or `//`) made of child, attribute and
`//` steps with name tests (`lemma`, `*`, `*:p`, `Q{uri}x`). It stops at:

- a step with a predicate that might be positional, such as `[1]` or
  `[@n]`, or that asks for `position()` or `last()`, such as
  `[position() le 2]`: those count among the nodes the step selected
  from one parent, not among all the index lists. Only plain true/false
  tests such as `[@page = '3']` are kept, and they run on the index's
  nodes afterwards;
- an attribute step (attributes have no children);
- a kind test (`text()`, `comment()`) or another axis (`ancestor::`).

The steps after that run as before on the index's nodes. Relative paths
(`a/b`, `.//a`) depend on the context node, so they are not rewritten.

Each scan keeps the original steps as a fallback. When the host has no
index result for a scan, such as for an in-memory document, the evaluator
walks the document instead, so a rewritten plan always gives the same
answer.

The maintainer chose to use the index **whenever a path fits**, with no
cost model yet, and to **read the index before the query starts**. The
engine reads the document and the entries of every scan in one snapshot,
then runs the query, which never waits for storage. Results reach the
evaluator as an iterator (`IndexResults`), so they could later come in
batches for queries that stop early on huge documents.

`explain` prints the plan, one operator per line:

```text
Path
  Path
    Path
      Root
      AxisStep descendant::lemma
        Predicate
          GeneralComparison =
            ContextItem
            Literal xs:string "všemír"
    AxisStep ancestor::entry
  AxisStep attribute::num
```

With the path index, the first steps become one scan:

```text
Path
  Path
    Filter
      IndexScan #0 path-index //lemma
        Value-index . equal to
          Literal xs:string "všemír"
      GeneralComparison =
        ContextItem
        Literal xs:string "všemír"
    AxisStep ancestor::entry
  AxisStep attribute::num
```

### Value lookups

The path index says *where* the `lemma` elements are; the value index
(P1-14b) also says *what they contain*. When the first predicate on a
scan's last step compares a value that the value index holds, the scan
carries a `Value-index` line, and the host asks the value index for only
the nodes that can match. The shapes, with `node` being `.`, one child
element or one attribute:

- `[node = value]` and `[node eq value]`, either way round;
- `[starts-with(node, value)]`;
- one of these inside an `and`.

`value` is a literal that compares as a string, or an external variable
(the host checks its value when the query runs). Under the codepoint
collation the index's exact form answers. Under the `fold` collation
(as the default collation, or as `starts-with`'s third argument) the
index's folded form answers, and `EXPLAIN` says `folded equal to` or
`folded starting with`. Any other collation leaves the scan without a
value lookup. The predicate stays above the scan as a filter, so the index
only has to find every node that could match: a long value or a wrapper
element comes back as a candidate and the filter decides. `starts-with`
with an empty prefix matches every node, even one with no value, so it
never uses the index.

### Collections and other documents

A path may also start at `fn:collection(...)` or `fn:doc(...)` instead of
`/`, when the name is a literal or an external variable:

```text
Filter
  IndexScan #0 path-index //entry
    From
      Call fn:collection#1
        Literal xs:string "dictdb/dict"
    Value-index @search equal to
      Literal xs:string "vesmir"
  GeneralComparison =
    AxisStep attribute::search
    Literal xs:string "vesmir"
```

The engine then looks the path and value up across every document of the
collection, reads only the documents with hits, and hands the evaluator
the found nodes through `IndexResults::scan_source` (decision
`collection-reads`). When every axis step in the query goes down
(child, descendant, attribute, self), and the query has no `/` root
expression, no function items, no call of an external function, and no
call of a function that reaches the root, the ancestors or the whole
document (`fn:root`, `fn:id`, `fn:lang`, `fn:path` and a few more), a
document read only for scan hits is read in part: each hit's subtree
and its ancestors with their attributes (`NodeStore::read_partial`,
decision `partial-reads`). The bodies of the functions the query
declares are part of its plan, so the same check covers them. A query
that changes stored nodes in place (`insert`, `delete`, `replace`,
`rename`, `invoke updating`, outside the `modify` clause of a copy)
reads the nodes beside the hits as well, since the changed document is
built from the tree the query read (`changes_nodes_in_place`, decision
`edit-reads`). The context document is read in part in the same way when
the query looks at it only through index scans (`context_use`, decision
`context-reads`). A call that is not the start of such a scan, such as
`collection("dictdb/dict")[contains(., "x")]`, needs its documents whole.
`document_calls` lists those calls for the host. How names map to stored documents is in
[`../guide/collections.md`](../guide/collections.md) (decision
`collection-uris`).

#### Collections read one document at a time

A host may give the nodes of a collection, or of a scan, late:
`AvailableDocuments::collection_late` and `IndexResults::scan_late` give a
`LateItems`, which knows how many nodes there are and reads them a
document at a time (decision `collection-pieces`). The engine does so for
more than a little of a collection. The evaluator then

- streams them (`eval::late_items`), so a query that is done with a
  document lets go of it before the next is read;
- divides a `for` loop over them among its threads, each reading the
  nodes of its own turns (`division::Input::Late`);
- evaluates a path of axis steps from them document by document
  (`eval::by_document`, and `path_by_document` for prepared steps): the
  nodes of one document are sorted and handed on before the next
  document's. An axis step stays in its document and the documents come
  in document order, so this is the order of the whole. A path that
  sorts holds one document more for each such step.

What holds a node holds its document: `order by`, `group by`, `reverse`,
a variable used several times that the planner cannot write out, and the
result itself, which is complete before its first item is sent. When these documents
are too many, the host may give nodes of trees that read themselves back
(decision `documents-put-back`); the evaluator does not see a
difference.

#### Sources and paths bound to variables

Before the rewrite, `use_path_index` puts sources bound to variables back
into the paths that use them (`inline_document_sources`), because the
rewrite only sees a path whose start is written out. Without this,

```xquery
let $c := collection("NajdiSlovo/Haller")
return ft:search($c//lemma | $c//example, '"voda"')
```

starts its paths at `$c`: the engine reads every document of the
collection and the search walks them all, where the same query written
with `collection(...)//lemma` reads only the documents with hits. Think of
a note saying "the dictionary shelf": the planner now reads the note and
goes to the shelf's index, instead of carrying the whole shelf around.
The calls are deterministic, so the result does not change. Seen through:

- `let $c := collection(...)` or `doc(...)`, also through further
  variables (`let $d := $c`); the `let` clause goes away;
- `declare variable $c := collection(...);`;
- a parameter of a declared function, at a call that passes the source:
  the call goes to a copy of the function with the source in its body
  (literal arguments of the same call go in too, so that
  `ft:search($c//x, $q)` has its query); at most 64 copies per query;
- `for $d in collection(...) return $d//entry`, a path from the variable
  and nothing else, which gives the same nodes as `collection(...)//entry`;
- `let $u := $c//lemma | $c//example`, a path or union of paths from a
  source, when `$u` is used once and not where it could run more often
  than the `let` (after a `for`, in a predicate or a function body);
- `let $q := 'voda'`, a literal or an external variable, so that search
  queries and value lookups see their operand.

A binding stays when its declared type might reject the value
(`as element()*`; `item()*`, `node()*` and `document-node()*` are fine),
when a `group by` regroups it, or when it is used in a library module,
whose relative URIs resolve differently. A `for` loop whose body does more
than one path, such as `for $d in collection(...) return ft:search($d//x,
...)`, stays too: each document searched alone scores on its own. Write
the path from the collection instead. Updates are not special: a query
that changes stored nodes in place still reads its documents whole.

None of this makes a query slower than before. A source used on its own
where it would be evaluated again and again (`for $i in 1 to 1000 return
count($c)`) stays in its variable, which holds the documents once; only
the paths from it are rewritten. A path from a variable is put in only
when it runs no more often than the variable did.

Two engine choices keep index scans from losing to a plain walk (measured
on 300 documents of 100 entries). A document with more than 24 scan hits
is read whole rather than in part (decision `partial-reads`). A scan of
`//*` or `//@*` without a value lookup finds every element or attribute,
which the index cannot narrow: the engine reads the documents and lets the
scan walk them instead of listing every node from the index.

To know which documents a collection holds, the engine lists them in the
catalog. Each database keeps those lists from query to query, so a lookup
in a collection of thousands of documents does not list them all each
time. A list is kept with the commit timestamp of the snapshot it was read
in and is dropped once a commit makes a newer snapshot: snapshots with the
same timestamp see the same documents, so every query still sees exactly
what its snapshot holds. A user who may read fewer sub-collections gets a
list of their own. Whether a collection's value index may be used is read
with each query, because building a deferred index changes it without a
commit.

The evaluator itself knows nothing of storage: `fn:doc`,
`fn:doc-available`, `fn:collection` and `fn:uri-collection` ask the
`AvailableDocuments` the host put in the dynamic context, which answers
from what was read. Without one, they raise `FODC0002`. A document that
`fn:doc` or `fn:doc-available` names with an address the query computes
is read when the evaluator first asks for it, in the snapshot of the
documents read before the run (decision `late-reads`); the evaluator then
waits for storage for that read.

`fn:unparsed-text`, `fn:unparsed-text-lines`, `fn:unparsed-text-available`
and `fn:json-doc` ask `AvailableDocuments::unparsed_text`, whose default
answer is `FOUT1170`: the server's engine offers no text resources, so
these functions read no files (see
[`../security/permissions.md`](../security/permissions.md)). A text that
holds a character XML cannot hold raises `FOUT1190`, and so does an
encoding name Urdr does not know. A file is decoded by its byte order
mark, else by the `$encoding` argument, else, when it starts with an XML
declaration, by the encoding that declares, else as UTF-8.

`fn:json-doc` asks `AvailableDocuments::resource_bytes` instead, which by
default encodes what `unparsed_text` returns as UTF-8. It decodes the bytes
as RFC 7159 says: a byte order mark if there is one, otherwise the pattern
of zero bytes in the first four (UTF-32 or UTF-16, big or little endian),
otherwise UTF-8. Bytes that are not valid in that encoding raise
`FOUT1200`.

Relative URIs given to these functions, to `fn:doc` and to
`fn:collection` resolve against the static base URI (a collection URI that
cannot be resolved raises `FODC0004`), which the host passes to `lower_with_base` and
`declare base-uri` may change; the plan keeps it in its `Program` root.
Without one they reach the host as written. A collection may hold any
items, not only documents: `fn:collection` asks
`AvailableDocuments::collection_items`, which by default returns the nodes
`collection` returns. `fn:static-base-uri()` is
folded while lowering, and `fn:resolve-uri($r)` gets the static base URI
as its second argument (`FONS0005` without one). A `$relative` or
`$base` that is not a valid URI (a bad `%` escape, or a colon in the first
segment of a relative reference) raises `FORG0002`, and so does a relative
`$base` (erratum FO.E1). Spaces are accepted and kept as they are, as in
a legacy extended IRI: `resolve-uri('this doc.html', 'http://example.com/')`
is `http://example.com/this doc.html`. Resolution follows RFC
3986 (`urdr_xml_parse::uri`, shared with `xml:base`). Constructed elements
and documents take the static base URI as their base URI.

The pragma `urdr:static-base-uri` gives the code in its body another
static base URI, for all of the above:
`(# urdr:static-base-uri http://example.com/a/ #) { resolve-uri('b'), <e/> }`.
A function called in the body keeps the base URI of its own module. XSLT
uses it for an `xml:base` on a stylesheet element (XSLT 3.0, section
5.1.1).

The pragma `urdr:documents N` makes `fn:doc`, `fn:doc-available`,
`fn:collection` and `fn:uri-collection` in its body read another set of
documents than the available documents of the dynamic context: the
host's set `N`, entry `N - 1` of `DynamicContext::document_sets`.
`(# urdr:documents 1 #) { doc('a.xml') }` and `doc('a.xml')` may then be
two different nodes; within a set a URI names the same node every time.
`0` names the context's own documents again, which a set the host did
not give falls back to as well. The number is part of the static context
of the code (`StaticScope::documents`), like the base URI: a function
called in the body reads what its own body says, a function item made in
the body (`doc#1`, an inline function, what `fn:function-lookup` finds)
reads set `N` wherever it is called, a document bound outside the body
is not read again, and an expression compiled at run time reads the set
of the code that compiles it (`LowerOptions::documents`). XQuery never
sets it. XSLT uses it for the code of a package whose `xsl:strip-space`
rules differ from the top-level package's (XSLT 3.0, section 4.3).

### Top-N lookups

A query that sorts an index scan's hits and keeps the first few,

```xquery
(for $l in collection("dictdb/dict")//lemma[starts-with(., "pro", "urn:urdr:collation:fold")]
 order by string($l) collation "http://www.w3.org/2013/collation/UCA?lang=cs"
 return $l)[position() le 50]
```

would read every hit's document to sort them all and keep 50. For the
hits whose whole string value the value index holds (values of up to 200
bytes, not wrapper elements) and that it decides, the engine sorts the
hits by those values itself, in the `order by` collation, and reads only
the first `N` (`crates/urdr-engine/src/topn.rs`). It reads the hits it
cannot order this way too (a long value, a wrapper element's
candidates), and the query orders them with those `N`: a hit it can
order but did not keep is behind `N` hits that match, so it cannot be
among the first `N`. In an ascending order in a collation with a
folded bound (see "Stopping early" below), a long value whose stored
start (its first 200 bytes) already sorts after the last of the first
`N` is left out too, unread: the part of the start before its last
white space is compared at primary strength, and nothing after white
space can move a string before a primary difference already found
(`FoldedBound::start_sorts_after`). At 1 GB the lemma prefix `rid`,
which also finds 17,000 long lemmas starting `řidč.` (after every
`rid…` in Czech), went from 2 to 4 s to about 40 ms. Ties are broken by
document path and document order, which is the order the evaluator
receives the hits in; its sort is stable, so it then gives the same
first `N` it would have given from all of them. The engine keeps the
first `N` so far as it goes through the hits. They come from the index
in the order of their folded values, which is close to the query's
order, so taken in that direction (backwards for `descending`) most
hits are out after one comparison with the last of those `N`: about one
collation comparison per hit, where selecting from all of them took two
or three. A prefix with 26,000 hits spent a fifth of its time there. In
an ascending order the hits are kept as the index hands them over
(`ValueIndex::eq_each`, `starts_with_each`), with their values borrowed
from the index entries, so only the values of hits that go in are
copied: making and freeing one string per hit took a quarter of that
prefix's time. In a `descending` order most hits would go in and be
pushed out again, so those are collected and taken backwards. Before,
one long value among a prefix's hits made the engine read every hit's
document, which a query memory limit could refuse.

**Stopping early (decision `prefix-early-stop`).** In an ascending order
in the root UCA collation or in Czech, Slovak or English (with spaces,
punctuation and digits handled by default), a prefix lookup does not
read every hit. The index files values by their folded keys, and for
the characters space, `-`, `.`, the digits and `a`–`z` that byte order
is their order in those collations; every character that folds to them
sorts where they do or after them (`č` after `c`, Czech `ch` after `h`).
So a folded key, its characters each taken alone, sorts at or before
every value filed under it or after it, as long as the later keys only
add to it or leave it for one of those characters
(`urdr_collation::FoldedBound`). The index reads its entries in key
order in batches (`ValueIndex::starts_with_until`) and asks after each
batch: once the first `N` are kept and the last key read sorts after the
last of them, nothing still to come can be among them, and it stops. It
still reads the keys that leave the last one for another character (`,`,
`ą`, Cyrillic), and the values filed apart because they break the rule
(see "Values filed apart" in `docs/storage/indexes.md`). Inside the
lookup's own prefix, which every key shares, `ch` is the Czech letter,
since the values that do not read it so are filed apart. In the 1 GB
dictionary, prefix lookups went from 68 ms to 9 ms at p99; "str"
matches 117,000 lemmas. A test checks the
rule for every character, and that the characters that break it are
exactly the ones filed apart. Only this
exact shape counts: one `for` over a scan filtered by exactly the comparison the
value key came from, one `order by` on `string($x)` or `$x`, `return
$x`, and `[position() le N]` or `[position() lt N]` with an integer
literal. Anything else reads every hit as before.

### Counts and first nodes from the index

Some queries never need every node of a scan:

```xquery
count(collection("db/dict")//lemma)
exists(collection("db/dict")//lemma)
(collection("db/dict")//lemma)[1]
(collection("db/dict")//lemma)[position() le 20]
count(collection("db/dict"))
```

The engine reads everything a query needs before the query runs, so
each of these used to read every document with a `lemma` (or every
document of the collection), only to count the nodes or keep the first.
The path index lists every `lemma` already, by document, and the
catalog lists the documents. The engine now answers from those
(`crates/urdr-engine/src/counted.rs`, `available.rs`):

- **Counted scans.** A scan that is the whole argument of `fn:count`,
  `fn:exists` or `fn:empty` is counted in the index
  (`PathIndex::count_each`), without making a list of its nodes: an
  index entry says how many labels it holds. For `exists` and `empty`
  the count stops at the first node. No document is read, and the
  evaluator asks the host for the number before it would ask for the
  nodes (`IndexResults::scan_count`).
- **First nodes.** A scan that is the whole input of `[k]` or
  `[position() le n]` (`lt`, `<`, `<=` too), the whole argument of
  `fn:head`, or the first argument of `fn:subsequence($scan, s, l)` with
  integer literals, is used only through its first `n` nodes (`s + l -
  1` for `subsequence`). The engine counts the hits of each document,
  goes through the documents in path order, which is document order
  across a collection, and takes hits until it has `n`. Only those
  documents are read, usually as partial reads (decision
  `partial-reads`). With `n` or fewer hits in all, the scan is read as
  before.
- **Conditions the value index decides.** The scan may stand under the
  one predicate its value key came from ("Value lookups" above):
  `count(collection("db/dict")//entry[@type = "x"])`,
  `exists(…//lemma[. = $w])`, `(…//lemma[starts-with(., "pro")])[1]`. The
  value index finds the nodes with that value. When it decides every hit
  (`ValueHit::certain`), the hits are exactly the nodes the predicate
  keeps: their number is the count, and the first `n` of them in path
  order are the first nodes. When one hit is undecided (a value longer
  than the 200 bytes the index keeps, asked with a longer value, or a
  wrapper element, which has a marker instead of a value), every hit is
  read as before and the query filters them. The shape is decided by
  `urdr_xq_plan::exact_scan`, for host and evaluator alike:
  - the predicate is the comparison alone, not one side of an `and`, and
    no other predicate follows it;
  - `=` may compare the node itself, an attribute or a child element,
    since it is true when any of several nodes matches, which is what
    the index finds (an `entry` with two matching `lemma` children is
    one hit);
  - `eq` and `starts-with` fail for more than one compared node, which
    the index cannot see, so they count only on the node itself or on an
    attribute named in full (`@type`, not `@*`);
  - the value is an `xs:string` or `xs:untypedAtomic`. An `xs:anyURI`
    from an external variable makes the node's value a URI first, without
    the white space around it, so it is left to the query.
- **Counted collections.** A `collection()` call that is the whole
  argument of one of the three functions is listed, not read
  (`DocumentCall::counted`): the evaluator asks the host how many
  documents it has (`AvailableDocuments::collection_count`). A
  collection the query also reads elsewhere is counted the same way,
  from its listing.

The answer is the one reading would give, for these reasons:

- The path index is always on and is written in the same transaction as
  the documents, so in the query's snapshot it lists exactly the nodes
  the documents have. Inside an open transaction that includes the
  transaction's own changes.
- The count keeps only the documents the query may read from that
  source: the documents of the collection (with its sub-collections)
  that the user can read, or the one document of `doc()`.
- A source that cannot be answered (a collection that does not exist, a
  document the user may not read) gets no number. The evaluator then
  does what it did before and raises the same error.
- The value index is written in the same transaction too. A collection
  that keeps none, or a bulk import that deferred it, gets no value
  lookup, and then no count either. Stored documents carry no type
  annotations, so a node compares by its string value, which is what
  the index files.
- The host and the evaluator decide which calls only count with the same
  tests (`urdr_xq_plan::counts_its_argument`, `exact_scan`), so a scan
  the host counted is never asked for its nodes. The evaluator asks for the count before
  it leaves its streaming shortcuts in XPath 1.0 compatibility mode:
  the three functions take `item()*`, so that mode converts nothing.

Only exact shapes count, and every place a scan occurs must have one. A
step, a filter or a variable between the call and the scan
(`count(collection("db/dict")//lemma[@n])`, `let $l := … return
(count($l), $l[1])`), a condition that is more than one value
comparison (`count(…//entry[@type = "x" and @n])`,
`count(…//entry[contains(lemma, "x")])`), a function item (`count#1`),
or a position that is not among the first (`[last()]`,
`[position() ge 3]`) reads every hit as before. A scan both counted and used through its
first nodes does too. `count(collection(…)//*)` is counted in the index;
`(collection(…)//*)[1]` is not, since every document has a hit.

A query memory limit no longer refuses these queries
(`urdr:LIMT0001`), since they read nothing or little.

Stylesheets get the collection count too: `count(collection(…))` in an
XSLT transformation lists the collection instead of reading it. A
wrapper around the engine's documents has to pass `collection_count`
on, as `StrippedDocuments` in `urdr-xslt` does.

On the 100 MB dictionary (584 documents, 954,044 lemmas), with the data
in memory, median of five runs through the engine:

| Query | Before | After |
| --- | --- | --- |
| `count(collection("db/dict")//lemma)` | 2.93 s | 8.4 ms |
| `exists(collection("db/dict")//lemma)` | 2.83 s | 0.45 ms |
| `(collection("db/dict")//lemma)[1]` | 2.88 s | 8.3 ms |
| `(collection("db/dict")//lemma)[position() le 20] ! string()` | 2.87 s | 9.4 ms |
| `count(collection("db/dict")//*)` | 2.91 s | 35 ms |
| `count(collection("db/dict"))` | 1.93 s | 0.05 ms |

The first nodes cost as much as the count because the hits of every
document are counted first, to know which documents hold the first `n`
in path order (the index files its entries by document id, not by
path).

With a condition, same database, the engine before and after conditions
were counted in the value index:

| Query | Hits | Before | After |
| --- | --- | --- | --- |
| `count(collection("db/dict")//usg[. = "zř."])` | 81,044 | 2.13 s | 18 ms |
| `count(collection("db/dict")//lemma[starts-with(., "pro")])` | 1,988 | 124 ms | 13 ms |
| `(collection("db/dict")//lemma[starts-with(., "pro")])[1]` | 1,988 | 122 ms | 13 ms |
| `count(collection("db/dict")//entry[starts-with(@search, "a")])` | 52 | 25 ms | 3.2 ms |
| `count(collection("db/dict")//subEntry[@page = "1"])` | 6 | 0.77 ms | 0.08 ms |
| `exists(collection("db/dict")//entry[@search = "aae"])` | 1 | 0.28 ms | 0.08 ms |

The gain grows with the number of hits, since each hit used to bring
its document in.

### Range indexes

A declared range index (P1-14c, `Session::create_index`) knows what a value
means: for every node of a target path such as `//entry`, it keeps the
values of one or more key expressions (`@date`, `form/orth`, `(@n, @alt)`)
converted to a type and sorted. `use_range_indexes` runs after
`use_path_index`. Where a path scan of an index's target sits under
filters that compare the index's key expressions with a literal or an
external variable, it puts a `RangeScan` underneath the filters, which
reads one slice of the index:

```text
Path
  Filter
    RangeScan #1 range-index orth
      Lower included
        Literal xs:string "všemír"
      Upper included
        Literal xs:string "všemír"
      IndexScan #0 path-index //entry
    GeneralComparison =
      Path
        AxisStep child::form
        AxisStep child::orth
      Literal xs:string "všemír"
  AxisStep attribute::n
```

The filters stay, so the index only has to find every node that could
match. The scan's fallback is the path scan, which the evaluator runs when
the host has no range result.

**When an index is used (decision 56).** The maintainer chose to use an
index only when it gives exactly the answer of walking the document. In
a general comparison XPath converts an untyped node value to the type of
the other side, so an index answers only when its key type is that type:

| Key type | Compared with |
|----------|---------------|
| `xs:string`, codepoint order | a string, `xs:untypedAtomic` or `xs:anyURI` |
| `xs:double` | any number (`@n > 5` compares as `xs:double`) |
| `xs:date`, `xs:dateTime` | a value of the same type |
| `xs:boolean` | an `xs:boolean` |

So `@n > '5'` (a string comparison) never uses a number index, and
integer and decimal keys are never used: `@n > 5` matches `"1.5"`, which
no integer key holds. The rule also needs:

- `=`, `<`, `<=`, `>` or `>=` (not `!=`), in a filter or an `and` of
  filters, with the key expression written as in the definition;
- a literal, or an external variable. An undeclared variable's type is
  checked when the query runs, and a value of another type walks;
- a condition on every key field: equality on all but the last. A node
  with no value for a field is not in the index, so `//lemma[@lang = 'de']`
  cannot use an index on `(@lang, @year)`;
- one condition per field: a node with values `1` and `10` matches
  `@n > 5 and @n < 3`, though neither value lies between.

The one difference from walking: a value that cannot be converted, such
as `n="abc"` compared with a number, stops a walk with `err:FORG0001`,
but is simply not in the index. Date keys without a timezone are taken
as UTC, matching the engine's implicit timezone.

The engine reads the context document's collection's index definitions,
rewrites the plan and reads each scan's nodes, all in the snapshot in
which it reads the document.

### Full-text indexes

`use_fulltext_indexes` runs after `use_path_index` and lets a host's
full-text index answer `ft:search` (FT-03). A call is a candidate
(`fulltext_candidates`) when its nodes are a path scan from `fn:doc` or
`fn:collection` with no value key, or a union of such scans from the same
call, and its query is a literal or an external variable. The host names
the index that answers each candidate, or none, and the call becomes a
`FullTextScan` whose fallback is the call itself:

```text
FullTextScan #0 fulltext-index text //lemma | //example
  From
    Call fn:collection#1
      Literal xs:string "dictdb/dict"
  Query
    Literal xs:string "nebe"
  Limit 20
  Options
    Map/1
      ...
```

The host looks each scan up before the query runs (`fulltext_scans`) and
hands the evaluator the hits with their scores through
`IndexResults::fulltext`, best first, ties in document order. The
evaluator still reads the query and options, so an invalid query fails
as it does without the index, and applies `limit`. The scan's paths are
the host's: the path scans inside it are not listed by `index_scans`,
so their documents are not read. Without a host result the evaluator runs
the call, which searches the nodes directly.

The engine (`Resources::use_fulltext`) uses an index of the collection
the source names when the index's unit paths include every searched
path, preferring one whose units are exactly those paths; not when the
collection has a sub-collection the user may read, which has indexes of
its own. It searches the index, keeps the hits of the searched paths
and, for `doc(...)`, of that document, and reads only their documents, in
part where the query allows (decision `partial-reads`). Choosing the
index happens in one snapshot and searching it in the one the documents
are read in; an index dropped in between leaves the query to its
fallback.

**Best hits first (decision `best-hits-first`).** A query that wants the
first few hits passing a filter, such as the comparison's phrase lookup

```xquery
(ft:search(collection("dictdb/dict")//lemma | collection("dictdb/dict")//example, '"u a"')
   [some $t in text() satisfies contains($t, "u a")])[position() le 20]
```

needs only as many hits as it takes for 20 to pass, but the hits of a
phrase of common words can be thousands, and reading every hit's document
took most of the lookup's time. Think of a shop assistant asked for
twenty good apples: they fetch a crate from the top of the pile, not the
whole pile, and go back for more only if the crate held too few. The
engine (`crates/urdr-engine/src/topn.rs`, `top_searches`) recognises a
full-text scan used only as `(SCAN[P1]…[Pk])[position() le N]`, where
each filter always gives one boolean (a comparison, `and`, `some`,
`fn:contains` and the like) or only nodes (a path ending in an axis
step), and uses neither `position()` nor `last()`. Whether a hit passes
then does not depend on the hits around it, so the answer is the first
`N` passing hits in the order the index gives them. The engine hands the
evaluator only the best `max(4N, 64)` hits and reads only their
documents. The evaluator stops at the `N`-th passing hit; if it runs out
of hits first, it tells the host (`IndexResults::fulltext_ran_out`), and
the engine runs the query again with every hit. The query's result is
collected before any of it is sent, so the first run leaves no trace,
and the answer is always the one reading every hit gives. A query that
calls `ft:score`, names it (`ft:score#1`) or calls
`fn:function-lookup` reads every hit: a node's score comes from every
search of the query. On the 100 MB dictionary, the lookup for "u a"
(1,208 hits) went from about 134 ms to 34 ms.

Constructs that are not supported yet fail with `urdr:NIMP0001` (not
implemented). So far: literals, `.`, sequences, path expressions on every
axis except `namespace`, name and kind tests, predicates, `and`, `or`,
general, value and node comparisons (`is`, `<<`, `>>`), global and local
variables, FLWOR expressions (window clauses included), `if`, `some` and
`every`, arithmetic on numbers, dates, times and durations (see
[dates-and-times.md](dates-and-times.md)), unary `-` and `+`, `to`, `||`, `union`,
`intersect`, `except`, `!`, `instance of`, `treat as`, `cast as`,
`castable as`, `switch`, `typeswitch`, `try`/`catch`, function calls,
function items, maps, arrays and node constructors. The rest arrives as
P1-03 and P1-05 widen.

A union gives its nodes in document order without duplicates: both
operands are evaluated, their nodes put together, sorted and compared.
A union of steps from the context node on the attribute and child axes
without predicates (`@* | * | text()`, `@* | node()`, `a | b | c`) is
answered in one walk instead (`eval::stepped_union`): the attributes
that pass one of the attribute tests, then the children that pass one
of the child tests. That is already document order and no node comes
twice, so each axis is walked once however many steps the union has and
nothing is sorted. Stylesheets select the nodes to copy or to process
that way. A step with a predicate, a step on another axis or a longer
path in the union leaves it to the general way.

Collations (P1-34 b) apply to `=`, `eq` and the other comparisons,
`order by`, `group by`, `declare default collation` and the built-ins
that take a collation argument, including the substring functions and
`deep-equal`; see [collations.md](collations.md).

### Local variables and FLWOR

A FLWOR expression (`for`, `let`, `where`, `order by`, `group by`, `count`,
`return`) works like a small pipeline of rows, much as a SQL query does.
Each row ("tuple") is a set of variable values. `for $x in (1, 2, 3)` turns
one row into three, one per value of `$x`; `let` adds a column; `where`
drops rows; `return` turns each row into results.

Window clauses (`for tumbling window` and `for sliding window`) make one
row per window, a run of consecutive items chosen by `start` and `end`
conditions. The input sequence is collected first (counted against the
memory limit), and each condition test checks the interrupt.

Lowering gives every local variable (from FLWOR clauses, `some`/`every`,
`typeswitch` cases and `catch` clauses) a number that is unique within the
plan, so the evaluator never has to compare names, and an inner variable
with the same name simply has another number. At run time the variables
in scope are a linked list that is never changed, only extended: binding
`$x` for the next row adds one link in front of the shared rest, so making
a row costs one small allocation.

A bound sequence, of a local or a global variable, is read where it is
held; a global variable's value is computed once and shared, not copied
on each reference. `$s[$i]`, and any predicate made only of variables,
numeric literals, arithmetic, `last()` and such filters of a variable
(`$s[$i - 1]`, `$s[$t[$j]]`, `$s[last()]`, `$s[last() - 1]`), has the
same value for every item it tests, so it is evaluated once, with the
length of `$s` as the context size, and the item at that position is
taken directly. A conditional between two such values counts as one
when its condition reads nothing of the focus (variables, literals,
comparisons, `and`, `or`, `fn:exists`, `fn:empty`, `fn:not`,
`fn:boolean`, `fn:count`), and a branch may be a call of `fn:error`:
XSLT writes `current()` as `if (exists($c)) then $c else error(…)`, so
`$s[current()]` in a sort key or a loop takes its item directly too. A
predicate that fails, or that is not one number, is left to the general
way, which asks it of each item as before. `subsequence($s, ...)` slices `$s`, and `count($s)` reads
its length. Without these, a loop over the positions of a long sequence
reads it from the start each time and takes time in the square of its
length.

`fn:id` and `fn:element-with-id` look IDs up in a table the tree builds
the first time one of them is asked about it (`TreeSource::id_index`):
parsed trees never change, so the table stays right. A constructed tree
under `construction preserve` (as XSLT result trees are) keeps its own
table, built over its own `is-id` properties. Trees that keep no
table, such as stored documents, are read whole on each call.
`map:merge` with `duplicates: combine` gathers the values of each key
before joining them, so a key that many maps share costs time in
proportion to its values.

`for`, `let`, `where` and `count` pass rows on one at a time, so a FLWOR
whose result is only partly read does only part of the work. `order by`
and `group by` need every row first and collect them. `order by` is always
stable. Beside each row it keeps a short hint of the row's first key: the
first eight bytes of a string compared under the codepoint collation, or
a double or an integer of 64 bits as it is. Two rows whose hints differ
are ordered by the hints, and the keys themselves are read only where the
hints are equal or say nothing (another collation, another type of key,
keys of two kinds), so the order and the errors are those of the keys.
`group by` compares keys like `fn:deep-equal` (NaN equals NaN,
values of types that cannot be compared are different keys); after
grouping, every other variable of the FLWOR holds the values of all rows
of its group. Groups are found through a hash of their keys (strings
under the codepoint collation by their text, numbers by their value as
a double), so grouping takes time in proportion to the rows rather than
rows times groups; keys of other types, and strings under another
collation, are still compared one by one. `group by $k as T := e` binds `$k` to the atomized value
of `e`, which must match `T`, and all such bindings come before the
grouping, so `group by $y := $y, $y := $y mod 2` groups on the second
`$y` twice. A `for ... allowing empty` over an empty input checks the
declared type against the empty sequence (`XPTY0004` unless it ends in
`?` or `*`).

`try`/`catch` runs the whole guarded expression before returning anything,
so an error anywhere in it is caught. Only W3C errors and errors raised by
`fn:error` are caught: Urdr's own errors (a cancelled or timed-out query,
a limit, a feature that is not implemented yet) pass through every
`catch`, so a query cannot hide them. `$err:code`, `$err:description` and
`$err:value` are bound. `$err:module`, `$err:line-number` and
`$err:column-number` are empty unless the host says where expressions
are written (`DynamicContext::error_places`, which turns the span of the
expression that raised the error into a module URI, a line and a column);
the XSLT processor does, a query run by the engine does not yet. The
place is asked for errors of the main module only, not for those of a
library module that has a place of its own. An error that leaves a
program started at run time (a function of a module
`fn:load-xquery-module` loaded, or of an expression evaluated from a
string) becomes an error of the call that entered it, since its own span
is one of that program's text; so its place, and the line and column the
engine reports for it, are the call's. A `catch` clause that
raises an error in code the host knows no place for, as generated code
does to give an error another code, raises it at the span of the error it
caught. An error raised while evaluating a global variable's initializer
is not caught by a `try` that refers to the variable (XQuery 3.1, section
3.17): `declare variable $d := doc('missing.xml'); try { $d } catch * {...}`
raises `FODC0002`.

`fn:error` raises an error whose code may be any QName (`err:FOER0000` by
default). `DynamicError::raised` carries that code and the error object;
`DynamicError::code_name` and `prefixed_code` report it (as `Q{uri}local`
outside the `err` namespace). Hosts that read only the static `namespace`
and `code` fields see `err:FOER0000`. A code that is not an `xs:QName`
raises `XPTY0004` instead (`XPTY0117` for an `xs:untypedAtomic` code).

A string literal cast to `xs:QName` or `xs:NOTATION`
(`xs:QName('p:local')`) is resolved while lowering, with the namespaces
declared in the prolog and by enclosing direct constructors.

Some names are only known when the query runs. For these the evaluator
uses the static context of the module whose code is running, a
`StaticScope` in the plan: the module's namespaces after its prolog, its
decimal formats and its base URI. The main module's scope is on the
`Program` root; a query that declares a namespace, a decimal format or a
base URI, or whose host binds more namespaces, therefore always has one.
In a query that imports library modules, the bodies of functions, of
inline functions and the initializers of variables are each wrapped in a
`Scope` operator with their own module's scope. The scope is used for:

- an untyped value compared with an `xs:QName` in a general comparison
  (`$untyped = node-name(.)`), and a string given to `xs:QName#1` or to
  `function-lookup(xs:QName('xs:QName'), 1)`. The namespaces are those of
  the module where the call runs; ones declared on enclosing direct
  element constructors are not seen here (a cast written as `cast as`
  sees them). A host whose expressions each have namespaces of their own
  gives them for the comparison (`DynamicContext::expression_namespaces`,
  asked with the span of the comparison and the prefix, and only when an
  untyped value is cast to `xs:QName`): the XSLT processor does, so the
  prefix resolves with the namespaces of the stylesheet element the
  comparison is written on. The host is asked for expressions of the
  main module only, and what it does not know (code it generated) uses
  the module's namespaces. The same holds under the XPath 1.0 rules;
- a decimal format name computed at run time (`format-number($n, $p,
  'a:' || $f)`): its prefix resolves with the module's namespaces, and a
  name without a prefix is in no namespace;
- the decimal formats `fn:format-number` sees: each module sees only its
  own, then those of the host;
- the base URI of nodes constructed in a library, and of
  `resolve-uri#1` and `static-base-uri#0` called through a function item;
- the module an error came from: the host may give each library a place
  (`LowerOptions::places`, a `ModulePlace` with its name, base URI and
  text), which is its base URI unless it declares one. A dynamic error
  leaving a placed library's `Scope` carries the place
  (`DynamicError::module`), and its span is then in that module's text,
  so a host reports it by the place's line and column. The innermost
  `Scope` marks it, so an error in a query's function item that a
  library calls stays the query's.

In a placed library, a relative literal first argument of `fn:doc`,
`fn:doc-available`, `fn:collection`, `fn:uri-collection`,
`fn:unparsed-text` and its relatives, and `fn:json-doc` is resolved
against the library's base URI when the query is lowered, so a host that
reads the documents a plan names before it runs (as the engine does)
reads the ones the call will ask for.

A function item for a built-in function that reads the context keeps the
context where it was made (XPath 3.1, section 3.1.5.1): `fn:name#0`
keeps the focus, and `fn:function-lookup#2`, `fn:static-base-uri#0` and
`fn:resolve-uri#1` keep the module scope, so `function-lookup#2` made in a
library finds functions that see the library's base URI.

Arithmetic follows Functions and Operators 3.1 and lives in
`urdr-xq-functions` (`ops`), which the evaluator calls. Integers have no
size limit. A decimal division that does not end, such as `1 div 3`, keeps
18 more digits than its operands (`0.333333333333333333`), and its last
digit is rounded half to even (`2 div 3` is `0.666666666666666667`), so
rounding the result again to fewer digits gives the right answer. `idiv`
and `mod` divide exactly.

### Function calls (P1-05)

A static call of a built-in function, such as `count($x)` or
`$s => upper-case()`, becomes a `Call` operator. The evaluator evaluates
the arguments and hands them to `urdr-xq-functions` (`builtins::call`),
which applies the function conversion rules itself (atomization, reading
untyped text as the declared type, numeric promotion) and returns the
result. Functions read the dynamic context only through a small
`Context` trait, so they do not depend on the evaluator.

Some calls are rewritten while planning:

- `xs:integer($v)` and the other constructor functions become
  `$v cast as xs:integer?`. The list types `xs:NMTOKENS`, `xs:IDREFS`
  and `xs:ENTITIES` work the same way: a string or untyped value is split
  at whitespace and each token cast to the item type, giving a sequence
  of at least one value (`FORG0001` when there is none, `XPTY0004` for
  any other type of operand).
- An untyped value passed where an `xs:QName` or `xs:NOTATION` is
  expected fails with `XPTY0117`: it has no namespaces to resolve a
  prefix with.
- Before a built-in function runs, the evaluator applies the parts of
  the function conversion rules that depend on the declared parameter
  types (`urdr_xq_functions::types`). An untyped value, or the untyped
  value of a node, passed where a number, boolean, date or another
  non-string atomic type is expected is cast to it
  (`codepoints-to-string(<a>65</a>)` is `"A"`). Where a string is
  expected, a value of another type, such as an `xs:date` or a number,
  is `XPTY0004`; `xs:anyURI` is promoted. The catalog of those types is
  a table of names and type texts, searched by name. Searching it and
  reading the texts on every call was a sixth of the cost of calling a
  small function such as `fn:abs`, so what to do with each argument is
  worked out once for every function, the first time a built-in is
  called, and kept by the function's position in the list of built-ins
  (`BuiltinFunction::index`) and the number of arguments.
- An argument that is one value (a literal, a variable bound to one
  item, the context item, arithmetic) is given to the function directly
  ([Evaluation](#evaluation-p1-03-decision-27)), where any other
  argument is evaluated as a stream and collected. A call such as
  `abs($i)` takes about 2,900 CPU instructions where it took about
  4,100.
- Most built-in functions are answered by the function library from
  their arguments alone. The evaluator answers the others itself: those
  that need the query's state (`doc`, `format-number` with its declared
  formats, `load-xquery-module`), those that call a function they are
  given (`for-each`, `sort`), and those whose result it works on
  (`analyze-string`); `functions::answered_here` lists every one. A
  static call of a function that is not in that list goes to the
  library without a list for each argument (`functions::library_call`):
  the arguments are evaluated from left to right into a place of the
  size the call needs, converted there by the rules above, and handed
  over together. A result of no item or one is not put into a list
  either. In XPath 1.0 compatibility mode and for a language version
  before 3.1, which convert the arguments in their own ways, and for a
  call with eight arguments or more, a call goes the general way.
- Where one value is asked for (an operand of arithmetic or of a
  comparison, an argument of another call), a call of such a function is
  one, if the declared type of its result allows one item at most
  (`functions::library_single`): `abs($i) + 1` and
  `string-length(name($n))` build no stream between the two. The
  functions that read their argument as a stream (`count`, `exists`,
  `head`; `eval::may_stream` lists them) keep doing that.
- The library has the functions of the `fn` namespace in fifteen parts
  (dates, sequences, strings, numbers and so on). A part compares the
  name with each of its own and passes if it has none of that name, so
  a call of a function in a late part paid for the names of every part
  before it: some hundreds of instructions. The library now remembers
  which part answered a function called with a number of arguments, by
  the function's position in the list of built-ins and that number, and
  asks that part first the next time (`builtins::fn_namespace`). That
  is the answer of asking in order because one part at most has a
  function with a number of arguments, whatever the arguments are; a
  test of the library checks that for every function of the namespace.
  With all of this `abs($i)` takes about 1,750 instructions.
- `string-length()` and `normalize-space()` without an argument take
  `fn:string(.)`, so `(1 to 100)[string-length() = 3]` works on numbers.
- An untyped array index (`$array?(<i>2</i>)`) is cast to `xs:integer`.
- A function reference whose arity is too large to represent, such as
  `concat#340282366920938463463374607431768211456`, is `FOAR0002`.
- `position()` and `last()` read the focus and become the `Position` and
  `Last` operators. The context size is only known after the whole input
  is read, so a predicate or path step that uses `last()` collects its
  input first; every other one keeps streaming. Whether one uses `last()`
  is found once per run and operator, not each time it is given a focus.
- A function whose argument defaults to the context item, such as
  `string()` or `name()`, gets `.` as an explicit argument.

Implemented so far: `true`, `false`, `not`, `boolean`, `deep-equal`; the
sequence functions (`empty`, `exists`, `count`, `head`, `tail`, `reverse`,
`subsequence`, `remove`, `insert-before`, `index-of`, `distinct-values`,
`data`, `unordered`, `exactly-one`, `zero-or-one`, `one-or-more`) and
aggregates (`sum`, `avg`, `min`, `max`); the string functions (`string`,
`string-length`, `normalize-space`, `concat`, `string-join`, `substring`,
`contains`, `starts-with`, `ends-with`, `substring-before`,
`substring-after`, `upper-case`, `lower-case`, `translate`,
`codepoints-to-string`, `string-to-codepoints`, `compare`,
`codepoint-equal`, `matches`, `replace`, `tokenize`); the numeric
functions (`abs`, `floor`, `ceiling`, `round`, `round-half-to-even`,
`number`) and the `math` namespace; and `name`, `local-name`,
`namespace-uri`, `node-name`, `root` and `has-children`. Only the Unicode
codepoint collation is accepted (`FOCH0002` otherwise). Any other
function raises `urdr:NIMP0001`.

A string function gives its argument back where it has nothing to
change: `normalize-space` of a string that is normalized already,
`lower-case` and `upper-case` of a string in that case already,
`substring` that takes the whole string and `string-join` of one string
give the same string value, shared and not copied. Otherwise
`normalize-space` and `string-join` build their result in one pass, and
`substring` cuts its run out of the string in one step. A key such as
`lower-case(substring(normalize-space(string-join(text(), '')), 1, 1))`,
computed for each of 190,911 elements, took 1.16 µs for each and takes
0.97 µs.

`round` and `round-half-to-even` with a precision round the exact value
of an `xs:double` or `xs:float`, not its shortest decimal form: `0.15e0`
is a little less than 0.15, so `round(0.15e0, 1)` is `0.1`, and
`round-half-to-even(250.025e0, 2)` is `250.03`.

Functions on a node's place in its tree (`builtins::tree`): `innermost`
and `outermost` keep the nodes that have no descendant, or no ancestor,
in the input; `path` writes every name as `Q{uri}local`, and starts with
`Q{http://www.w3.org/2005/xpath-functions}root()` when the tree's root is
not a document node; `generate-id` is `d<tree>n<node>`, the same for the
same node for the life of its tree (for a tree with a place in the
query, `<tree>` is the numbers of the place with `p` between them, see
[where a tree was made](#where-a-tree-was-made)); `lang` reads the nearest `xml:lang`
and matches sublanguages case-insensitively (`lang('en')` is true for
`en-GB`). `contains-token` compares whitespace-separated tokens under the
collation.

`id` and `element-with-id` find the elements whose ID (an attribute the
DTD declares as `ID`, `xml:id`, or in a validated document an attribute
or element of type `xs:ID`) is one of the given names; `idref` finds the
`IDREF` and `IDREFS` attributes and elements that refer to one. Each
string given to `id` may hold several names with whitespace between
them; each string given to `idref` is one name. An ID
attribute identifies its element; an element of type `xs:ID` identifies
itself for `id` and its parent for `element-with-id`, the only case where
the two differ. `nilled` reads the node's `nilled` property, true only
for an element validation found nilled. The node must be in a tree with a document node
at its root (`FODC0001` otherwise).

`analyze-string` splits a string into `fn:match` and `fn:non-match`
elements, with `fn:group nr="N"` elements nested as the pattern's
parentheses are (`urdr_xsd_regex::Regex::parent_group`). The evaluator
validates the result against the schema of Functions and Operators 3.1,
section C.1 (the in-scope one that declares `fn:analyze-string-result`,
else W3C's built into `urdr-xq-exec`, see `fn-schemas.NOTICE`), so the
elements are of types such as `fn:match-type` and `@nr` is an
`xs:positiveInteger`. A host that is not schema-aware can turn the
built-in schemas off (`LowerOptions::no_builtin_schemas`): then
`fn:json-to-xml` with `validate: true()` raises `FOJS0004` and
`fn:analyze-string` results are untyped. Stylesheets are schema-aware and
use them. `parse-xml` and
`parse-xml-fragment` parse a string into a new document whose base URI is
the static base URI. External entities and the external DTD subset are
read, relative to that base, as the host gives resources to
`fn:unparsed-text` (`AvailableDocuments::resource_bytes`), so a query
reaches nothing this way it could not read anyway; the server gives
queries no such resources. When one cannot be read, the string is parsed
without them, as a non-validating parser may (a reference to an external
entity is then skipped).
`random-number-generator` returns the map of F&O 17.3 with SplitMix64
numbers: the same seed gives the same numbers, and without a seed the
query's current date and time is the seed, so every call in one query
agrees. Where no time is available (see `dates-and-times.md`), the seed is
fixed. It is not meant for cryptography.

Functions that read the dynamic context go through `builtins::Context`:
`default-collation`, `default-language` (`en` unless the host sets
`DynamicContext::default_language`), `static-base-uri`, `trace` (which hands its value to the host
and returns it unchanged; by default the output is dropped),
`environment-variable` and `available-environment-variables`. No
environment variable is visible to queries unless the host chooses to
expose one, so a query cannot read the server's settings or secrets.

`fn:format-number` lives in `urdr-xq-functions`
(`builtins::format_number`) and runs through the evaluator, which knows
the decimal formats: those the module declares (`declare decimal-format`),
then those the host supplies in `DynamicContext::decimal_formats`. A
literal format name with a prefix (`'p:f'`) is resolved while lowering,
a computed one when the call runs.
Integers and decimals are formatted from their exact digits; doubles and
floats are scaled for `%` and `‰` in their own type.

`fn:parse-json` lives in `urdr-xq-functions` (`builtins::parse_json`),
with a strict RFC 7159 parser: `liberal` accepts nothing more, and
nesting deeper than 1000 levels is rejected (`FOJS0001`). Numbers become
`xs:double`. A character XML cannot hold (`\u0000`, a lone surrogate)
becomes U+FFFD, or what the `fallback` option returns for its escape; the
evaluator handles calls with a `fallback`, because it calls the function
item. Option values are atomized, so `<d>use-last</d>` is accepted.

`fn:json-to-xml` and `fn:xml-to-json` live in `urdr-xq-functions`
(`builtins::json_to_xml`, `builtins::xml_to_json`) and use the same
parser. `json-to-xml` builds a document in the
`http://www.w3.org/2005/xpath-functions` namespace, keeping numbers as
written, whose base URI is the static base URI of the call. With
`validate: true()` the evaluator validates the document against the
schema for the XML representation of JSON (Functions and Operators 3.1,
section C.2), so its nodes get the schema's types: the in-scope schema
that declares `fn:map` when the query imports one (`import schema
"http://www.w3.org/2005/xpath-functions"`), so that `schema-element(fn:map)`
names the same declaration, and otherwise W3C's schema built into
`urdr-xq-exec` (`src/schema-for-json.xsd`, under the W3C Software
Notice and License, see `fn-schemas.NOTICE`). Duplicate keys are
then rejected (`FOJS0003`) unless `duplicates` says otherwise, and
`duplicates: 'retain'` with it is `FOJS0005`. The library function
alone (`builtins::json_to_xml` with `can_validate` false) still raises
`FOJS0004`. `xml-to-json` checks the representation (`FOJS0006`) and
the escapes of `escaped` strings and keys (`FOJS0007`); with
`indent: true()` it starts each member on a new line, indented by two
spaces.

`lower_in` lowers a module whose static context declares namespaces
beyond the prolog (a host's or a test environment's): lowering needs them
for `xs:QName('p:n')`, computed constructor names and decimal-format
names. A cast to `xs:QName` of a value only known at run time
(`xs:QName("fn:" || $p)`) carries the statically known namespaces in the
plan, so its prefix resolves when it runs.

### Declared functions and function items

Functions declared in the prolog (`declare function local:f(...)`) are
numbered when the query is planned; the plan's root is then a `Program`
operator that holds them, and a call becomes `UserCall` with the
function's number, so functions may call each other in any order and
recursively. Inline functions (`function($x) { $x + $n }`) become function
items that keep the local variables in scope where they are written, and
named references (`count#1`, `local:f#2`) give function items too.
A reference to a constructor function (`xs:int#1`) casts its argument
like `xs:int($v)`. A reference to a function that reads the focus
(`name#0`, `position#0`, `last#0`, `lang#1`) keeps the focus where the
reference, or the `function-lookup` call, is evaluated; with no focus
there, calling it raises `XPDY0002`.
`$f(...)` calls a function item, a map (`$m('key')`) or an array
(`$a(2)`).

A call converts each argument to its parameter's declared type (function
conversion rules: atomization, untyped values cast to the expected type,
integers and decimals promoted to `xs:double`, URIs to strings) and
checks the result against the declared return type (`XPTY0004`).
When the parameter's type has no atomic, union or function item type
(`element()*`, `item()+`, or no type at all), the rules pass the value
as it is, so a variable given as the argument hands the function the
variable's own sequence instead of a copy: calling a function with a
long list in a loop does not copy the list each time, and a filter over
the parameter sees the same sequence on every call (see the lookup
tables under [Evaluation](#evaluation-p1-03-decision-27)).

Each nested call uses stack on the evaluating thread, and a stack that
overflows aborts the whole process. So calls may nest only so deep, and
deeper recursion stops the query with `urdr:LIMT0002`, which
`try`/`catch` does not catch. How deep is decided in one of two ways.

A thread that knows its stack says so once, where it starts:
`urdr_xq_exec::set_thread_stack(bytes)`. On such a thread the evaluator
measures. At each call it takes the address of a local variable and
compares it with the highest such address it has seen on the thread,
which is where the stack begins; the difference is the stack in use.
The call is refused when that is more than the stack less a reserve
(`stack::RESERVE`: 2 MiB in a release build, 4 MiB in a debug build,
and half of a stack that has less than twice that). The reserve is for
what one function body puts on the stack before it calls again: a body
nested as deeply as the parser accepts takes up to 1.7 MiB in a release
build. A query so nests its calls as deeply as the stack allows: on a
16 MiB stack, in a release build, about 4,200 levels of a function that
adds one to its own result, about 5,500 of one that builds an element
around its own call and about 700 of one that calls itself inside a map
and an array, where the count allows 200 of each. And a function whose
levels are large stops in time, which a count cannot promise: one level
takes from 2.5 to 22 KB in a release build and from 14 to 150 KB in a
debug build, by what the function does between being called and calling
again, so 200 levels are anything from 0.5 to 4.4 MiB (3 to 30 MiB in a
debug build). A body that runs from its prepared steps
([prepared function bodies](#prepared-function-bodies)) takes less stack
for a level than the same body did before: the first of these functions
nested about 1,800 levels deep and the second about 2,400.
The test `prepared_bodies_nest_as_deeply_as_the_old_way` keeps it so.

The statement is the thread's, not the run's or its `DynamicContext`: a
context is a value that may be used on any thread, and a context that
claimed 16 MiB on a thread with 2 would take the protection away. It is
made where the thread is given its stack, so the two cannot drift
apart. It also means that a run that starts inside another, as a
stylesheet under `fn:transform` does, is measured from the same place
and has what is left of the stack, not all of it again. In a debug build
one body can take more than the reserve (12 MiB for 395 nested
quantified expressions), so there the measure protects against
recursion but not against a deeply nested body inside a recursion.

The server's threads say what they have: `urdr_server::runtime` builds
the runtime whose threads run the queries, gives each
`QUERY_THREAD_STACK` (16 MiB) and has each say so as it starts. So do
`urdr-xslt-run` and `urdr-evalbench`, whose threads have the same stack.
A program that embeds the engine says it with
`urdr_engine::set_thread_stack`, the same function, on the threads it
calls `Session::execute` from. The engine's own threads that evaluate
the key expressions of range indexes, a database's thread and the helper
threads of an index build, have 16 MiB and say so too
([indexes](../storage/indexes.md)). A thread that says it a second time
replaces the size; where its stack begins stays the highest place the
thread was seen.

On a thread that has said nothing, calls are counted:
`DynamicContext::max_call_depth` levels, 200 by default. The count needs
a thread with room for it (the numbers above; the 2 MiB of a thread
that Rust or Tokio starts by default is not enough for 200 levels in a
release build). A host that sets `max_call_depth` gets its count on
either kind of thread: the QT3 runner, whose thread has a 1 GB stack,
allows 20,000 levels.
`crates/urdr-xq-exec/tests/nested_call_limit.rs` runs twenty-one kinds of
recursion without end on threads whose stack is exactly what they say.

The built-ins that take functions (`for-each`, `filter`, `fold-left`,
`fold-right`, `for-each-pair`, `sort`, `apply`, `function-lookup`,
`function-name`, `function-arity`) are evaluated by the evaluator itself,
since they call back into it. The result of a `filter` predicate is
converted to `xs:boolean`, so an untyped value such as `<a>1</a>` counts.

`instance of function(T1, T2) as R` compares signatures (XPath 3.1,
section 2.5.6.2): the function must have that arity, each of its
parameters must accept `T1` and `T2` (parameter types are compared the
other way round), and its result type must fit within `R`. A declared or
inline function has its declared types, `item()*` where none is given; a
built-in function has the types *Functions and Operators 3.1* writes for
it (`urdr_xq_functions::types`, generated from the specification's
function catalog), so `floor#1 instance of function(xs:numeric) as
xs:numeric` is false because `floor` may return the empty sequence. A
partial application has the types of the parameters left open. A map
matches `function(K) as R` when `K` is atomic and every value, and the
empty sequence for a missing key, matches `R`; an array when `K` is
`xs:integer` and every member matches `R`.

Passing a function item where a function type is declared (a parameter
`$f as function(xs:double) as xs:double`, or a declared return type)
checks only its arity; when its own signature does not already fit, it is
wrapped so that each call converts the arguments and the result to the
declared types (function coercion, XPath 3.1, section 3.1.5.3). Maps and
arrays are passed unchanged.

A call with placeholders (`substring(?, 2)`, `$f(?, 10)`,
`$x => f(?)`) is a partial application (`PartialApply`): its arguments are
evaluated at once and give a new function item whose parameters are the
placeholders, in order. Calling it fills them in and calls the original
function, map or array.

### Prepared function bodies

The evaluator as described so far decides at every operator, on every
visit, how to run it: it looks at the kind of the operator, asks whether
it is one of the single values, and finds a local variable by its number
in a chain of bindings, with one allocation for each binding. For the
body of a declared function that is now decided once. Function bodies
are what runs most in a transformation, since a template is a function.

The first time a function is called its body is prepared
(`urdr_xq_exec::steps`). Each operator becomes a step that knows its
operands and what was decided about it, and every local variable of the
body, the parameters first, gets a numbered place. A call has a frame
with one slot for each place, and a variable is read from its slot. The
frames of nested calls are one list that grows and shrinks, and the
focus and the static context are changed where they are and put back, so
neither a call nor a turn of a loop copies a context. The list begins as
the arguments of the first call, a call from code that does not run from
steps. When it has to grow for the first time it takes the block of a
list that an earlier call has grown and left behind, so that it is not
moved to a larger block again and again as the calls nest; a query keeps
up to sixteen such lists of up to 4,096 slots (2.6 MB at the very most),
empty, for as long as it runs (`prepared::Spare`). The prepared body
is kept with the function in the plan (`urdr_xq_plan::Kept`, a slot the
plan does not look into), so every run of a plan shares it, also a plan
from the plan cache. A copy of a function, which a rewrite of the plan
makes before it changes the body, starts without one.

A sequence is not a stream that is pulled here. A step hands its items,
one at a time, to whoever takes them (`Run::push`), and the taker says
after each item whether it wants more. `exists(local:f())`, a predicate
and a general comparison so still stop the body at the item that
decides, and nothing is computed that the streams would not compute.
The taker is called in the focus and the static context of the
expression whose items it takes, not in those of the step that makes
them. Since items are handed on while the expression that makes them is
still running, no two variables of a body share a place, also when one
is out of scope where the other is bound
(`for $a in (for $b in 1 to 3 return $b) return $a` binds `$a` while
`$b` is still read).

A body called in the content of a node constructor is built straight
into the open node (`urdr_xq_exec::building`), as `Builder::walk` builds
operators ([node constructors](#node-constructors)): sequences,
conditionals, `let` and `for` clauses, a simple map, the code of a
library module and calls of declared functions are gone through, and an
element, attribute or text constructor found there writes into the tree
that is being built. `urdr:attributes-first` of one argument, which XSLT
puts around the content of the elements it makes, is gone through under
its rules too. So are the case of a `typeswitch` that is taken and an
expression under a default collation of its own. A document constructor
found there gives its children to the open node without a tree of its
own in between, when the namespaces of a copy are kept and inherited
(the defaults). A `try` is not gone through: its body is built as a
value of its own first, so that nothing of a body that fails is left in
the open node.

`base transform with {}` found there, with no update and under
`copy-namespaces preserve`, copies each node of `base` into the open
node once. Its value is a copy of each node as a tree of its own, and
the content of a constructor copies its nodes, so a node used to be
copied twice. `xsl:copy-of` is written that way. The one copy is made
under the construction mode the two copies would leave together
(`Builder::copied_twice`): a copy under `preserve` keeps what the node
has, so with one such copy the mode of the other decides, and two copies
that both lose the types keep the ID properties only if both keep them.
The first copy follows the construction mode only for XSLT; in XQuery
the copy of a copy clause is untyped. Every item of `base` must be a
node (`XUTY0013`) before the first one is added, as before. An attribute
that `urdr:attributes-first` holds back is added later, under the mode
of the constructor, so where the two modes differ it is still copied
apart first.

These operators have steps: literals, local variables, global and
external variables, the context item, axis steps with their predicates,
paths, filters, the comma, conditionals, `and`, `or`, `fn:not`, `fn:boolean`,
`fn:exists`, `fn:empty` and `fn:count` of a local variable, FLWOR
expressions of `let`, `for` and `where` clauses, arithmetic, general and
value comparisons, `instance of`, a call of a built-in function that the
library answers from its arguments, a call of a declared function, the
simple map, the code of a library module, element, attribute and text
constructors whose name is written in the query, `try` with its `catch`
clauses, `typeswitch`, `some` and `every`, map constructors, document
constructors and an expression under a default collation of its own
(the code of a module whose default collation is not the query's, and
the `urdr:default-collation` pragma). Every other
operator is kept as it is (`StepKind::Old`) with the list of the
variables it reads, and runs as described above, with those variables
bound for it from their places. A body is so prepared whatever it holds,
and operators get steps one kind at a time. A body whose outermost
operator has no step is not run from steps.

An axis step walks its axis and hands each node that passes the node
test on, and every node visited is a chance to stop the query. The
commonest axes (`self`, `parent`, `attribute`, `child`, `ancestor`,
`ancestor-or-self`) are walked in the tree directly, without an iterator
made for the walk (`axis::each`). A step on a reverse axis is read whole
before its first node is handed on, since its nodes are numbered from
the nearest and given in document order. A path runs its step with each
node of its input as the focus and puts what the step gave in document
order without duplicates, unless it comes so
([Evaluation](#evaluation-p1-03-decision-27)); a step that gave one
item, as most paths in a template do, needs no list and no sorting.

A predicate is told apart when the body is prepared, in the order
`eval::filter` asks each time it starts (`steps::Test`): `[k]` with an
integer literal, which asks for nothing after the item at that position;
`[position() le n]`, which asks for nothing after the first `n`; a
predicate that is never a number, which is asked for its truth alone;
and any other, of which one number is compared with the position. A
predicate that reads the context size (`last()`) has the items it is
asked of collected first, counted against the memory limit at its place.
The predicates of one step, and those of a filter of a filter, are one
list, and each begins when the old way begins it. `$v[k]` of a local
variable takes the item from the variable where it is.

Three shapes keep the old way, because something else may answer them
first: a path whose step has a predicate `=` and a filter by such a
predicate, which a table of the values compared may answer the second
time it runs over the same input (`urdr_xq_exec::keyed`, described under
[Evaluation](#evaluation-p1-03-decision-27)), and a filter of a variable
by a position that is computed once (`$s[$i]`, `$s[last()]`).

A `try` runs its whole body before it hands any item on, and a run goes
on after an error that a clause caught. Every step so puts back what it
changed (the focus, the static context, the collation, the frames of
the calls it made) when it fails as when it ends. The variables of a
`catch` clause have places like any other. An error no clause may catch
(the memory limit, the time limit, a cancellation) leaves the `try` as
it is.

The body of the query itself runs from steps too, where the host runs
the query to its end: `evaluate_to_sequence`, `evaluate_updating` and
`evaluate_kept` collect what the outermost step of the body hands on
(`eval::run_collected`), each item counted against the memory limit at
the place of the plan, as the items of the stream were. The body has a
frame like the frame of a call, with a place for each of its variables
and no parameters. Its steps are made for the run (`prepared::main`) and
not kept with the plan: the server copies a plan it has kept and
rewrites the copy for the indexes of the moment before it runs it, so
steps kept in the plan would not be found again. Making them is one walk
over the body, about 1,900 instructions for a small query. A body whose
outermost operator has no step runs as before, and is not copied to
find that out. A host that asks for one item at a time (`evaluate`) or
for a document built of the result (`evaluate_to_document`, which XSLT
uses) runs the body the old way; the functions it calls run from their
steps as they did.

Bodies run from steps only under the rules of version 3.1 without XPath
1.0 compatibility mode: the steps do not have the argument and operand
rules of the older versions. `DynamicContext::old_evaluation` runs every
body the old way, which is there for as long as both ways are, so that
one can be checked against the other.

The answers, the order in which the parts are computed, the errors and
where they are placed (an error that leaves the code of a module is
still marked with the module), what counts against the memory limit,
where a query can be cancelled and the count of nested calls are those
of the old way. `crates/urdr-xq-exec/tests/prepared_steps.rs` puts each
expression into each place that asks for a value in another way (a
function body, an argument, an operand, a condition, a `let`, a loop,
the content of an element, an attribute value, the code of a module) and
compares the whole answer, or the whole error, with what
`old_evaluation` gives. Each expression is also put into a third of the
places as the body of the query, the expressions taking turns so that
every place has every kind.

An error that stops the query (the memory limit, the time limit, a
cancellation) names the expression where it was found. The old way
named an expression around it in some shapes: where the value of a call
or of a `try` was collected, the stop was found a second time when the
collecting began, and that second error, at the place of the collecting
expression, was the one raised. The steps count before they run, so
they named the first place from the start, and the two ways differed
there without a test that saw it. Now a collecting expression of the
old way raises the error its stream begins with (`eval::reservation`),
both ways name the same place, and the test of the memory limit
compares the places.

When this came in (26 Nov 2026), a template of a stylesheet cost 29%
fewer instructions, a call from one function's body to another 32% fewer
and a call from the body of the query 5% fewer; the TEI transformation
cost 7.2% fewer and asked the allocator 42 million times instead of 54.
The cases and the numbers are in
[benchmarks](../testing/benchmarks.md#evaluator-work-per-item).

### Maps and arrays

`map { k: v }`, `[a, b]` and `array { e }` build maps and arrays; a map
constructor with the same key twice raises `XQDY0137`. Lookups (`$m?key`,
`$a?2`, `?*`, and the unary `?key` on the context item) work on any
sequence of maps and arrays, and `$m(key)` / `$a(2)` call them as
functions; a position outside an array is `FOAY0001`. The `map:` and
`array:` functions are implemented; the higher-order ones (`map:for-each`,
`array:for-each`, `array:filter`, `array:fold-left`, `array:fold-right`,
`array:for-each-pair`, `array:sort`) run in the evaluator, the others in
`urdr-xq-functions`. `map(K, V)` and `array(T)` type tests check every
key, value and member.

Maps keep insertion order. A map of up to 32 entries is a hash table,
copied when a shared map changes. A larger one is a persistent hash
array mapped trie (`rpds`), so `map:put` and `map:remove` on a map that
is still in use copy only the trie nodes on the key's path, and building
a large map with `map:put` in a fold takes time proportional to its size
times the trie's depth, not to the square of its size.

### Node constructors

Direct (`<a x="{1}">{$e}</a>`, `<!--c-->`, `<?p d?>`) and computed
(`element`, `attribute`, `document`, `text`, `comment`,
`processing-instruction`, `namespace`) constructors lower to one
operator per node kind. Each constructed node is the root of a new
in-memory tree (`TreeBuilder::fragment` in `urdr-xml-parse`), so it has
its own identity. Nested direct constructors and literal text are built
straight into the parent's tree. So is a node whose constructor an
enclosed expression reaches through a sequence, an `if`, a FLWOR
expression, a simple map (`!`) or a pragma, as each `a` in
`<r>{ for $x in $in return <a>{$x}</a> }</r>`: it is not built as a tree
of its own and copied, but it is the node that copy would be, with the
same namespaces, and the errors are the same (`Builder::walk` in
`construct.rs`; `crates/urdr-xq-exec/tests/built_in_place.rs` asks each
case both ways). This holds under `copy-namespaces preserve, inherit`,
the default, and where the construction mode does not change on the
way.

A call of a declared function on that way is gone through as well: the
arguments are computed and converted, the call counts against the
nesting limit, and the function's body is built into the open node as
if it were written there, with the function's own variables and without
the caller's context item (`Builder::call`;
`crates/urdr-xq-exec/tests/calls_built_in_place.rs`). So each `a` that
`local:row` makes in `<r>{ for $x in $in return local:row($x) }</r>` is
built once, in `r`. This is for a function that declares no result type,
keeps no results and makes no updates: a declared result type is checked
against the whole result, which then has to exist first. A dynamic call
is gone through in the same way where its function item is a named
reference to such a function (`local:row#1`, as in the tables of
template rules the XSLT compiler writes); a partial application, an
inline function or any other item is called as anywhere else. One thing can
be seen from outside. Items are added as the body gives them, so where a
body gives an item that cannot be added (an attribute after an element,
say) and raises an error of its own later, the error reported is the
first of the two and no longer the second. XQuery leaves the choice open
(section 2.3.4).

Otherwise, and for the nodes of every other expression (a variable, a
path, a call of any other function), the nodes are copied, a document
node giving its children. A document constructor the walk reaches is not
built either: a document node in content gives its children, so its
content is built as children of the open node, which meanwhile takes
what a document node takes (an attribute or namespace node there is
`XPTY0004`).

The walk also goes through `urdr:attributes-first`, which XSLT puts
around the content of the elements it makes. The function is then not
called with the whole content: the constructor holds the leading
attribute and namespace nodes back until another item comes or the
content ends, drops the attributes a later one replaces, and raises
`XTDE0410` for an attribute after that (`Lead` in `construct.rs`). The
element is the same as when the function is given the content. What can
differ is which error is reported when the content has two: the items
are no longer all computed before the first is added, so an error of an
earlier item (a map in the content, `XQTY0105`) comes before `XTDE0410`
for a later attribute, and `XTDE0410` before an error raised while
computing an item after that attribute. A document constructor still
calls the function.

Content follows XQuery 3.1, section 3.9.1.3: atomic values in one
enclosed expression are joined with spaces, arrays are flattened,
adjacent text merges and empty text disappears. An attribute after other
content is `XQTY0024`, a duplicate attribute `XQDY0025`, and a map or
function item `XQTY0105`. Whitespace-only literal text between tags and
enclosed expressions is dropped unless `declare boundary-space preserve`
is in effect; character references and CDATA always count as content.

Computed names may be `xs:QName` values or strings, resolved against the
namespaces declared in the prolog and by enclosing direct constructors
(`XQDY0074` if that fails). A string may also be an EQName,
`Q{urn:x}local`, which names the namespace directly; whitespace in the
URI is collapsed as it is in a literal EQName. Namespace fixup declares the prefixes that an
element's name and attributes use, inventing `ns0`, `ns1`, … for an
attribute in a namespace without a usable prefix. Copied elements keep
their in-scope namespaces, or only those their names use under `declare
copy-namespaces no-preserve`. Under `no-inherit` a copied element does
not inherit its new parent's namespaces: the copy undeclares them (the
tree keeps an empty URI for the prefix, which XML 1.0 output leaves out).
Elements below the copied element keep exactly their own in-scope
namespaces and, under `inherit`, the new parent's: a binding their copied
ancestor has and they lack is undeclared in the copy too (XQuery 3.1,
section 3.9.1.3). The pragma `urdr:copy-namespaces` sets the mode for the
constructors, `copy … modify` and `transform with` expressions in its
body, as the prolog declaration does for the whole module:
`(# urdr:copy-namespaces no-preserve, inherit #) { $doc transform with {} }`
(`XQST0013` for contents that are not a mode). XSLT uses it for
`copy-namespaces="no"` and `inherit-namespaces="no"`. In the same way the
pragma `urdr:construction` (`strip` or `preserve`) sets the construction
mode for the constructors in its body, as `declare construction` does for
the module; XSLT uses it for `validation="preserve"` and for temporary
trees, which keep the types of their nodes. The pragma
`urdr:copy-base-uri` makes a shallow copy: its body is a sequence of two
expressions, the node copied and a computed element or document
constructor, and its value is what the constructor makes:
`(# urdr:copy-base-uri #) { ($n, element { node-name($n) } { $content }) }`.
Made as the root of a new tree, that node has the base URI of the node
copied instead of the static base URI, and a document also has the
unparsed entities of the document copied; an element given an `xml:base`
attribute of its own resolves it against the static base URI as usual,
and a node built into a parent has the parent's base URI. Any other body
is `XQST0013`. XSLT uses it for `xsl:copy` (XSLT 3.0, section 11.9.1). A
deep copy (`copy … modify`, `transform with`, `validate`) of a document
or element keeps the base URI of the original in the same way. The pragma `urdr:namespaces`
adds namespace bindings, written `prefix=uri` and separated by
whitespace (`=uri` for the default), to the statically known namespaces
of its body: `(# urdr:namespaces n=urn:n #) { $s cast as my:notation }`
(`XQST0013` for other contents). XSLT uses it for casts to schema types
derived from `xs:QName` or `xs:NOTATION`, which resolve prefixes with the
namespaces of the stylesheet element.

An element's in-scope namespaces are those declared by its own and its
enclosing direct constructors' namespace declaration attributes, plus
namespace fixup for its own names. An element built in an enclosed
expression (`<a xmlns:p="u">{element b {}}</a>`) therefore has `p` in
scope too, while a binding fixup made for the parent's names (`<e
a:x="1"><n/></e>`) is not inherited by a nested element; a namespace
node in the nested element may bind that prefix again. A namespace
node that binds the prefix fixup chose for the element's name renames
the element to an `ns0`-style prefix; one that conflicts with a declared
prefix, or puts a default namespace on an element in no namespace,
raises `XQDY0102`. An attribute in a namespace constructed on its own
gets a prefix too, and `xml:id` values are whitespace-collapsed. Building
counts against the query's memory limit and checks the interrupt.

The construction mode (XQuery 3.1, sections 3.9.1.3 and 4.6) decides the
types of constructed trees. Under `preserve`, the default, a constructed
element is `xs:anyType` and a copied element or attribute keeps its type
annotation, typed value and `nilled`, `is-id` and `is-idrefs` properties,
so `<e>{$typed/n}</e>/n` is still an `xs:integer` element. Copying a node
whose typed value holds a QName or NOTATION raises `XQTY0086` when the
copy cannot keep the namespaces it needs: under `copy-namespaces
no-preserve`, or for an attribute copied on its own. The copies of XQuery
Update's `copy $v := ...` follow the same rule. Under `declare
construction strip` every constructed and copied node is untyped
(`xs:untyped`, `xs:untypedAtomic`). Stylesheets compile with `strip`,
since XSLT result trees are untyped unless a `validation` attribute says
otherwise; there a copy keeps `is-id` and `is-idrefs`, as XSLT requires
(`LowerOptions::strip_keeps_ids`), while XQuery keeps them only for
`xml:id`.

Under `preserve` a constructed tree keeps two tables beside its nodes:
the elements made by constructors and what each typed copy keeps. They
are keyed by node keys, which the tree builder numbers in order and no
query chooses, so they hash a key with two multiplications and not with
the keyed hash a table has by default, which cost several hundred
instructions for each element. A query does choose which of the numbers
are elements, so the hash starts from a seed drawn once when the process
starts: which keys share a slot of a table cannot be worked out from the
query. It is not a hash for keys a query chooses freely; the tables of
maps, `distinct-values` and grouping keep theirs.

Copying a subtree asks the source tree as little as it can
(`Builder::copy`). Collecting the in-scope namespaces of an element
walks up the source tree and makes a list, so an element is only asked
for them where they may differ from its parent's. Under `copy-namespaces
preserve`, an element below the copied one that declares no namespace of
its own (`TreeSource::declares_namespaces`) is opened with no declaration
at all: it has the namespaces of its parent, and the copy of its parent
has them, bound as in the source, with none besides that the element
would have to undeclare. The copied element itself, the elements of a
copied document node, an element with declarations and every element
under `no-preserve` are asked as before, and so is every element of a
tree that cannot say whether an element declares namespaces (a stored
document).
The value of a text node, an attribute, a comment or a processing
instruction is read where the tree keeps it
(`TreeSource::string_value_ref`) instead of being made into a string
first. Under `construction preserve` the typed value of a copied node is
read only once the node is known to be typed: for an untyped element it
is the text of everything below it, which was put together for every
element of a copied subtree and thrown away. On the bench a node copied
by the identity stylesheet costs about 700 instructions where it cost
about 1,050.

A host that wants the whole result of a query as one tree can have it
built that way: `evaluate_to_document` gives the document node that
`document { $value }` makes of the result of `evaluate_to_sequence`,
under `construction preserve` and `copy-namespaces preserve, inherit`,
with a base URI the host names. The body of the query is then the
content of that document node, so the walk above starts at the top: the
nodes the query constructs for its result are built in the document, and
only nodes that come from elsewhere (a variable, a path) are copied.
Each node keeps the types its own constructor gives it, whatever the
construction mode of the code that made it, as its copy would. A map or
function item in the result is `SENR0001`, the error serialization has
for a result that cannot become a tree, and an attribute or namespace
node is `XPTY0004`; such an item is found when it comes, before the
items after it are computed, so of two errors the first is reported
(`crates/urdr-xq-exec/tests/result_document.rs` asks each case both
ways). XSLT builds its principal result tree with it.

One more host option changes what an element constructor gives.
`LowerOptions::rising_maps` names a key, and a map that has that key,
found among the items of an element's content, is then not part of the
content: the constructor gives the element, and after it those maps in
the order they came. Through nested constructors a map so reaches the
top of the result. XSLT marks its `xsl:result-document` instructions
this way, and takes the maps out of the result when the transformation
ends. The rule is narrow on purpose. Only an item of the content rises:
the member of an array does not, any other map or a function item is
`XQTY0105` as always, and a map that would pass a document node on its
way up is content of that document, which is the same error. Atomic
values on both sides of a rising map are joined as neighbours, with one
space. Inside one constructor's walk the maps are kept by the builder
and given after the outermost element; nodes built apart give them as
items, which the next constructor passes on in the same way, so the
order is the same wherever the walk stops
(`crates/urdr-xq-exec/tests/rising_maps.rs` asks each case against the
expression an XSLT host wrote around its elements before). Without the
option, which is every XQuery, the constructor gives one node and no
list is made.

### String constructors

A string constructor (``` ``[Hello `{$name}`!]`` ```, XQuery 3.1 section
3.10) lowers to `string-join((...), "")` over its literal parts and its
interpolations. Each interpolation is joined with single spaces first, so
`` `{1 to 3}` `` gives `1 2 3`, and an empty interpolation gives nothing.

### Kind tests with types, and xs:numeric

`element(a, xs:integer)`, `attribute(*, xs:date)` and
`element(a, xs:anyType?)` match a node whose type annotation is the named
type or derives from it; `?` also accepts a nilled element. Without schema
validation every element is `xs:untyped` and every attribute
`xs:untypedAtomic`, so a test for a narrower type matches only nodes from
a validated document. `document-node(element(a))` matches a document whose
only element child matches the inner test; comments and processing
instructions may sit beside it, text may not. The type may be a built-in
XSD type or one of the in-scope schema definitions (below); a union type
without facets also matches nodes of its member types (`derives-from`,
XPath 3.1 section 2.5.6.1).

### Schema types (SA-06, first part)

The types and declarations of the in-scope schema definitions (the
host's `StaticContext::schema` and what `import schema` brings in) reach
the plan through `LowerOptions::schemas`, as references into the
`urdr_xml_validate::xsd::Schema` that defines them. Think of a library
catalogue card that points at the book on its shelf rather than copying it.

- **Casts and constructor functions.** `e cast as t:small`,
  `castable as` and `t:small(e)` (also `t:small#1`) check the value
  against the type with the schema's own rules: a string or untyped
  value is validated as the type's lexical form (whitespace, patterns,
  facets), any other value is first cast to the type's built-in base and
  its canonical form validated. A value that breaks a facet is
  `FORG0001`, a cast with no rule from the value's type is `XPTY0004`. A
  list type gives one value per item; a union tries its members in order
  and the value keeps the member type that accepted it. A value that
  already is of one of a union's member types is returned unchanged,
  provided it meets the union's own facets (Functions and Operators 3.1,
  section 19.3.5). An `xs:QName` keeps its own namespace when cast: its
  prefix resolves to the namespace it carries, not to what the query
  binds that prefix to. Values carry
  their schema type, so `('3' cast as t:small) instance of t:small` holds
  while `3 instance of t:small` does not.
- **Constructor functions as function items.** `t:small#1` and
  `fn:function-lookup(xs:QName('t:small'), 1)` give the constructor
  function of a schema simple type, named after the type. Its signature
  is `function(xs:anyAtomicType?) as t:small?`; for a list type the
  result is the item type with `*` (`t:small*` for a list of `t:small`),
  and for a union with a list member `xs:anyAtomicType*`. A prefix in a
  string argument resolves with the namespaces of the module that calls
  the function item, as for `xs:QName#1`. `fn:function-lookup` finds the
  types of the in-scope schema definitions of the module that calls it.
- **Sequence types.** An atomic schema type, or a union of atomic types,
  matches a value whose type is it or derives from it (for a union, from
  one of its members). One sequence type is a subtype of another, as in
  function types, when every value of the first is one of the second: a
  union is a subtype of a type that admits each of its atomic members,
  and every element test is a subtype of `element(*, xs:anyType?)`
  (`element(N)` allows nilled elements, so it is no subtype of
  `element(N, xs:anyType)`). `element(N, T1)` is a subtype of
  `element(N, T2)` when `T1` derives from `T2` in the schema, and the same
  for attributes. `element(N, T)` and `attribute(N, T)` match by the
  node's type annotation. `schema-element(N)` matches an element named
  `N` or an actual member of `N`'s substitution group (one validly
  substitutable for `N`, so not abstract or blocked; W3C bug 10207) whose type is that
  declaration's type or derives from it (a member type of a union without
  facets counts, as `derives-from` in XPath 3.1, section 2.5.6.1, says),
  nilled only when the
  declaration is nillable; `schema-attribute(N)` likewise for an
  attribute. Types are compared by identity, and named types also by name
  along the base types, so a node validated against another copy of the
  same schema still matches.
- **`import schema`** binds its prefix, and `default element namespace`
  sets the default element namespace, as the analyzer resolved them.

- **Function conversion.** Where a parameter or result is declared with
  an atomic schema type, an untyped value is cast to it (`XPTY0117` for a
  namespace-sensitive type: one derived from `xs:QName` or `xs:NOTATION`,
  or a list or union with such an item or member type).

Only validated nodes carry schema types: a constructed or unvalidated
element is `xs:untyped` and matches none of these tests.

### The validate expression (SA-06)

`validate { e }`, `validate strict { e }`, `validate lax { e }` and
`validate type T { e }` copy the document or element `e` (without its
parent, so the result is a new node) and validate the copy with
`urdr_xml_validate::xsd::validate_with` against the in-scope schema that
declares its (document) element. When none does, the schemas the host
has loaded (`DynamicContext::validation_schemas`) are searched next, so
a query can validate against them without `import schema`; their types
also resolve `xsi:type` attributes, but a type the query names, as in
`validate type T`, must still be in scope (decision
`validate-host-schemas`). Like a customs desk that stamps a copy
of your papers and hands the copy back, the original stays as it was.
The validated nodes carry their types, typed values, `nilled` and ID
properties, so atomizing them gives typed values. Errors:

- `XQTY0030`: `e` is not exactly one document or element node.
- `XQDY0061`: a document without exactly one element child, or with text.
- `XQDY0084`: strict mode and no top-level declaration of the element.
  An `xsi:type` on it does not help: XQuery 3.1 §3.21.1 needs the
  declaration.
- `XQDY0027`: the copy is not valid; the message names the first broken
  rule.
- `XQST0104` (static): `validate type T` with a type that is not in scope.

`lax` validates an element without a declaration as `xs:anyType` and its
content laxly. With no schema in scope or loaded by the host it validates against the built-in
components alone (`xsd::builtin_schema`), so `xsi:type="xs:ID"` on an
element makes it an ID for `fn:id`. Something the validator cannot check yet (schema location
hints, for one) makes the expression fail with `urdr:NIMP0001`.
Construction mode `preserve` is not done yet.

`xs:numeric` (XPath 3.1, section 2.5.6) is the union of `xs:double`,
`xs:float` and `xs:decimal`, with the types derived from them. It can be
used in `instance of`, in function signatures, where an
`xs:untypedAtomic` argument becomes an `xs:double`, and in
`cast as xs:numeric` and the `xs:numeric()` constructor, which keep a
number as it is and cast anything else to `xs:double`.

`xs:error` (XSD 1.1) is the union type with no members, so no value has
it: `instance of xs:error` is always false, `xs:error?` holds only the
empty sequence, and `cast as xs:error` fails with `FORG0001` for any
value (`XPTY0004` for the empty sequence without `?`). `xs:error#1` is a
function that accepts only the empty sequence.

`castable as` answers `false` when the value cannot be cast or the
operand has more than one item. An error raised while evaluating or
atomizing the operand is raised, such as `FOER0000` for
`error() castable as xs:integer` and `FOTY0013` for
`map {} castable as xs:integer`, since a map or function item has no
typed value. `fn:number` raises atomization errors the same way.

### Variables

A query can take values from the client instead of having them pasted
into its text, much like parameters in SQL. That keeps user input from
ever becoming query code, and saves quoting:

```xquery
declare variable $word as xs:string external;
//lemma[. = $word]/ancestor::entry/@num
```

- `declare variable $x external;` takes the value the client sends
  (`DynamicContext::variables`). Without one, the default after `:=` is
  used if there is one, else the query fails with `XPDY0002`.
- `declare variable $x := expr;` is computed by the query itself.
- A declared type (`as xs:integer?`, `as document-node()`, `as map(*)`)
  is checked: a value that does not match fails with `XPTY0004`. Types
  supported so far: `item()`, the built-in atomic types, node kind tests,
  `map(*)`, `array(*)`, `function(*)` and `empty-sequence()`, each with an
  occurrence indicator.
- XPath has no prolog, so the host declares the variables it binds in the
  static context (`StaticContext::variables`); the engine does that for
  every variable an XPath request carries.
- Initializers and defaults are evaluated with the initial context item,
  once per query, when first used. A variable may refer to one declared
  after it; a variable that depends on itself fails with `XQDY0054`,
  also when the loop runs through a function call
  (`declare variable $v := f(); declare function f() { $v };`).
- Annotations on a variable (`%private`) are checked by the analyzer and
  have no effect on evaluation.

`declare context item` sets the initial context item (XQuery 3.1,
section 4.17):

- `declare context item := 17;` uses the value even when the host gives
  an item. The value is computed before the query body, with no context
  item, so an initializer that needs one raises `XPDY0002`.
- `declare context item as xs:integer external := 3;` uses the host's item
  and falls back to the default when the host gives none.
- The item must be exactly one item and match every type the main module
  and the libraries declare for it, or the query fails with `XPTY0004`.

### Library modules

`analyze_program` returns the main module together with each library
module it imports, directly or through other libraries, and
`LowerOptions::libraries` hands them to the planner. Their functions and
variables join the main module's in one `Program`, so a call into a
library is an ordinary `UserCall`. Each declaration is lowered with the
prolog settings of its own module: namespace declarations, boundary-space,
copy-namespaces, the empty order and the default collation. The
program's default collation is the main module's; where a library's
differs (its own `declare default collation`, or none where the main
module declares one), the bodies of its functions and inline functions
and its variables' initializers are wrapped in a `Collation` operator,
inside their `Scope`. A default collation the host gives
(`LowerOptions::default_collation`) is the default of every module. A
library's decimal formats, its namespaces for names resolved at run
time, and its base URI are kept apart too (see `StaticScope` above).

A library module given as the query itself cannot run: lowering raises
`XPST0003`, since a query needs a main module and the specification names
no other code for this.

The host decides where libraries come from through the `ModuleResolver`
it passes to the analyzer. The engine loads modules stored in a database
(`urdr-engine/src/query_modules.rs`, decision `module-imports`); the QT3
runner loads the test suite's files.

`fn:load-xquery-module` loads a library while the query runs, from the
host's `DynamicContext::modules` (a `ModuleSource`). Without one the
function is switched off and every call fails with `FOQM0006` (until
26 Nov 2026 `FOQM0002`), so a query cannot make the server read files;
the engine passes the same stored modules as for `import module`, with
the same permission rules, to queries and to the stylesheets it runs
(decision `stylesheet-query-modules`). The host also gets the static
base URI of the code that makes the call, so a relative location hint
resolves as in an `import module` written there: in a library module,
against the module's own place. The module is analyzed and planned like an
import and then runs as a second program within the same query run: it
keeps its own functions, global variables, context item (the
`context-item` option) and external variable values (the `variables`
option, `FOQM0005` for a value of the wrong type). Its variables are
computed when it is loaded. A function item remembers which program it
came from, so `$module("functions")(QName(...))(1)` and closures the
module returns call into the right one.

It remembers its run as well. A function item is a value, so it can
reach another run: the result of one evaluation that the host gives the
next as a variable (a stylesheet's static variable that holds a
function), or what `fn:transform` returns with `"delivery-format":
"raw"`. A declared function's number means another function there, or
none, so calling a named reference to a declared function of another
run, or a partial application or coerced item of one, raises `XPTY0004`
("the function item belongs to another query"). An inline function of
another run can be called if it needs nothing of its program: it neither
calls nor refers to a declared function, and reads no global variable
that its program gives a value (the plan is searched on the first such
call and the answer kept with the item). It then runs in the calling
program, with that program's static base URI and default collation; a
variable the host supplies is read by its name in the calling run, and
an error is placed at the call, since its own place is in another
query's text. What the calling run keeps by the address of an operator
(whether a predicate reads `last()`, the indexes of its filters) it
keeps apart for such a call: the function's operators live only as long
as the item does, and another function's may later lie where they lay.
Asking about such an item (`function-arity`, `function-name`,
`instance of`) is always allowed.

A host can keep a run that has ended, and then its function items can be
called (maintainer's decisions of 26 Nov 2026: `fn:transform` is
supported in the static expressions of a stylesheet, and the ended run
is kept in memory instead of being started again for each call).
`evaluate_kept(plan, context)` gives the result of
`evaluate_to_sequence` and a `KeptRun`. While that lives, a call of a
function item of the run, from any run on any thread, goes into the
kept run (`eval::in_program`): the function runs with the dynamic
context the run had (its documents, its permissions, its stop signal and
limits), reads the global variables as the run left them, each still
computed once, so a node one of them holds is the same node at every
call, and its errors are placed at the call. The count of nested calls
goes on from the caller's, and returns to where the thread's count in
the kept run was when the call leaves. The caller's stop signal is looked at before the call
goes in; inside, the kept run's own applies, so a host that wants one
limit for both gives both runs the same `Interrupt`.

The kept run holds its plan, its context and everything it computed
until the `KeptRun` is dropped; then its items are refused again like
those of any other run. A function item still holds only the numbers of
its run and program, never the run, so a run that holds its own items
(in a global variable, say) is not kept alive by them, and no ring can
form. The process keeps a table of the kept runs by number, without
holding them.

A `KeptRun` may go to another thread, and the items of its run are
called from any thread, also from several at once. What a kept run
holds is the part of its state that every thread shares
([the state of a run](#the-state-of-a-run)). A thread that calls into
it gets a state of its own for it at the first call (`eval::Kept::here`)
and goes on with that one at every later call, so the tables it built
and the variables it has read are there again. Two threads that both
need a variable no one has read, or the same result of a `memo`
function, may both compute it; the first value kept is the one both
get, so a node in it is one node for every thread. A thread lets its
own state of a run go when the run is dropped on it, or else the next
time it starts a run or calls into a kept one, or when it ends.

`fn:transform` hands runs over through `Transformer::transform_kept`,
which the evaluator calls: a processor that evaluated a transformation
with `evaluate_kept` returns the `KeptRun` beside the result map, and
the calling run holds it for as long as it lives, and as long as it is
kept itself. That is the chain of a stylesheet's static expressions: one
calls `fn:transform` with raw delivery and its value is a function of
the called stylesheet, a later one calls it, and keeping the first
expression's run keeps the transformation's. The method's default is
`transform` with nothing kept, which is what every processor did before.

Not reached this way: a run that was started with `evaluate` or
`evaluate_to_sequence` and is still running. A declared function of the
calling query that is passed into a kept run and called there is
refused (`XPTY0004`); an inline function that needs nothing of its
program is called.

Errors of `fn:load-xquery-module`: `FOQM0001` for an empty
URI, `FOQM0002` when no module is found, `FOQM0003` for a static error
in it, `FOQM0006` for an XQuery version other than 1.0, 3.0 or 3.1
and for a host without a module source.

`xpath:evaluate($expression, $options)` (namespace `urn:urdr:xpath`,
decision `xsl-evaluate`, module `evaluate.rs`) compiles an XPath 3.1
expression while the query runs, which is what `xsl:evaluate` needs. The
options give its static context: `namespaces` (prefix to URI, `""` for
the default element namespace), `base-uri`, `default-collation`,
`variables` (QName to value) and `functions`, named function items the
expression may call by name. `schema-aware` (a boolean, false by
default) gives it the calling query's in-scope schema definitions, so
schema types can be named and constructed; it is part of the key the
compiled function is kept under. `context-item` gives the context item, at
position 1 of 1; without it the focus is absent. The decimal formats are
the calling module's. The expression becomes the body of an inline
function whose parameters are its variables and the context item, and a
function item in `functions` becomes a declared function of the
expression's module that calls the item. The module is analyzed and
planned like a loaded one and runs as another program of the run. The
resulting function is kept per run, by expression and static context (at
most 256 of them), so evaluating the same expression again with other
values only calls it. Static errors keep their own codes (`XPST0003`,
`XPST0008`, `XPST0017`); options of the wrong type are `XPTY0004`.

`function-lookup` (decision `evaluate-function-lookup`) is a function of
a name and an arity. `fn:function-lookup` called in the expression's
program asks it when it has found no function itself, and returns the
one function or nothing it gives (anything else is `XPTY0004`). The
value belongs to the call and not to the compiled expression: it is not
part of the key beyond being there or not, and each call puts its value
into the expression's program (`eval::set_lookup`; the thread keeps it
for that program, see [the state of a run](#the-state-of-a-run)),
where `function_lookup` reads it. Only that program has it: a function
of the caller that looks a name up, called from the expression, runs in
the caller's program and asks nobody, and an expression evaluated
inside another has its own. `xsl:evaluate` passes a function that knows
the XSLT functions.

`urdr:unparsed-entity-uri($name, $node)` and
`urdr:unparsed-entity-public-id($name, $node)` (decision
`unparsed-entity-functions`, module `builtins/urdr.rs` of `urdr-xq-functions`)
read the `unparsed-entities` property of the document node at the root
of `$node` through `TreeSource::unparsed_entity`. The in-memory tree
keeps the property for documents the parser built (`fn:doc`,
`fn:parse-xml`, XSLT sources); other trees, constructed and stored ones
among them, have none. A missing entity, a missing public identifier or
a root that is not a document node gives a zero-length value.

`urdr:unescaped-text($text)` (decision `disable-output-escaping`) makes
a text node marked to be serialized without escaping, as XSLT's
`disable-output-escaping` asks; the empty sequence gives the empty
sequence. Element and document constructors keep the mark on the copies
they make, and the serializer writes such text as it is.

`urdr:result-document($uri, $result)` and `urdr:result-documents()`
(decision `result-documents-in-try`) keep a list that belongs to the
run, as the pending updates do, and not to any value: the first notes
`$result` and takes `$uri`, raising `XTDE1490` at the call for a URI
that is taken, and the second gives what was noted. A `catch` drops the
value of its `try` and leaves the list alone. Neither call is ever
reused, folded or moved by the planner (`urdr:` functions are not pure),
and a function whose results are kept while nothing observes the
difference (`memo-unobserved`) is run again when it made such a call.

The plan shows a reference as `Variable $name external` or
`Variable $name`, with its default or initializer below it.

A schema import still fails with `urdr:NIMP0001`.

### The state of a run

While a query runs, the evaluator keeps things beside the plan: the
values of the global variables computed so far, the tables it built for
filters, how deeply calls are nested. A query will be allowed to use
several cores (decision `query-cores`), so this state is of two kinds,
and the types say which is which.

What one thread has to itself (`eval::Shared`, and `eval::Local` for
each program of the run) is everything a query touches for every item,
and everything that belongs to the call that is running: the count of
nested calls, the frames of ended calls kept for the next ones, the
tables of filters answered from an index of their input, which global
variables are being computed, the `function-lookup` value of the latest
`xpath:evaluate`. For now it also has the count of messages and the
pending updates, which a later step keeps for each turn of a divided
loop. These are plain cells without a lock, as before.

What every thread of a run shares (`eval::Wide`, and `eval::Program`
for each program) is what one part of a query puts in and every other
part must find: the date and time of the run, the run's number, its
programs, the initial context item of each, the values of the global
variables, the results of `memo` functions, the expressions
`xpath:evaluate` compiled, the scores of `ft:search`, the thesauri and
stop words read, which accumulators apply to which tree, the result
documents written, and the runs it keeps. Each table is behind a lock (`held::Held`) that is
taken for one read or one write and never while code of the query runs,
so no thread can hold one while it waits for another. None is on a path
a query takes for every item. The compiler checks that this part may be
used from several threads, and a test says so
(`what_a_run_shares_may_be_used_by_several_threads`), so a table that
held something one thread must keep to itself would not build.

A global variable is in both, and so is a result of a `memo` function.
The run keeps the value once it is computed, and each thread keeps the
values it has read, so the second read takes no lock. The first value
kept is the value for the whole run: a thread that computed another
gives its own up and takes that one, so a node the value holds is one
node whoever reads it.

One thread evaluates a query unless the host lets it use more
([the turns of a loop on several threads](#the-turns-of-a-loop-on-several-threads)).
The function items of a kept run can be called from several threads at
once, each call in a run of its own. Instructions per item are the same as
before the split ([benchmarks](../testing/benchmarks.md#evaluator-work-per-item)).

### Where a tree was made

Every tree gets a number when it is made (`urdr_xdm::TreeId`), one more
than the tree before it. Nodes of different trees are ordered by those
numbers, and `generate-id` writes them. While one thread makes a query's
trees one after the other, both are the same at every run.

Where the work of a query is divided between threads (decision
`query-cores`, "the same on every run"), the trees of one turn of a loop
are made while those of another are, and a count of the process would
number them in whatever order the threads happened to run. So a turn
makes its trees inside a scope (`urdr_xdm::Place::enter`), and a
tree made in a scope gets a place: a row of numbers that says where in
the query it was made.

- A piece of work that is about to be divided takes one number where it
  starts (`Place::for_division`): a tree number of its own when it is
  not inside another divided piece of work, so that everything made
  under it stands between the trees made before it and after it; inside
  a turn of another one, the turn's next count.
- Turn `t` of it makes its trees under that place and `t`, and counts
  from zero: one count for every tree it makes, taken when a constructor
  begins and not when its tree is finished, and one for every node a
  constructor builds straight into the tree of another
  (`Place::skip`).
- A loop's place is taken when the loop begins and written out as a row
  of numbers only when something needs the row
  (`Place::enter_turns_here`): a tree one of its turns makes, a loop
  inside a turn, or helpers that are started for it. Most loops of a
  stylesheet need none of the three (their turns build nodes into an
  open node and call templates), and then a turn costs two writes and
  no memory. Before that, one thread with the option on paid 6% on a
  stylesheet of small templates (`xslt-templates` of `urdr-evalbench`);
  now it pays 1.5%.

So a tree that takes the third count of turn 4 of a loop that took the
number 812 has the place `812, 4, 2`, and `generate-id` of its root is
`d812p4p2n0`.

The counts for nodes built in place are there because the same code can
run two ways. The content of a constructor is built straight into the
open node where that gives the node a copy would be, and is built apart
and copied where it does not; and a turn of a divided loop builds
into the loop's tree when it is its turn, and apart when it runs ahead
of an earlier one. Which way it went must not show. Each constructor
takes exactly one count either way, when it begins, so every tree made
after it has the same place
(`a_node_built_in_place_takes_the_count_a_tree_of_its_own_would`). Places
are compared number by number (`urdr_xdm::place::tree_order`, which
`NodeHandle`'s order uses), and a tree without a place stands where its
number does. The order of the trees of a query and the names of their
nodes then depend on what the query does, not on which thread was
faster.

A tree with a place still has a number that tells it from every other
tree (`is`, the tables kept by tree). Those numbers are counted apart
from the others, so the trees a thread makes outside any scope get the
same numbers whatever is made beside it. A tree keeps both in a
`TreeMark`; a tree that stands for another one and has its number (a
tree with the types `construction preserve` keeps, or an update kept)
answers with that one's place.

Without `DynamicContext::cores` nothing enters a scope: no tree has a
place, and every number and name is what it was. With it, each turn of a
loop that may be divided runs in a scope
([below](#the-turns-of-a-loop-on-several-threads)). The first number of
such a place is a tree number of the process, as the numbers always
were: it says how many trees the process had made before, so two runs
give the same names when they start from the same count, and the
numbers after it are the same at every run. A tree that belongs to the
whole run and not to a turn (the value of a global variable, a result of
a `memo` function, a document the host parses when `fn:doc` asks for it)
is made by the turn one thread would make it in, in that turn's scope,
so its place is the same at every run too. A stored document keeps a
plain number.

### The turns of a loop on several threads

A host may let a query use several threads (`DynamicContext::cores`,
decision `query-cores`). `None`, the default, is one thread, and nothing
on this page before this section changes. With a number, a `for` loop
over the value of a variable, in a function body that runs from its
prepared steps, is run by `Run::turns` (`division.rs`):

- Every turn runs in a scope of its own, so the trees it makes have
  places ([above](#where-a-tree-was-made)).
- The thread that came to the loop runs turn after turn *in place*, as
  it always did, and counts how much work the turns are: the checks of
  the stop signal they make, of which there is one for every turn, every
  call and every node a path visits. No clock is read.
- When the turns still to come are expected to be worth it
  (`DynamicContext::cores_from`, 4,096 checks unless the host says
  otherwise) and the run may have another thread, it asks helpers for
  the loop, up to the number of threads the run may still take. A
  helper is a thread of the run: it is started when a loop needs one
  and none is free, and when the loop ends it waits for the run's next
  loop (`division::Helpers`).
- From then on the threads take the turns in *runs*. The first run is
  one turn, and each thread times the runs it ends: the next runs get
  as many turns as would have taken about two milliseconds
  (`division::RUN`), at most twice and at least half as many as the run
  before. So a run is one turn where the turns are long and hundreds
  where they are short. Handing a run on costs more than its lock: a
  thread that waits for another's run sleeps, and wakes with little of
  what it worked on still at hand, so with runs of a tenth of a
  millisecond a loop of short turns was slower on four threads than
  with runs of two. A run is never so long that the threads would not
  each get several of what is left. What is said of a turn below holds
  for a run: it is taken, recorded and handed on as one.

  A divided loop reads a clock here and where it is tried on one
  thread (below), and only once it is divided, never in a run on one
  thread. The times change which thread runs a turn and nothing else:
  whether a loop is divided the first time is still decided by the
  checks alone, the tapes are handed on in the order of the turns, and
  what a turn's trees are called does not depend on its thread
  ([above](#where-a-tree-was-made)). The checks are no measure for the
  length, as a turn of ten microseconds makes over a thousand of them
  in one stylesheet and sixteen in another.
- A helper takes the next turn no one has taken and runs
  it *apart*: it keeps what the turn gives on a *tape*, in order: the
  items, what `fn:trace` wrote, and at the end the updates the turn
  asked for. The thread that came to the loop is the *front*. It hands
  the tapes on in the order of the turns, to whoever takes the loop's
  items (the open node of a constructor, or the taker of a value), and
  whenever the earliest turn not yet handed on has not been taken by a
  helper, it runs that turn itself, in place.
- The helpers leave a turn for the front. While the front runs a turn
  in place, each helper runs about one turn too, and those tapes are
  what the front hands on next. The turn after them is kept for the
  front, which runs it in place when it gets there. Without that the
  front would come to a turn a helper is still running and wait, and a
  loop on two threads would be run by one. When the helpers are further
  ahead than that already, the front keeps the next turn no one has
  begun, and it does the same whenever it would wait for a turn a
  helper still runs. A helper that ends a turn takes the next one
  before the front has woken, so a front that kept nothing there would
  wait for one turn after another and compute nothing itself: that made
  two threads slower than one. Only when the helpers are a whole window
  of turns ahead does the front keep none: the loop then waits for what
  the front hands on.
- A divided loop that lasts is *tried* on one thread. Several threads
  are not always faster than one. Turns that each take a step which is
  done once for the run (a call of `fn:doc`, a result document: see
  below) come to the front one after
  the other, so one thread works at a time, with a sleep and a wake at
  every hand-over: a loop that reads a document in every turn took
  1.0 s on one thread and 1.8 s on four. And threads that all work may
  still be no faster, when each builds for itself what one thread
  builds once. No count tells either, so the loop is timed
  (`division::Judged`):
  1. After four milliseconds, the turns handed on are counted for 32
     milliseconds, and what they made (the count of trees and nodes a
     turn takes of its scope, which is the same whichever thread runs
     the turn). Turns differ, and often by what they build. In the
     same stretch the time the threads *work* is added up: the turns
     a helper runs, less what it waits for the front; the turns the
     front runs in place; and the front's handing on of what the
     helpers gave. If that comes to less than five quarters of the
     stretch, the threads worked one at a time, and the loop goes on
     alone at once (step 3) without a trial. That is the loop whose
     turns each read a document first: nothing is done twice in it,
     but the work goes from one processor to the next with every
     turn, and it took up to a quarter longer on several threads than
     on one (9.6 s, 10.7 s on two and 12.0 s on four for a loop over
     8,450 files that validates each). A trial of eight turns did not
     tell that from turns that differ; the sum does, over every turn
     of the stretch. It now takes 9.7 s, 9.5 s and 9.7 s. Where there
     are fewer
     processors than threads a thread that waits for a processor
     counts as working, so the sum says nothing there and the trial
     decides.
  2. Then the helpers take no new run, and the front runs turns in
     place for two milliseconds and eight turns at least: the *trial*.
     If the loop got through more divided than the front does alone,
     by the turns or by what they made, the helpers go on and the loop
     is not judged again. A trial of turns so long that it is not over
     after twelve milliseconds is given up the same way.
  3. Otherwise the helpers go on and the loop is counted for another
     32 milliseconds. If it was no faster than the trial again, it
     goes on *alone*: the helpers end the runs they have and leave,
     and the front runs the turns that are left in place, as it would
     have run them all. Two stretches, one before the trial and one
     after it, because turns that get shorter along a loop make the
     later stretch look faster, and threads that each built a table in
     the first stretch have it built in the second.

  What was found holds for the rest of the run: a loop that went on
  alone is not divided when its function is called again, and a loop
  that gained is not tried again. A loop that ends within some seventy
  milliseconds is never judged, and neither is a loop whose division
  was asked for whatever its turns do (`cores_from` zero). The times
  decide which thread runs a turn and nothing else, as the length of a
  run does: no result depends on them. With it that loop takes 1.06 s
  on two threads and on four.

A loop inside a turn is divided the same way, by the thread that runs
the turn, which is then the front of that loop.

What cannot be told from the result is which thread ran a turn, and
whether a turn ran before an earlier one had ended:

- **The order of everything a query gives.** Items, traces and messages
  reach the taker and the host in the order of the turns. An error the
  taker raises for an item (an attribute after a child, two attributes
  of one name) is raised when that item is handed on, so it is the
  error one thread raises, at the same item. Of two turns that fail, the
  earlier one's error is raised, after everything before it was handed
  on. A taker that has enough (`(…)[1]`, `exists(…)`) stops the loop at
  the item where it would have stopped it.
- **What is done once for the run.** The first computation of a global
  variable, a call of `fn:doc`, `fn:collection`, `fn:unparsed-text`,
  `fn:transform`, `fn:load-xquery-module`, `xpath:evaluate`, a
  full-text search, a file function, `urdr:result-document`, a call
  into a kept run: each reads or writes something every turn can see.
  A turn that runs apart first *comes to the front*: it hands on its
  tape so far and waits until every earlier turn has ended and been
  handed on, and its own tape too. Then it is where one thread would
  be, looks again whether the value is there by now, and goes on. So
  such a value is computed by the turn one thread computes it in, with
  its traces at that place, and a later turn that needs it waits for
  that turn.
- **Documents at hand.** A call of `fn:doc` or `fn:doc-available` for
  a document the host already has reads and writes nothing: the host
  gives the same node whichever thread asks. So a turn that runs apart
  asks the host for it first (`AvailableDocuments::doc_at_hand`) and,
  given the node, does not come to the front. A document is at hand
  when it was read before the query began or by a call of `fn:doc`
  that has returned. Such a call is made at the front, so a document
  at hand is one a single thread would have read by then, or out of
  turn by a host for which that makes no difference (below); either
  way a turn gets the same node whether it found it at hand or not. The
  engine has at hand the documents read before the run and those the
  query has read since, by a computed address or from outside the
  database; the user's permission was checked when each was read. A
  host that makes its own node of each document, or notes which were
  asked for, answers only for those it has made or noted. A loop of
  6,000 turns that each look a value up in one stored document, named
  by an address the turn computes, took 5.4 s on four threads and
  takes 1.8 s; on one thread it takes what it took.
- **Documents read out of turn.** The first read of a document waits
  its turn unless the host says it need not
  (`AvailableDocuments::doc_out_of_turn`). A host says so when a call
  of `fn:doc` for the address gives the same, and leaves the same
  behind, whenever and on whichever thread it is made: the same node
  for the same address, read once; a place among the trees of the
  query that comes from the address and not from when it was read
  (`Place::named`, `TreeMark::at`), so the order of documents and the
  names `fn:generate-id` gives do not depend on which was opened first;
  and a read that neither the thread nor its scope of places counts as
  a tree made, so that what the turn makes afterwards is placed as if
  the document had been there all along. The turn then makes the call
  at once, beside the turns before it, and a loop whose turns each open
  a document of their own reads and works on them at the same time. A
  turn that one thread would not have reached, because an earlier one
  fails, may have read its document by then; its result is dropped
  with the turn. The engine says so for stored documents and for
  files, which stand by their address (decision `late-reads`, "Several
  at once"), and not for documents fetched from a host. A host that
  does not say so is asked by one turn after the other, as before.
  A loop of 120 turns that each open a stored document of their own
  and count some of its elements, through the server, took 0.50 s on
  four threads and takes 0.12 s; on one thread it takes 0.38 s as
  before.
- **Results of `memo` functions.** A turn that waits for every turn
  before it runs after them, not beside them, so a loop whose every
  turn came to the front would be run by one thread at a time. The
  turns of a stylesheet nearly all need the table of a key or of
  `xsl:number`, which are `memo` results. So a turn that is not at the
  front and finds no result for a call computes it *ahead of its
  turn*, at once, and looks afterwards at what the computation did:
  - It made no tree and wrote nothing, which is so for a table: the
    result is the same whichever turn computes it. It is kept, the
    first one for every thread, and no turn has waited for its turn.
  - It made a tree or wrote a trace. Then it is the call's result only
    if no earlier turn has one. The turn comes to the front, with what
    the computation wrote held back from its tape, and looks again. If
    an earlier turn has kept a result, that is the call's result, and
    the turn is put back where it was before the call: what was written
    is dropped, the trees are dropped, and its counts are as they were.
    If none has, this computation is the one a single thread would have
    made here, and what it wrote is given to the tape after all.
  - It came to a step that needs the front (the first reading of a
    global variable, say), or it failed. A step that needs the front
    fails inside a computation ahead of the turn, with an error no
    `catch` takes. The turn is put back where it was, comes to the
    front, looks again, and computes there if the result is still
    missing. A computation that failed for a reason of its own fails
    again there, now where one thread has it fail. (It may also not
    fail: one thread may have found a result of an earlier turn here,
    where the computation ahead was nested too deeply.)

  A result of the first kind that was little work (fewer than 1,024
  checks, `functions::OWN_BELOW`) is kept by the thread that computed
  it and not in the run's table: another thread that needs it computes
  it again, which costs less than the lock and the sent form of the
  table would. `xsl:number level="multiple"` keeps one small table per
  parent, tens of thousands in a large document, and every one went
  through the run's table before. A thread also looks into the run's
  table only when the table can have the call's result
  (`eval::MemoMarks`, a mark per kept call that is read without the
  lock), so the calls whose results the threads keep to themselves do
  not meet on its lock.

  The turns of a loop come to such a table together: the first turn
  of every thread needs the table of the key, or the places of the
  nodes an `xsl:number` counts. One thread builds it once; four built
  it four times, each as long as the one, and three results were
  dropped. So a thread *claims* a call before it computes it
  (`eval::Claims`), and a thread that finds the call claimed waits for
  the result instead: it looks a few hundred times, since a small
  result is there within microseconds, and then sleeps until the claim
  is given up. A claim is the call's hash in a place of its own, taken
  and given up with two writes and no lock, and only by a thread that
  has no result for the call, which costs it a computation anyway. It
  says who computes and nothing about the result: the thread that
  waited reads the run's table as ever, and computes the call itself
  when no result came (the other thread keeps a small result to
  itself, or it failed). A thread that has to wait for the front gives
  its claims up first, because the thread at the front may be waiting
  for one of them; its computation goes on afterwards and its result
  is kept or given up for an earlier one as before. A run on one
  thread takes no claim. Measured with every thread on one processor,
  where no thread gains anything from another, numbering 47,000 nodes
  on four threads took 860 ms before and 620 after, against 535 on one
  thread; on four processors, 364 before and 286 after.

  The thread that waited does not copy the table either. A map of
  more than 32 entries that comes from another thread is read where
  it is kept (`urdr_xdm::SentMap`): the reader looks a key up in a
  table of the keys' places that is made once for all threads, and
  makes a value of its own of an entry when it first reads it. Before,
  each thread built the whole map again to read a few entries.
  Numbering 47,000 nodes on four processors: 292 ms before, 269
  after; with every thread on one processor, 5% over one thread where
  it was 11%.

  A result that is kept only when nothing can tell it from another
  (`memo-unobserved`, every `xsl:function`) is computed where it is
  called, as on one thread. What tells is counted for the thread
  (`TreeId::made_here`, with the trees the helpers of its own loops
  made), so the work of the turn beside it does not stop a result from
  being kept.

  Whether a call finds its result or computes it now depends on what
  other threads did, so a computation nothing can tell from none must
  leave no mark on the places of the trees its turn makes afterwards.
  It can take counts of the turn's scope without making a tree (a loop
  inside it that is divided takes one), so when it has made no tree
  the count is put back (`Place::count_back`).
- **Limits.** A helper counts nested calls on from the count of the
  thread that came to the loop, and measures its stack as if that
  thread's use were on it (`stack::go_on`), so `urdr:LIMT0002` comes at
  the same depth. It counts the memory it holds on from what that
  thread held at the loop, so `urdr:LIMT0001` comes for the same turn;
  what all threads hold together can therefore be more than the limit,
  by up to the limit for each thread.
- **Turns that are no longer wanted.** When a turn fails or the taker
  has enough, the later turns are left: their threads stop at their next
  look at the clock, as a cancelled query does, and their tapes are
  dropped. A turn that was waiting to come to the front is let go
  without having done what it waited to do.

No two threads wait for each other. A thread waits only for a turn
before its own (to come to the front, or for room when 64 turns are
begun and not handed on, or when its tape holds 1,024 entries), and the
earliest turn that has not ended waits for no one. A thread that waits
still looks at its stop signal every 20 ms, and gives its share of the
run's threads away while it waits, so the threads of a loop inside a
turn can use it.

A turn in place and a turn apart compute the same things in the same
order. They differ in how a node a constructor makes reaches the open
node of the loop's taker: built straight into it, or built as a tree and
copied there when the tape is handed on, which is what a value that is
not built in place always did. So a loop whose turns are all short stays
on one thread and copies nothing, and the first turns of every loop are
in place.

A helper keeps what a thread keeps to itself from loop to loop: the
run's dynamic context as a context of its own, the global variables and
`memo` results it has read, the long sequences that were sent to it,
and the indexes it has built. What the last loop left it in the middle
of (the depth of its calls, the variables being computed, the guards)
is replaced by what the next loop sends. The helpers end when no
evaluation is in the run any more: when the thread that began the run
lets go of it, and, for a run that is kept, when no call into it is
going on (`division::Using`). A kept run therefore has no thread
waiting for it; a call into it that divides a loop starts helpers,
which end with the call. What a loop hands to a helper it owns or holds
by a count (the steps of a turn are a `steps::Turn`), since the helper
lives longer than the loop.

A helper that is started has nothing yet of what a thread keeps to
itself. What costs much to work out and is the same for every thread is
therefore kept for all of them: what each function of a program does
(`FunctionFacts`, once for the program, which reads every function of a
stylesheet), and compiled regular expressions (behind each thread's own
table, one for the process), and the indexes that answer filters by
key (`keyed.rs`): a thread that builds one gives it to the run, with the values its input read, and a thread
that comes to the same filter with the same values takes it in place of
building its own. A run that only one thread may work on shares nothing.
Without that, a query whose function filters a long sequence inside a
loop that is entered again and again (QT3's `app-Demos/itunes`) built
the index anew on every helper, and took 4.4 s on four threads where it
takes 2.5 s on one; now it takes 2.5 s on four. A helper still reads
each global variable and `memo` result once from the run's table.

A host that runs many queries at once gives them all one count of the
threads they may start together (`DynamicContext::shared_cores`,
`urdr_xq_exec::SharedCores`). A loop then gets a helper only while one
is free there, and gives it back when it ends. No query waits for a
thread: it runs its turns on the threads it has, with the same result.
A thread that waits lends its share to its own run only, never from the
host's count, so that count holds strictly. `urdr_xq_exec::default_cores`
is the number a host takes when it was told none: the machine's cores,
at most four.

A host may use threads of its own for work it does for a query, such as
reading a large document on several threads. Those threads count like a
loop's helpers. Inside `AvailableDocuments::doc`, on the thread the run
called it on, `urdr_xq_exec::lend_threads(most)` takes up to `most`
threads: no more than the run may still start under its own number
(its cores, less its threads at work) and under the host's count over
all queries. Outside a run (a document read before the query begins),
`SharedCores::lend(most)` takes them from the host's count alone, and
the host asks for no more than the query's cores less one. Neither
waits for a thread; with none lent the work is done on the one thread,
with the same result. The threads are given back when the value
returned (`Lent`) is dropped, which the host does before it returns.

The server and `urdr-xslt-run` read large documents so (decision
`read-on-threads`): a file or a fetched document `fn:doc` asks for, in
parts side by side (`urdr_xml_parse::divide`), on as many threads as a
document of its length can use and the run has free; the source of a
transformation the server is sent, on threads of the server's count
before the run begins. The tree is the one a single reader builds, so
the result is the same on every number.

What a divided loop does not do yet: a loop over a path or another
expression is not divided (only a variable's value, which is how the
XSLT processor writes `xsl:apply-templates` and `xsl:for-each`), nor a
loop in code that does not run from prepared steps (the body of a query
outside any function where it has no step, XPath 1.0 compatibility). A
transformation takes its number in `TransformOptions::cores`; a
streamed one, static expressions and a transformation `fn:transform`
starts stay on one thread. The conformance runners take
`default_cores()` for the query or transformation of each test
(`--cores N` says otherwise, `--cores 0` turns the option off), so the
suites run as a user's query does. The engine gives every query and
every transformation that is not streamed `QueryLimits::cores`, or
`default_cores()` where the host set none, and one count of threads for
all of them (`Engine::with_query_helper_threads`, one per core unless
the host says otherwise); the server sets both from
`limits.query_cores` and `limits.query_helper_threads`. A request may
ask for fewer threads with `cores` (`QueryRequest::cores`,
`TransformRequest::cores`; protocol 1.16, `\cores` in the shell,
`cores` in the clients and over HTTP), never for more:
`QueryLimits::threads_for` takes the smaller number.

Several threads were at first slower than one on seven of ten real
stylesheets, because the threads wrote the same reference counts.
Decision `values-per-thread` changed how a value is held: by counts of
the thread that works with it, and in a second form where it crosses to
another thread
(`urdr_xdm::sent`: `SentNode`, `SentItem`, `SentSequence`, `SentMap`,
`SentArray`, `SentFunction`, made with `to_sent` and read with
`to_local`). A node handle counts for its thread
(`urdr_xdm::LocalTree`: the thread holds the tree once, and its handles
count that hold), so it cannot cross threads, and neither can anything
that holds one: the compiler refuses it.

The evaluator uses the form wherever a value goes from one thread to
another. A divided loop sends its items
and the variables of the call around it to its helpers, the run sends
its dynamic context once, and a helper sends back what its turns give.
Of the variables it sends those the turns read
(`steps::Turn::reads`: the places of the call's frame that the body of
the loop reads and that are filled before the loop begins, noted when
the body is prepared). A call often holds sequences as long as its
whole input, such as the groups of an `xsl:for-each-group` beside the
population they were made from; every helper read each of them, and
grouping 191,000 nodes took 1,150 ms with four threads on one processor
against 940 on one thread. It takes 1,010 now, and 819 on four
processors, where it took 879.
The tables a run
shares hold sent values: global variables, results of `memo` functions,
compiled `xpath:evaluate` expressions, filter indexes, scores, result
documents. A kept run keeps its dynamic context that way, and each
thread that calls into it has its own. The value of an error
(`$err:value`) is kept that way too, so an error may be handed to any
thread.

Making the form reads the whole value, so it is made only where another
thread can read it. A run that one thread works on keeps its variables
and memo results to itself; the run's tables are filled when its first
loop is divided, or when it has ended and is kept, and from then on by
every thread. A thread also keeps which long sequences it has sent and
read (`urdr_xdm::Crossed`): each crosses once, and a thread that reads
the same one again gets the sequence it already has, so an index it
built over that sequence stays in use. On the other side a node is the
same node; a map, an array and a function item are copies, which no
expression can tell from the originals.

The tests are `divided_loops` in the evaluator's tests, and every test
that compares the two ways of running a function body
(`prepared_steps`) now also compares one thread with two and four, with
threads started for every loop that has two turns.

## Evaluation (P1-03, decision 27)

The evaluator runs a plan as a chain of lazy iterators. Picture a row of
people passing buckets: nobody fills a bucket until the person after them
asks for one. When the client asks for the first result, only the work
for that result is done. `(//v)[2]` stops reading the document after the
second `v`, `(//v)[position() le 3]` (or `lt 4`) after the third, and a
comparison such as `//lemma[. = 'všemír']` stops at the first matching
value. Items after the last one kept are not evaluated, so an error they
would raise is not raised, as XPath allows (section 2.3.4, "Errors and
Optimization").

Some operators must see all of their input before answering. A path such
as `//lemma/ancestor::entry` may reach the same `entry` from many lemmas,
and the result must be in document order without duplicates, so that step
collects, sorts and removes duplicates. Paths that start from one node and
step along a forward axis (`/a/b`, `//a`) are already in order and stream.

A stream costs something to set up, and much of a query never needs one:
a literal, a variable bound to one item, the context item, an addition or
a unary minus gives one item or none. Where an operand of arithmetic, of
a value comparison, of `to`, of `||` or of `switch` is one of these, or
the `return` or a `let` of a FLWOR, the evaluator computes the item
directly (`eval::single`) instead of making a stream that holds it: the
person hands over the one bucket instead of joining the row. In
`for $i in 1 to 1000000 return $i + 1` that leaves one allocation per
turn (the variable's binding) where there were six, and the turn takes
about 1,100 CPU instructions instead of about 3,000. Two integers are added,
subtracted, multiplied or divided without the general steps of converting
untyped values and promoting numbers. What is computed, in which order,
and which errors are raised do not change: the direct path and the stream
share the code of each operator, a variable bound to several items still
goes the general way, and a `return` is still computed only when its item
is asked for. `scripts/evalbench-instructions.sh` gives the numbers
([benchmarks](../testing/benchmarks.md#evaluator-work-per-item)).

A condition needs even less: one answer, true or false. `if`, `and`,
`or`, `where`, a quantifier's `satisfies` and a window's `when` ask for
the effective boolean value of their operand (`eval::truth`), and these
operands give it without a stream: a comparison, which is a boolean
already; a forward step without predicates (`@id`, `author`), which is
true at the first node that passes its test, so the rest of the axis is
never read; the operators of one item above; and `fn:not` and
`fn:boolean`, which ask the same question of their argument. Anything
else is evaluated as a stream and its first items are looked at, as
before. A predicate is such a condition too when it can never be a
number, because it always gives one boolean or gives only nodes, so a
filter asks for the truth of `[@id]`, `[not(@id)]` or `[@id = 'a']` once
per item, against one context that takes each item in turn. A predicate
that may be a number (`[$n]`, `[.]`, `[last()]`) still goes the general
way, where a number is compared with the position.

`fn:not` and `fn:boolean` used to compute their whole argument and hold
it before looking at it, as every built-in function does with its
arguments. They now read it as far as `if`, `fn:exists` and `fn:empty`
always did: a node first is true whatever follows, so `not(//entry)`
stops at the first entry and holds nothing, and in
`not((<a/>, 1 idiv 0))` the division is never computed. That is the one
place where this stage changes what a query does: an error behind the
first node of such an argument is no longer raised, which XPath 3.1
allows (section 2.3.4, Errors and Optimization).

A general comparison (`=`, `<` and the like) computes its right side
whole, first, and reads the left side one item at a time until a pair
compares true. Two shapes skip the lists in between: a right side that
is a literal or a variable of one atomic value is taken as it is, and a
left side that is a forward step without predicates is read straight
from its axis. In `//*[@id = 'person0']` that is all there is to do for
each element. The order (right side first, and no left side at all when
the right is empty), the conversion of untyped values, what counts
against the memory limit and the errors are the same on every route.
XPath 1.0 compatibility mode keeps its own rules.

A call of a declared function is trimmed the same way. An argument that
is one value is bound without a stream and a list, and so is a body that
is one value, such as `$x + 1`. A single argument or result that already
has the declared type (`$n as xs:integer` given an integer) is passed as
it is, where the function conversion rules would atomize it, look for a
promotion and check the type, all to no effect; anything else, such as
an untyped value or an integer where `xs:double` is declared, is
converted as before. A call of a function that can only give one item or
none, because its declared result type says so (`as xs:integer`,
`as element()?`) or because its body is arithmetic or a literal, is
itself one of the single values above: as an operand, a condition or a
`return` it is computed without a stream. In
`for $i in 1 to 1000000 return local:f($i)` with
`declare function local:f($x) { $x + 1 }` a turn takes about 2,100 CPU
instructions where it took about 2,900. The arguments are still all
computed, in order, before the body runs, and the nesting limit and the
check for a cancelled query are where they were.

Where the whole value is needed and the operator is not one of the
single values (an `if`, a path, a call that may give several items), its
stream is collected. An argument of a declared function, the value of a
function body, a `let`, the body of `try` and the value of a map entry
want that value as a sequence, and a sequence holds no item or one item
without a list. So the collector for these (`eval::few`) keeps the first
item in hand and makes a list only when a second one comes. Most values
a stylesheet's templates pass around are one node or one string, and for
each of them a list was allocated, filled with the one item and dropped
again. A function body's one item that already has the declared result
type is returned as it is, as a single value is. What is evaluated, the
check against a declared type, the conversions, the errors and what
counts against the memory limit are as they were. The loop that collects
is a function of its own (`collect_few`, as `collect` is for `values`),
so that it is not on the stack while the operator is evaluated: that is
where function calls nest, and each local there is paid for at every
level.

Some operators have no value of their own: they hand on the value of one
of their parts. A conditional takes a branch, the body of `try` is the
value unless it fails, and the code of a module runs with that module's
settings. Asked for a whole value, each of these used to make a stream,
and the stream of the part was collected through it. `eval::few` now asks
the part itself: the branch a conditional takes, the body of `try` (and,
when the body fails, the clause that catches the error, as before), the
code under its own settings. So the value of
`if ($n = 0) then () else $n + 1`, which is most of what a stylesheet's
functions and templates look like, is one item in hand and no stream at
all.

More operators are single values, computed directly where one is asked
for: a general, value or node comparison, `and`, `or`, a quantified
expression and `instance of`, which give one boolean (a value or node
comparison gives none when an operand is empty); `||`, which always
gives one string; a map constructor; `position()` and `last()`; a global
variable bound to one item or none; `fn:not` and `fn:boolean`; and
`fn:exists`, `fn:empty` and `fn:count` of a local variable, whose value
says so without being read. `let $ok := $a = $b` and
`map { 'n': count($v) }` allocate nothing for these values. XPath 1.0
compatibility mode leaves every call to the general way, as before.

A condition that is a call reads the result where it is. A built-in
function of one item (`if (contains($a, $b))`,
`where starts-with($s, 'x')`) is asked for that item, and a call of a
declared function is asked for what it returned, an item or a list,
instead of a stream over it. A `let` and a map entry whose value is a
variable take the variable's sequence itself, as an argument of a
function does, so its items are not copied. A map constructor takes a
key that is a literal as it is. In a general comparison a right side
that is any of the single values is computed as one, and an atomic value
on the left is compared where it is, with no list for its one atomized
value. A template of the benchmark's stylesheet costs about 14,220
instructions where it cost about 14,550, and the TEI stylesheets'
transformation to HTML takes 7% fewer
([benchmarks](../testing/benchmarks.md#evaluator-work-per-item)). The
values, the order in which the parts are computed, the errors and where
they are placed, and what counts against the memory limit are as they
were.

Three more conditions answer without a stream, all common in the queries
the stylesheet compiler writes: `$v instance of T` and
`. instance of T` look at the variable's value or the context item
where it is (the value used to be copied into a list first, which also
counted against the memory limit while the test ran); `exists($v)` and
`empty($v)` of a local variable ask whether its value is empty; and a
conditional used as a condition has the truth value of the branch it
takes. The identity stylesheet takes about 17,300 instructions per node
where it took about 21,100.

The results of a memo function are kept under one list of the items of
all arguments, with a mark after each argument, instead of a list per
argument, and a kept result of one item is handed back without a list.

Each time a predicate or a step starts, the evaluator asks whether the
expression reads `last()`, which decides whether the items must be
counted first. The answer is kept per operator in a table, and the
table's hash was the standard one, built to withstand keys an attacker
chooses, at over a hundred instructions a lookup. The keys are addresses
of the plan's operators, which nobody chooses, so the table now hashes
them with one multiplication. Together with `//*[@id]` no longer walking
every node twice, an element tested with `[@id]` takes about 1,200
instructions where it took about 6,100, and one tested with
`[@id = 'person0']` about 1,600 where it took about 3,800.

Atomizing a node gives its typed value (`TreeSource::typed_value`). In
a document nobody validated that is the string value as
`xs:untypedAtomic`; in a document validated against an XSD schema
(`urdr_xml_validate::xsd::validate`) it is the values of the node's type,
so `/root/n + 1` on an `xs:integer` element is integer arithmetic, and an
element whose type allows only child elements has no typed value:
atomizing it raises `FOTY0012`. The string functions that take an
`xs:string?` argument atomize it too, so `string-length(.)` and
`normalize-space(.)` on such an element raise `FOTY0012`, while
`string-length()` and `normalize-space()` without an argument (and
`string-length#0`, `normalize-space#0`) take `fn:string(.)`, the string
value, which every node has.

A `typeswitch` tries its cases in order, and XQuery that transforms a
document is often one long `typeswitch` with a case for each element
name (`case element(tei:p) return ...`). When a typeswitch begins with
four or more cases that each match exactly one element of one name and
nothing else (no occurrence indicator, no type, no wildcard, one type in
the case), the plan keeps a table from those names to their cases
(`NamedCases`). An operand that is one element is looked up there; an
element whose name has no case, and any other operand, goes on with the
cases after those, in order. So the result is what trying every case
gives: the table is a hint, and of two cases for one name the first is
the one it holds. The result of the chosen case is built into the node
under construction like the branch of a conditional
([node constructors](#node-constructors)). The XSLT engine writes its
choice of a template rule by element name as such a typeswitch
([xslt.md](../xslt.md)).

A running query can be stopped from outside through
`DynamicContext::interrupt`: the client cancels it (`urdr:CANC0001`) or
its time limit passes (`urdr:TIME0001`). Every axis step checks the
interrupt at each node it visits, so even a query that has not produced a
result yet stops within a few hundred nodes. A check counts itself and
reads one flag; the clock and the host's flag are read at the first check
and then once every 256 checks. The count is read and written, not added
to in one step that no other thread could tear: each thread that
evaluates a query has a count of its own, and such an addition cost more
than the rest of the check (a quarter of a turn of a short loop). A
thread that runs turns of a divided loop
([below](#the-turns-of-a-loop-on-several-threads)) also has its own copy
of the flag, so that a check reads one allocation; it learns that the
query was stopped when it next reads the clock. A step whose nodes the
tree finds itself (the `descendant` axes of a parsed tree, below) checks
at each node found, and each time the tree has read 1,024 nodes without
finding one.

Every value the evaluator collects (a `let` binding, function arguments,
the right side of a general comparison, the input of `last()`) counts
against the query's memory limit while it is collected, so a runaway
query such as `let $x := 1 to 3000000000 return count($x)` stops with
`urdr:LIMT0001` instead of exhausting memory. A query that has no memory
limit counts nothing, and what it collects keeps no share in the
interrupt. `count`, `exists`, `empty`,
`head`, `subsequence` and `codepoints-to-string` read their first argument
as a stream and need no memory for it.

A range `a to b` is not counted through where its bounds say enough:
`count(1 to 3000000000)`, `subsequence(1 to 3000000000, 2147483647)` and
`count` of that subsequence are worked out from the bounds, and a general
comparison of integers with a range, such as `$n = (1 to 1000000000)` or
`$n < (1 to 1000000000)`, compares with the first or last integer only.
Values other than integers are still compared with each integer of the
range.

A filter that runs again and again over the same sequence is answered
from a lookup table. Think of a phone book that is not sorted: finding
one name means reading every line, and finding a hundred names means
reading the book a hundred times. Sorting it once makes each later
search a single look. A query such as

```xquery
declare variable $tracks := //track;
for $a in distinct-values($tracks/artist)
return count($tracks[artist = $a])
```

would compare every track with every artist. The predicate
`artist = $a` has a side that depends only on the track (the key) and a
side that is the same for every track of one filtering (the probe). The
second time the filter runs over the same sequence, the evaluator
computes every item's key once and keeps the items' positions in a hash
table by key; that run and every later one look the probe's values up
in the table. The work then grows with tracks plus artists instead of
tracks times artists: QT3's `itunes` demo, which asks about 280 artists
of 6,600 tracks three times each, went from about 100 seconds to 3.

`urdr_xq_plan::keyed_predicate` decides which predicates qualify: a
general comparison `=` whose key reads the focus but no local variable,
whose probe does not read the focus, and where neither side calls
something with side effects or code the plan cannot see (`fn:trace`,
`fn:random-number-generator`, function items, higher-order functions,
full-text and index scans, updates). Declared functions count by their
bodies and by the functions those call (`urdr_xq_plan::FunctionFacts`,
worked out once for a program).

The evaluator must also know that the sequence is the same one as last
time. For a variable holding at least 16 items that is its storage
(`Sequence::identity`). A function parameter counts when the caller
passes a variable and the parameter's type keeps the value as it is
(see function calls above).

A join is more often written with a path than with a variable:

```xquery
for $p in $d/person
return $d/order[@buyer = $p/@id]
```

Here `$d/order` is evaluated again for every person, and it gives the
same nodes each time, because the only thing it reads, `$d`, does not
change inside the loop. Think of someone who walks to the archive for
the same folder a thousand times: the second time they could have kept
it on the desk. `urdr_xq_plan::repeatable` says which inputs are safe
to keep and what they read: the context item and local variables. An
input qualifies when it has no side effects, does not read the context
position or size, and makes no new nodes (a constructor or
`fn:parse-xml` gives different nodes on every evaluation, and
`is` or `|` would tell a kept one from a new one), in its own code or in
a declared function it calls. Index scans qualify: a host gives a scan
the same nodes each time.

The first time such a filter runs, the evaluator only notes the values
of what its input reads: for the context item and for a variable
holding one node, that node; for a longer sequence, its storage. A
single atomic value is never taken to be the same again. While the
filter runs again with every value the same, the evaluator may evaluate
the input once more, in full, build the table and keep the items that
have a key (the others can never be found). Later runs with the same
values look the probe up and never touch the input. A run with other
values (another `$d`) drops the kept items and starts noting again, so
a path inside a function is indexed for each document the function is
called with in turn.

Building the table reads the whole input, and not every query does
that. `exists($d//order[@buyer = $id])` and `(...)[1]` stop at the
first match, and `(1 to 1000000000)[. = $n][1]` reads only the start of
an input nobody could keep. So the table has to be earned: the plain
runs count how many items of the input they read (for a step, how many
nodes passed its node test), and the table is built only once reading
that many again reaches the end of the input. A join that reads all of
its input each time earns it on the first run and has its table on the
second. Lookups that stop early earn it later, once they have read, all
together, as much as the input holds; until then each try stops at the
count reached so far, and the next waits until the count has doubled,
so the tries never read more than twice what the query read anyway. A
query that only ever reads the start of a long input never builds a
table. The evaluator also gives up, for good, when the first item's key
is not a string, and when the input has more than about four million
items.

Many filtered paths are never asked twice about the same input. In
`$d/order[item/part[@id = $x]]` the inner path starts from another
`order` each time. Noting and comparing its values on every run would
cost such queries a few percent for nothing, so after eight runs in a
row that each found other values, the evaluator stops looking: it lets
8 runs pass, checks two runs against each other, then lets 16 pass, and
so on up to 1,024. As soon as two runs in a row agree it is back to
normal. A path that settles on one input after a long stretch of
changing ones therefore gets its table up to about a thousand runs
late.

The table covers

- a filter over any such input: `($d/order)[@buyer = $id]`,
  `local:orders()[@buyer = $id]`;
- a step with predicates at the end of a path:
  `$d/order[@buyer = $id]`, `//order[@buyer = $id]`. The table is
  built for the first predicate that has a key. Predicates before it
  belong to the kept input, so they may count positions as usual.
  Predicates after it are applied to what the table finds, which is
  only right when they do not count positions: each must give a boolean
  or nodes and not read `fn:position` or `fn:last`. The key must not
  read them either, since a step counts positions within the nodes of
  one context node. A step that fails these is evaluated node by node.

A join written with `where` gets the same treatment, because lowering
moves the condition into the `for` it tests:

```xquery
for $p in $d/person, $o in $d/order
where $o/@buyer = $p/@id
return ...
```

becomes `for $o in ($d/order)[./@buyer = $p/@id]`
(`push_where` in `urdr-xq-plan`). The move is made only where it
cannot change the result: the `where` directly follows the `for`; the
`for` binds nothing but its variable (no `at`, `score`,
`allowing empty` or type); the condition is an `=`, or one operand of a
chain of `and`, with the variable on exactly one side; every mention
of the variable stands where `.` would mean the same item (not inside a
step, a predicate, a `!` or a function item); and neither side reads
the context item of the surrounding expression, which the predicate
would hide. The rest of an `and` stays in the `where`.

With these, the join above over 4,000 by 4,000 nodes takes about 20
milliseconds instead of 22 seconds (28 seconds written with `where`),
and XMark's join of people with closed auctions on a 10 MB document
about 20 milliseconds instead of 8.7 seconds.

The table gives exactly what testing each item gives. It is used only
where `=` compares strings by their characters: every key and probe
value is an `xs:string`, `xs:untypedAtomic` or `xs:anyURI`, the default
collation is the Unicode code point collation, and XPath 1.0
compatibility mode is off. Anything else falls back to testing each
item, which keeps the comparison's own result and errors: a number
among the keys, a probe value that is not a string, a key that raises an
error (it would only have been raised for a non-empty probe), an input
that raises an error when it is read to the end (the query may never
have read that far), or a table that would take the query over its
memory limit. A program keeps at most 32 tables at a time, each counted
against that limit together with the items it keeps.

The namespace axis (XPath only; XQuery has none) gives an element's
namespace nodes: one for each in-scope namespace, plus `xml`, ordered by
prefix. Trees do not store namespace nodes, so
`NodeHandle::namespace_nodes` makes them on demand in a small tree of
their own that points back to the element. Identity and order still
follow the data model. Two namespace nodes made for the same element and
prefix are the same node (`is`, duplicates removal and `fn:generate-id`
agree), the element is their parent, and they sort after the element and
before its attributes and children.
`NodeHandle::declared_namespace_nodes` gives the same nodes without `xml`
in the order the tree lists the namespaces, for `urdr:in-scope-namespaces`
(a sequence that is not in document order). A call of that function
written in the content of an element constructor makes no nodes: the
evaluator is given the prefixes and URIs one at a time
(`NodeHandle::each_declared_namespace`, the pairs of
`declared_namespaces` without the list, where the tree can walk its
bindings: `TreeSource::each_in_scope_namespace`) and adds each binding
where its node would be added, in the same order and with the same
errors. `xsl:copy` is written that way, so copying an
element makes no tree of namespace nodes beside the copy. An element
under construction holds its bindings as pairs of counted strings: a
binding it is given that its parent has, as nearly every binding of a
copied element is, shares the parent's strings, and a child shares the
strings of what it inherits, so such a binding is made once however
many elements have it. The default namespace's node has no
name: `namespace::*` matches it, `namespace::Q{}*` does not. The
`ancestor`, `following` and `preceding` axes from a namespace node go
through its element.

The reverse axes give their nodes nearest first, one at a time where the
tree allows it. A parsed or constructed tree keeps its nodes in document
order, so it can step back to the node before
(`TreeSource::previous_in_order`, with `links_backward` true):
`preceding::pb[1]` then reads back only to the nearest `pb`, and
`preceding-sibling::*[1]` only to the sibling before, however long the
document. A tree without backward links reads a parent's children from
the first to find the siblings before a node, and `preceding` reads each
earlier sibling's subtree only when the axis reaches it.

The `descendant` and `descendant-or-self` axes do not walk a parsed or
constructed tree either, nor a stored document. Its nodes are one table
in document order
([parser](../xml/parser.md#in-memory-trees-tree-module-p1-01),
[node store](../storage/nodestore.md#reading-for-queries)), so what
lies below a node is the table from that node to its last descendant,
and the tree reads through it for the next node the step selects
(`TreeSource::next_below`, with `scans` true): a node of one kind (`*`,
`text()`, `comment()`, `processing-instruction()`, `node()`), a
processing instruction by its target, or an element by its name, its
namespace or its local name. Going from node to node instead takes a
call for the first child, the next sibling or the parent of each node,
and two more for its kind and its name, whether or not the step selects
it. The evaluator asks for one node at a time, so `(//v)[2]` and
`exists(//v)` still stop at the node that decides, and predicates count
as before. The tree reads at most 1,024 nodes for one question and says
where it stopped, which is where the step checks the interrupt between
two nodes that are far apart. Every other test (an attribute, a schema
type, `document-node()`), every other axis and every other tree, such
as a typed or validated one, is walked from node to node. A stored
document still answers `//name` from its path index where a query lets
it, without being read whole.

Navigation calls `TreeSource` methods, which never wait for storage: a
stored document is opened (asynchronously) before the query runs, and the
query then walks it in memory (maintainer's decision, Phase 1).

Comparisons follow XPath 3.1. Text from documents is untyped: compared
with a number it is read as a number (`<n>10</n> > 9` is true), compared
with a string it is compared as a string. String comparison uses Unicode
code points until collations land (P1-06).

Errors carry W3C codes and the source span of the expression that raised
them (`XPDY0002` absent context item, `XPTY0019` and `XPTY0020` for
non-nodes in paths, `XPTY0004` for incomparable values, `FORG0006` for
an undefined effective boolean value, and so on). A last path step that
returns both nodes and other items raises `XPTY0018`, unless the path is
itself the left side of another `/`: then it raises `XPTY0019`, the error
that `/` would raise for those items anyway.
