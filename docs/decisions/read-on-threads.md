# The server reads large documents on several threads

Taken on 28 Nov 2026 by Martin, on a decision card ("Yes, within both
limits"), after the reader of `urdr-xml-parse` learned to read one
document in parts side by side (`divide` module, work package X-02) and
the XSLT runner used it for its source.

**Choice.** The server uses that reader too, wherever a query or a
transformation has it parse a document from text:

- a file or a fetched document a query reads with `fn:doc` or
  `fn:doc-available` (`file:`, `https:`, `http:`);
- the source of a transformation sent with the request, and a stored
  source read again with the stylesheet's `xsl:strip-space` rules.

Stored documents are not parsed when a query reads them, so nothing
changes for them, nor for imports.

The threads of a read are counted as the threads of a loop are (decision
`query-cores`): a read inside a run takes no more than the run may still
start under its own number, and no more than the server's count for all
queries leaves free (`urdr_xq_exec::lend_threads`); the source of a
transformation, read before its run begins, takes them from the
server's count and no more than the request's cores less one
(`SharedCores::lend`). A read never waits for a thread, takes only as
many as a document of its length can use (one for each 256 KiB), and
gives them back when the document is read. With none to take it reads
on the one thread. One core pays nothing: below two threads and below
half a megabyte the single reader reads as before.

The result is the same on every number of threads: the tree is the one
the single reader builds, node for node, and a document that is not
well-formed is refused with the single reader's error.

**What it costs.**

- New parsing code meets input the server does not trust: files of the
  opened folders and documents fetched from opened hosts. It is safe
  Rust, each part is read under the reader's limits, and nothing of a
  division is used unless every part began where the part before it
  ended with the very elements open that part left open; anything else
  is read again by the single reader. A document written to defeat the
  division costs one more reading of it.
- More memory while a large document is read: each part holds its table
  of nodes until the tables are joined. Reading a 20 MB document on
  four threads peaked at 171 MB instead of 107 MB. The query's memory
  limit does not see this, as it did not see the reader's working
  memory before: a file counts by its size.
