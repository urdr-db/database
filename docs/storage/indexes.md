# Indexes (`urdr-index`, P1-14)

## Path summary and path index (P1-14a, always on)

**What it is.** A *path summary* lists every distinct route from the
document node down to an element or attribute, such as
`TEI/text/body/entry/@num`, and gives each a small number, its path ID.
The *path index* files every element and attribute under its path ID. A
query whose path is known reads exactly the nodes it needs instead of
walking whole documents.

**Name lookups** (`//lemma`) do not have their own index (decision 41,
Martin's choice): the summary is small and held in memory, so the index
finds every path ending in `lemma` and merges their entry lists. This
keeps one index entry per node instead of two.

Names match on namespace URI and local name, never on the prefix
(invariant 22).

| Tree | Key | Value |
| --- | --- | --- |
| `idx.paths` (not versioned) | `i` + path ID | parent path ID, kind, URI, local name |
| | `p` + parent path ID + kind + URI + local name | path ID |
| `idx.path` (versioned) | path ID (4) + document ID (8) + ORDPATH label | empty |

The summary only grows, like the name dictionary: a path added by a
transaction that aborts stays, with no entries. Its entry is logged before
any entry that uses it can commit. Path ID 0 is the document node.

Entries are versioned (`urdr-txn`), and the catalog adds and removes them
in the same transaction as the document (invariant 9), so every snapshot
sees an index that matches its data.

**API.** `PathIndex::find(snapshot, steps, doc)` takes a path of `/` and
`//` steps with name tests (wildcards allowed) and returns postings
(document ID and label) in document order; `match_paths` and `lookup`
split this into the summary step and the read. Wiring it into the planner
as an index rule (P1-02) is the next step.

**Tests.** `crates/urdr-catalog/tests/path_index.rs` stores, replaces and
deletes random documents in random transactions, some aborted, and after
each step checks that every path's entries and two name queries equal a
full scan of the stored documents, for the current snapshot and every
older one.

## Still to come

- P1-14b: the automatic path-value index (exact and accent-folded keys,
  opt-out per collection). Folded keys come from `urdr_collation::fold`
  and sort keys from `Collation::sort_key`; see `docs/query/collations.md`.
- P1-14c: declared range indexes.
- Online builds for existing collections, and `EXPLAIN` showing an index
  for every dictionary query.
