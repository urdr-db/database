# An edited document keeps its ID; its version is a number beside it

Taken on 29 Dec 2026 by Martin, for faster small edits to large documents (issue #633, work package U-07).

**Before.** A document's catalog ID was also its version: every change stored the document under a new ID. All that names a document names it by ID: the keys of its chunks, and every entry it has in the path, value, range and full-text indexes. So changing one attribute of a 20 MB document wrote all of its chunks and all of its index entries again.

**Now.** The catalog keeps two numbers for each document:

- its **ID**, which names it in the node store and the indexes. An update query keeps it. A rename or a move keeps it, as before. Storing the document whole (`StoreDocument`, `fn:put`) still gives it a new one, as nothing of the old content is kept then.
- its **version**, which names its content. Every change gives it a number that no content of the database had before, from the same counter as the IDs. The version tokens of decision `conditional-store` are made from it, and keep all they promise.

Whatever asked "is this still the same content?" now compares versions: the conflict check of an update query, `expected_version`, the document cache, the schema and module caches, and the check that no document changed while indexes were built. Whatever asks "where is it stored?" uses the ID, in the snapshot the request reads.

An inserted node's label ends with the version that made it, where it ended with the ID before (U-D5), so a deleted node's label is still never made again.

This alone makes no edit faster. It is what lets the next packages leave the chunks and entries that did not change where they are.

**Chosen over** keeping one number and pointing index entries at a second, stable one through a table (every index lookup would pay for the detour), and over keeping the version only in the token's text (a crash or a restore could then give a token twice).

**The format changes.** A document's catalog entry gets its version, 8 bytes more, so the data format goes from 1 to 2 (decision `format-upgrade`). `urdr upgrade` converts a database once: each document gets its ID as its version, so tokens clients hold stay good. Martin chose this over converting each document when it is next changed: then two formats would live side by side for good, and every later change to the storage would have to handle both.

**Backups made before the upgrade** are in the old format. Restoring one converts the restored copy, by the same steps, before it becomes a database; the backup stays as it is. Without this, no backup from before an upgrade could be restored with `\restore`. It needs free disk space for a second copy while it runs.
