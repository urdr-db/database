# An edit writes only what it changes

Taken on 29 Dec 2026, for faster small edits to large documents (issue #633, work package U-08). Martin chose to go all four steps (U-D11); this is how the second one works.

**Before.** An update query stored the whole document again: every chunk, and every entry in the path, value, range and full-text indexes was deleted and written anew. For a 20 MB document that took seconds, however small the change.

**Now.** The node store compares the new version with the old one, record by record, and writes only the chunks holding records that differ. The indexes take the nodes that differ and work out which entries can depend on them: the node itself, the elements around it (their string value holds its text) and, below an element with a new name, everything (its path changed). For those nodes alone the entry is made from both versions, and written only if it is not the same.

**The versions are compared, not the update's instructions.** The list of changes an update query makes would name the changed nodes for less work. But every mistake in reading that list would leave the document or an index wrong, silently. The comparison sees what is different whatever made it so, and `urdr check` (decision `index-check`) holds the result against a build from nothing. A later step (U-10) may narrow which part of a document is compared, not how.

**Lists and chunks may be cut anywhere.** An index entry holds many nodes in a list, and a chunk many records. Until now where they began followed from the document alone, so removing a document worked out every key without looking. After an edit it depends on the edits before. So removal now looks lists up by what they are filed under. Rewriting a document's lists as a fresh store would cut them, chosen against, makes the first insertion move every list after it.

**When much changes, everything is written.** If more than half of a document's chunks hold a change, the document is stored whole, which also cuts its chunks evenly again.

**Full-text entries** are left alone when the change cannot alter the words of a unit: attributes other than `xml:lang` and `break`, comments, processing instructions. Any other change redid the document's entries whole, because they numbered the document's units in order; since U-11 it changes only the entries of the units it touches (decision `unit-numbers`).

**Not a new format.** What is stored has the same layout as before; only where lists and chunks begin is freer. But a build from before this work would not find every list of an edited document when it removes it. Such a build cannot open the database: data format 2 (decision `document-versions`) comes in the same release.
