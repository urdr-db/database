# Studio runs stylesheets offline with Urdr's own XSLT processor, in the validators' WebAssembly module

Taken on 26 Nov 2026 by Martin, for track ST. Extends decision
`offline-validation`.

Urðr Studio runs an XSLT stylesheet with no server, as it already checks
documents: the offline app, and a project's stylesheet tab while Studio
is not logged in. It runs the engine's own XSLT 3.0 processor
(`urdr-xslt`), compiled into the same WebAssembly module as the
validators (`urdr-validate-wasm`), so a stylesheet gives the same
outputs, messages and error codes online and offline. A logged-in Studio
still asks the server, which also reads stored documents, collections
and packages.

- **Nothing duplicated.** The browser runs `urdr_xslt::read_stylesheet`,
  `prepare`, `run` and `parse_source` as the server does. What every host
  does around them (reading `Q{uri}local` names and the initial template
  or mode, the code and message of an error, the texts of messages, an
  output's method and media type) moved from `urdr-engine` into
  `urdr_xslt::host`, which both use. A parity test runs the same
  stylesheets both ways.
- **Where files come from.** Included and imported modules and `fn:doc`
  documents come from the open project. As for schemas, a run is a
  conversation: one that needed a file it was not given fails and lists
  it, and the caller fetches it and runs again.
- **What differs offline.** No databases, so `fn:collection` finds
  nothing and `xsl:use-package` finds no package; the source is not
  streamed; the caller gives the current date and time, since WebAssembly
  without an operating system has no clock; the caller stops a run that
  takes too long by ending its worker.
- **Size.** With the XSLT processor the module is 7.7 MiB, 2.7 MiB
  compressed, inside the 3 MiB budget CI checks. Martin agreed to raise
  the budget to 3.5 MiB should one module outgrow it.

Options considered:

- **A second module only for XSLT**: validation stays at 2.8 MiB, but
  the XPath engine is in both, so the first offline run downloads about
  as much again, and a new crate joins `layers.txt`.
- **Only the server**: no offline runs, as before.
