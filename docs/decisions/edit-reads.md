# An edit reads only what is around the nodes it changes

Taken on 29 Dec 2026, for faster small edits to large documents (issue #633, work package U-10). Martin chose to go all four steps (U-D11); this is how the third one works.

**Before.** An update query read each document it changes whole, because the new version is made from the tree the query read (a bug fix of 23 Nov 2026 in decision `partial-reads`). After U-08, which writes only what changed, reading, copying and comparing the document was nearly all that was left: about 1.8 s for 20 MB.

**Now.** When an index finds the nodes a query works on and the query provably looks nowhere else (the check of decision `partial-reads`), it reads for each of them:

- the node with its subtree;
- the elements above it, with their attributes;
- its neighbours, up to and with the next element on each side, of which only the element itself.

The neighbours are there because an edit beside a node looks at them. A new node's label lies between theirs, and when a node between two texts goes, the texts become one. The query's changes are then made, compared (decision `partial-writes`) and saved as before, only on that part of the document.

**The indexes say how much they need.** What an index holds of an element can depend on all of its content: its value, or a range index's key. Before anything is written, the catalog looks at the elements above the changes. An element that only wraps others has no value of its own in the value index, and the index itself says which do. Any other one, and one a range index has an entry for, is read whole first. For a full-text index, the units whose words may change are read whole (decision `unit-numbers`). For keys that look outside their node, and for changed namespace declarations, the document is.

**Read whole as before** are: a document with more than 24 found nodes; one the query also names whole, as its context document or by `doc()` outside an index scan; one of which more than a quarter would be read, which includes every small one; one whose document element is found; and all documents of a query with `declare revalidation strict` or `lax`, which checks the whole new version.

**Two guards.** The save still refuses with `urdr:TXN0001` when the document is not the version the query read. And an edit that would write a node whose place is taken by one it did not read is refused as damage, and nothing is written: labels between known neighbours cannot collide, so this never happens unless something is wrong.

**Tested against reading whole.** Random updates run twice, once as they are and once in a form that has the document read whole. Both must leave the same text or give the same error, and every index must match its documents.

**Chosen over** loading parts of a document while the query walks it (every step of a query could then wait for the disk, which decision 61 ruled out), and over working out the new index entries from the query's instructions (decision `partial-writes` says why not).

**The context document** was still read whole at first. Since the same day, a query that finds its nodes in it (`//entry[@id = 'e5']` with the document as context) reads it in part too (decision `context-reads`).
