# Import keeps other files only when asked

Taken on 25 Nov 2026 with the maintainer, for moving digital editions
from eXist-db and BaseX, whose collections hold facsimile images, PDFs
and other files beside the TEI documents.

A folder import still stores only XML documents, schemas, stylesheets
and query files by default (decision `folder-import`). Asked to, with
`urdr import --all`, `\import ... --all`, `ImportFiles::All` in the Rust
client and the engine, and `all: true` in the TypeScript client, it
stores every other file byte for byte as a binary resource (decision
`binary-store`). Hidden files and folders (names starting with `.`) and
the `Thumbs.db` and `desktop.ini` files Windows leaves are skipped even
then. Without the option, `urdr import` notes on standard error that it
skipped files the option would have kept. Studio's **Upload folder**
gets the same choice.

Every import skips the `__contents__.xml` descriptor eXist-db writes into
each folder of a backup, recognised by its name and eXist-db's namespace
in its first kilobyte, so a backup imports without deleting them first.
A file of that name without the namespace is stored as usual.

Chosen over keeping everything by default, which loses nothing in a
migration but also loads build output, editor backups and large media
into the database, and changes what running an earlier import again
stores. A skipped file is listed in the report and easy to add; unwanted
files spread over many collections are harder to clean up. BaseX also
parses only XML unless told to add raw files.
