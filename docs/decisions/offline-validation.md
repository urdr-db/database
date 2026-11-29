# Studio validates documents offline with Urdr's own validators, compiled to WebAssembly

Taken on 24 Nov 2026 by Martin, for track ST. Updates decision
`studio-projects`, where the offline app's schema checks waited for a
login.

Urðr Studio checks a document against its schemas with no server: the
offline app, and any Studio not logged in. It runs the server's own
validators (XML Schema 1.1, RELAX NG, Schematron and DTD) compiled to
WebAssembly, so a document passes or fails the same way online and
offline. A logged-in Studio still asks the server, which also sees
schemas stored in the database and on the listed schema sites.

- **Same engine, same rules.** The rules for which hints a document gives,
  in which order they run and how issues are written moved from
  `urdr-engine` into `urdr_xml_validate::check`, used by both the server
  and the new crate `urdr-validate-wasm` (layer 6). Schematron rules and
  XSD 1.1 assertions are XPath, so the module includes the engine's XPath
  (`urdr-xq-exec`). A parity test checks the same documents both ways.
- **Size.** About 5 MiB, 1.9 MiB compressed, loaded only when a document
  first needs a check and kept by the offline app after that. CI fails
  when it grows past 3 MiB compressed. On 29 Nov 2026 the crates a check
  spends its time in (`urdr-xml-validate`, `urdr-xq-exec`, `urdr-xdm`)
  were built for speed rather than size: a 5 MB TEI check against
  tei_all takes 1.4 s instead of 2.1 s, and the module grew from 2.8 to
  3.3 MiB compressed. The budget rose to 3.5 MiB, as Martin had agreed in
  `offline-transform`.
- **Where schemas come from.** A matching file in the open project first,
  then a download over https in the browser, kept for later. The check is
  a conversation: it lists the addresses it needed and was not given, the
  caller fetches them and checks again.
- **wasm-bindgen.** The JavaScript glue is written by `wasm-bindgen`, the
  usual tool, pinned to one version that `wasm-bindgen-cli` must match
  (`cargo xtask build-wasm`). Its generated export glue is unsafe code, so
  `urdr-validate-wasm` is on the `unsafe` list in `layers.txt`; the crate
  has no unsafe blocks of its own.

Options considered:

- **Only RELAX NG, XSD and DTD in WebAssembly**, about 0.8 MiB compressed,
  but without Schematron, which TEI relies on.
- **JavaScript libraries** (salve, xmllint compiled from libxml2, SaxonJS
  for Schematron): no Rust build for Studio, but results that differ from
  the server's, no XSD 1.1, and a Schematron engine that is not open
  source.
- **Rewriting the hint rules in TypeScript** instead of sharing them: no
  core change, but two copies that drift apart.
- **Hand-written exports** instead of `wasm-bindgen`: no dependency, but
  each new function needs its own copying code; the query parser planned
  for the browser (decision `live-query-check`) would pay for the tool.
