# Partial reads of index hits

Taken on 20 Nov 2026 by the maintainer, for the performance work after
the first comparison with BaseX and eXist-db (decision
`database-comparison`). Follows up decision `collection-reads`, which
left partial reads for later.

A document that a query reads only because an index scan found nodes in
it is read in part: each found node's subtree, and its ancestors with
their attributes (`NodeStore::read_partial`, decision 61). This happens
only when the engine can show that the query never looks anywhere else:
every axis step in the whole query goes down (child, descendant,
attribute, self, descendant-or-self), there is no `/` root expression,
no function item, inline function, partial application, dynamic call or
user function, and no call of `fn:root`, `fn:id`, `fn:idref`,
`fn:element-with-id`, `fn:lang`, `fn:path`, `fn:innermost`,
`fn:outermost`, `fn:transform`, `fn:load-xquery-module`,
`fn:function-lookup` or `fn:apply`. A document the query also names
whole (`fn:doc`, or `fn:collection` outside a scan) is read whole.
Otherwise documents are read whole, as before.

Chosen over decoding faster only (no risk, but each lookup keeps paying
for the whole document: about 4 ms for a 15,000-node dictionary file)
and over partial reads for every scan (fastest, but a query that steps
to a sibling or a parent of a found node would silently get wrong
answers). The check is deliberately strict: a query it turns away still
gives the right answer, only more slowly.

At 100 MB in the comparison, `path` p99 went from about 10 to 4.5 ms and
`fetch` from about 9.7 to 4.0 ms.

Updated on 21 Nov 2026 by the maintainer: calls of functions the query
declares no longer turn partial reads off. Their bodies are part of the
query plan, so the same check runs over them, and a body that steps up,
sideways or to the root still turns partial reads off for the whole
query. A call of an external function, whose body the plan does not
show, still does. In the comparison's phrase lookup, which declares a
helper function to strip punctuation, the slowest phrase went from
2.5 s to 0.33 s.

Fixed on 23 Nov 2026 (bug fix, no change to the decision): a query that
changes stored nodes in place (`insert`, `delete`, `replace`, `rename`
or `invoke updating`, outside the `modify` clause of a `copy … modify`
or `transform with`) reads its documents whole. The new version of a
changed document is built from the tree the query read, so an update
whose targets an index scan found used to save only the parts a partial
read kept, losing the rest of the document. Changes to copies keep
partial reads, since their targets are copies of whole subtrees. As a
second guard, the engine refuses with `urdr:NIMP0001`, and changes
nothing, should a change to a document read in part ever reach it.

**Many hits (2026-11-23).** A document with more than 24 scan hits is
read whole even when the query stays inside its hits. Reading in part
checks each record it reads against each hit, so with many hits it is
slower than reading the document whole: on documents of 100 entries,
11 hits read in part about 2.5 times faster than whole, 100 hits about
3.5 times slower. `PARTIAL_READ_MAX_HITS` in `urdr-engine` holds the
limit.

Fixed on 24 Nov 2026 (bug fix, no change to the decision): the query
memory limit (decision 64) counts a document read in part as 8 KB per
hit, about two node store chunks, up to its whole size, instead of
always its whole size. At 1 GB in the comparison, a lemma prefix with
hits in most of the 5,800 files (`rid`) failed with `urdr:LIMT0001`,
because its documents together took 1.19 GB, although the query read a
few kilobytes of each.

**Updates read in part too (2026-12-29).** Decision `edit-reads`
replaces the rule of 23 Nov: a query that changes stored nodes in place
reads its documents around the nodes it changes, under the same check.

**Paths from the root (2026-12-29, bug fix, no change to the decision).**
A path that starts with `/` or `//` looks at the whole document it is
asked in, so it turns partial reads off, as the decision says. The check
missed those the plan makes an index scan of, which is most of them:
`doc("d/c/x")//e[@id = "5"]/count(//k)` counted only the `k` elements in
the entry found. Such a query now reads the document whole, and so does
one that hands a found node to `xpath:evaluate`, which may run any path,
or to a `validate:` function, since Schematron rules and the paths in a
report see the whole document. Only a path asked of the context document
does not count: that is another document, or the index answers for it
(decision `context-reads`).
