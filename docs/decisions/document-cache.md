# Read documents are kept between requests

Taken on 26 Nov 2026 by the maintainer, for the comparison of
transformations of stored documents with BaseX and Saxon (work package
X-02).

**Choice.** The engine keeps the trees of the documents its last requests
read whole, up to 256 MiB for all databases together
(`[storage] document_cache` in `urdr.toml`, `--document-cache`,
`OpenOptions::document_cache_bytes`; 0 keeps none). A query or a
transformation that needs a whole document found there does not fetch
its chunks and decode them again. The tree used longest ago goes first;
a tree is counted as the document's stored size plus 64 bytes for each
node.

**What a kept tree is known by.** The database's incarnation and the
document's version (decision `document-versions`), as compiled schemas
already know their documents (`schema_cache.rs`): the catalog never gives a
version to other content, a document stored again or edited gets a new one,
and a database dropped and created again has another incarnation. Nothing is
told to the cache when a document changes; the new version is not found
there and is read. A renamed document keeps its version, so the tree's
document URI is compared too. A compaction copies records as they are and leaves the kept trees
right.

**What stays as it was.**

- The nodes a request sees. A request does not use the kept tree itself
  but the same document as a tree of its own (`StoredDocument::again`,
  which shares what was read and copies nothing), made together with the
  trees of the documents it reads now, in path order. So the documents of
  one request stand in path order whichever of them were kept, a document
  is one node throughout a request, and two requests share no node.
- Permissions. The cache is asked only for a document the request's own
  read has found in the catalog, in its own snapshot, in a collection its
  user may read. A user who may not read a document gets `FODC0002` or
  `urdr:PERM0001` as before, kept or not.
- Transactions. Nothing read inside an open transaction is taken from the
  cache or kept: a transaction may hold content nobody else sees.
- Partial reads for index hits (decision `partial-reads`) and streamed
  transformations read as before and keep nothing.
- The query memory limit counts the documents a request reads by their
  stored size, kept or not.

**What it costs.** Memory: a kept 20 MB document takes about 40 MB (a TEI
text of 270,000 nodes) to 135 MB (a dictionary of 1.7 million nodes).
Trees a running request holds stay alive after the cache dropped them.
The cache is lost on restart.

**Alternative.** Not keeping them: every request pays the read. Measured
on stored 20 MB documents, warm, a transformation asked for over HTTP:

| Stylesheet | Read every time | Kept |
| --- | ---: | ---: |
| `templates` | 0.59 s | 0.50 s |
| `keys` | 0.58 s | 0.44 s |
| `identity` | 0.95 s | 0.76 s |
| `number` | 0.91 s | 0.85 s |
| `group` | 1.56 s | 1.44 s |
| `sort` | 2.07 s | 1.87 s |

`count(doc(...)//text())` on the TEI text goes from 97 ms to 27 ms.
