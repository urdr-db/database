# `xsl:strip-space` holds for the documents a stylesheet reads

Taken on 26 Nov 2026, from the maintainer's answer on a decision card
("Yes, strip them as the spec says").

- **Choice.** In the server and in the offline transformer, a document
  a stylesheet reads with `doc()`, `document()`, `collection()`,
  `xsl:source-document` or `xsl:merge-source` follows the stylesheet's
  `xsl:strip-space` and `xsl:preserve-space` declarations, as the
  source document does. Before, only the source document did.
- **What the Recommendation says.** Section 4.3: "the term source tree
  means the document containing the global context item if it is a
  node, any documents containing nodes present in the initial match
  selection, any document returned by the functions `document`, `doc`,
  or `collection`, and any document read using `xsl:source-document`."
  Whitespace stripping applies to each of them. Documents passed as
  parameters and trees made by `parse-xml` are not source trees and
  are not stripped. Saxon strips what the functions return too.
- **Stored documents are not changed.** They keep every character
  (invariant 21). When the stylesheet declares stripping, each stored
  document it reads is built a second time in memory, without the
  whitespace text nodes its rules strip, and the stylesheet sees that
  copy (`urdr_xslt::rebuild_documents`). One URI still names one node
  for the whole transformation. A stylesheet that declares no stripping
  reads the stored documents as they are and pays nothing.
- **Cost.** One serialization and one parse for each document read, and
  the copy counts toward the memory limit of the request
  (`urdr:LIMT0001` past it).
- **What a copy keeps.** The document's content, base URI and document
  URI. It is a second tree, so `doc($u) is $n` is false for a node `$n`
  the stylesheet got another way, such as a parameter or, for the
  document it also reads as its source, the context item. A node of a
  collection that is not a document node is given as it is.
- **Packages.** The code of a used package reads with the rules of its
  package (section 4.3; `TransformOptions::package_documents`), so the
  server builds one copy for each set of rules that reads a document.
- **Queries and `fn:transform`.** A query's own `fn:doc` is not
  affected. A stylesheet run with `fn:transform` reads stored documents
  as one run with the `Transform` request does.
- **Offline.** The offline transformer has its documents as text and
  parses them with the rules (`urdr_xslt::parse_source`), which also
  leaves out whitespace in elements a DTD declares with element
  content, as for its source (decision
  [`source-element-content`](source-element-content.md)).
- Rejected: leaving it as it was. It is cheaper, but `position()`,
  `count(node())` and `xsl:number` then give other answers on the
  server than in Saxon for the same stylesheet and files, and a
  stylesheet gets its lookup documents with whitespace it declared
  away.
