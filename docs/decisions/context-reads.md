# A context document is read for the scans over it

Taken on 29 Dec 2026, after issue #633. Martin asked for the last gap that decision `edit-reads` left: an update that finds its nodes through the context document.

**Before.** A query can come with a *context document*, and then says `//entry[@id = "e5"]` where it would otherwise say `doc("d/c/x.xml")//entry[@id = "e5"]`. That document was read whole before anything of the query was looked at. For 20 MB that took about two seconds, also when an index found the one entry the query wanted, and even when the query never looked at the document.

**Now.** It is read in part, as a document named with `doc()` is, when both hold:

- The query looks at it only through paths from the root that an index answers. The context item itself (`.`), a path that starts at it (`entry/lemma`), or a declared type for it needs the whole document.
- From the nodes found, the query goes nowhere else (the check of decision `partial-reads`).

For an update, what is around those nodes is read too (decision `edit-reads`). A query that uses nothing of its context document gets the document node alone.

**The plan is asked, not the text.** `context_use` in `urdr-xq-plan` follows which context item each part of the query is run with: steps, predicates and `!` give their right side a new one, functions have none, global variables have the query's own. When in doubt it says that the document is looked at, and it is read whole.

**Every scan needs an answer.** A scan the index has no answer for walks the document instead. So after the index has been asked, each scan the query would ask for is checked, and one without an answer has the document read whole.

**A small one is still read whole** by a query that changes nothing: below 256 KB that takes a few milliseconds, and the document is kept for the next query, which often has the same context document. A larger one that is kept already is used as it is.

**Measured** on a 20 MB document as the context, one entry found by its `xml:id`: a change of one attribute takes 7 ms instead of 2 seconds, and the first search 26 ms instead of 380. Searches that repeat take 1 to 4 ms either way.

**Stylesheets are not touched:** the source document of a transformation is read whole or streamed.

**Tested against reading whole.** The random updates of decision `edit-reads` now find half of their nodes through the context document. Queries of many shapes are asked twice, once as they are and once in a form that has the document read whole, and must answer the same.

**Chosen over** rewriting such queries to name the document with `doc()`. That needs the same check of who has which context item, and `base-uri(.)` or `.` would still need the document.
