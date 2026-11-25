# What a folder import stores, and where

Taken on 23 Nov 2026 with the maintainer, for item 7 of the audit of
features only some tools can reach (folder import in the TypeScript client
and Studio).

A folder import stores the folder's contents in the collection it is given:
the folder's own name is not used, and each sub-folder becomes a
sub-collection of the same name. Studio's **Upload folder** works the same
way in the open collection, as `urdr import` and `\import` do, so it is
offered only inside a collection.

It stores the files Studio's Upload takes: XML documents, schemas (`.xsd`,
`.rng`, `.sch`) and XSLT stylesheets (`.xsl`, `.xslt`) as XML, and XQuery
and XPath files (`.xq`, `.xqy`, `.xquery`, `.xql`, `.xqm`, `.xpath`, `.xp`)
byte for byte as binary resources (decision `binary-store`). Other files
are skipped and reported. Every tool should give the same result from the
same folder, so the shell (`urdr import`, `\import`), the Rust client,
the engine's `Session::import`, the TypeScript client and Studio all use
this list.

Decision `import-all-files` adds an option that stores the other files
too, byte for byte, and skips eXist-db's backup descriptors.

Chosen over a new collection named after the folder, which is what
uploading a folder does in file managers but differs from the shell, and
over storing only `.xml` files, which would skip the schemas and queries
that often sit beside the documents.
