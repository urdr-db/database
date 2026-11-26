# Track: Urðr Studio

Urðr Studio is a web client for administering Urdr and trying XQuery and XPath interactively. It runs in a browser, served from a container, and talks to the server over the Ratatoskr protocol's WebSocket transport (spec/protocol §1) through the TypeScript client `@urdr/client`. The desktop app (ST-15, `clients/desktop`) wraps the same UI.

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| ST-D1 | What Studio is built with | Decided (decision `studio-client`): a TypeScript web app on `@urdr/client` over WebSocket, with CodeMirror for the editor |
| ST-D2 | How clients list databases, collections and documents | Decided (decision `listing-requests`): `ListDatabases` and `ListCollection` requests in the protocol |
| ST-D3 | What the first version covers | Decided: the query workbench and the database browser; admin screens follow |
| ST-D4 | How Studio looks | Decided (decision `studio-design`): the design language in `docs/studio/design.md` |
| ST-D5 | Which theme Studio opens in | Open: follow the system setting is recommended |
| ST-D6 | How Studio shows the server's own log | Decided (decision `server-log`): the server keeps its newest requests in memory, and in a file if asked; administrators read them with `ReadServerLog` |
| ST-D7 | How Studio checks XML while editing | Decided (21 Nov 2026): well-formedness in the browser as the user types; schema validation through a new `Validate` request to the server (ST-08 part 2, needs review), not a copy of the validator in the browser and not only when a store is refused |
| ST-D8 | Where documents are edited | Decided (21 Nov 2026): in document tabs of the query workbench, opened from Browse's "Edit as XML", beside the query tabs |
| ST-D9 | What Run does with an update query outside a transaction | Decided (22 Nov 2026): save at once and show how many documents changed, as the shell and HTTP API do; a transaction is one click away for trying changes first. The other option, always running in a transaction and asking Commit or Roll back, needs a database named before every run |
| ST-D10 | Where an open transaction lives | Decided (22 Nov 2026): in one query tab, marked on the tab, rolled back when the tab closes. The other option, one transaction for all of Studio, lets other tabs silently see changes that are not saved |
| ST-D12 | How the editor shows suggestions | Decided (23 Nov 2026): a drop-down of what fits at the cursor, with the highlighted entry previewed as ghost text after the cursor; Enter or Tab takes it. The others were the drop-down alone, and ghost text alone, which shows only one of many fitting names |
| ST-D13 | Where document tabs get element and attribute names | Decided (23 Nov 2026): a schema outline from the server (ST-11 part 2, needs review), one answer per tab, with the names the document already uses as the fallback. The others were the document's names only, asking the server at each cursor (a round trip per suggestion), and reading the schema in the browser (a second copy of the schema code, as ST-D7 turned down) |
| ST-D14 | Whether the editor takes keys the browser also uses | Decided (23 Nov 2026): while the editor has focus, VS Code's keys win (Ctrl/⌘ D, E, F, G, H, L); elsewhere the browser keeps them. The other option, other keys for those actions, keeps every browser shortcut but not VS Code's muscle memory |
| ST-D15 | Where users' own working files live | Decided (decision `studio-projects`): in projects in the browser's IndexedDB, or in a folder on disk where the browser offers it, with zip export and import. The others were browser storage alone (lost when the browser is cleared), a database the user picks (the drafts sit in the database) and a separate store on the server (new server code) |
| ST-D16 | How a project file is saved to the database | Decided (decision `studio-projects`): a file can be linked to a stored document, and Save to database stores it with the version last read, so others' changes are never overwritten silently. The others were a one-off copy with a target picked each time, and publishing a whole project in one transaction (can come later) |
| ST-D17 | What a project holds | Decided (decision `studio-projects`): a folder tree of the user's files, plus bookmarks to databases, collections and documents. The others were files only, and a project that mirrors one database |
| ST-D18 | How projects are shared | Decided (decision `studio-projects`): projects are personal, shared as zip files or a folder on disk. Live sharing needs a server-side store |
| ST-D19 | How projects behave offline | Decided (decision `studio-projects`): a project's own files work offline; database items are read live, with no offline copy and no background sync |
| ST-D20 | How far projects reach | Decided (decision `studio-projects`): Studio code only, no protocol, server, engine or storage change. Extending the server for Studio may be proposed, but always needs Martin's review |
| ST-D21 | Whose projects they are on a shared browser | Decided (decision `studio-projects`): the browser profile's. Per server and user was turned down: it would only filter, not protect, and offline no user is known |
| ST-D22 | When Studio opens projects without a login | Decided (decision `studio-projects`): only in a separate offline build; a Studio served by a server always asks for a login first. The others were offering it whenever no server answers, and always |
| ST-D23 | What open tabs do when the user switches projects | Decided (23 Nov 2026, decision `studio-projects`): each project keeps its own tabs; plain queries live in a scratch space with no project open. The others were one shared set of tabs (files of two projects side by side) and closing the old project's tabs (the user loses their place) |
| ST-D24 | How people install the offline Studio | Decided (23 Nov 2026, decision `studio-projects`): an installable web app from its own site (or a release zip), connecting to each server that lists its address with `--allow-origin`. The others were the web app served by each server (one app and one set of projects per server) and a desktop app wrapper (new dependencies, builds and signing per system); the desktop app is ST-15, after v0.3.0 |
| ST-D25 | What a file is after a rename to another extension | Decided (23 Nov 2026, decision `studio-projects`): its kind follows the extension, its open tab switches editor and its text stays; Studio warns while the text plainly does not fit. Sniffing the kind from the text and refusing such renames were turned down |
| ST-D26 | How the offline web Studio is shipped | Decided (24 Nov 2026, Martin): a release zip only, `urdr-studio-app-VERSION.zip`; whoever wants it on a site publishes it there. A hosted site (one address to install from and list with `--allow-origin`; GitHub Pages on a private repository needs a paid plan) and dropping the web build for the desktop app were the others |
| ST-D27 | What the desktop app is built with | Decided (24 Nov 2026, Martin): Tauri, a Rust program around the system's web view (about 10 MB). Electron (the same Chromium everywhere, but about 150 MB and a Node.js side to secure) was the other |
| ST-D28 | How the desktop app connects to servers | Recommended, awaiting Martin: from the app's Rust code, which sends no `Origin` header, so any server works unchanged with no `--allow-origin`; Studio and the TypeScript client get a pluggable socket (`openSocket`), and no server or protocol change. The other is the web view's own WebSocket, which needs every server to list the app's origin (`tauri://localhost`, `http://tauri.localhost` on Windows) and cannot accept self-signed certificates |
| ST-D29 | What the desktop app does with certificates the system does not trust | Decided (24 Nov 2026, Martin): trust on first use, as SSH does: a system dialog (which the page can neither draw nor answer) shows the SHA-256 fingerprint, an accepted one is kept per `host:port`, and a changed one is shown with a warning. Trusted certificates only (self-signed servers fail) and a switch to accept any were the others |
| ST-D30 | Where desktop app projects keep their files | Decided (24 Nov 2026, Martin): projects in real folders on every system, through the app, alongside projects kept in the app as before. In-app storage only was the other |
| ST-D31 | How desktop builds are signed and updated at first | Decided (24 Nov 2026, Martin): unsigned in CI (macOS ad-hoc signed), no auto-update; signing and notarization switch on in CI once the Apple secrets exist, and until then Martin signs on his Mac (`clients/desktop/scripts/sign-macos.sh`). Signing now (Apple 99 USD a year, plus Windows signing) and auto-update without OS signing were the others |
| ST-D11 | Where Studio runs XSLT and checks stored documents | Decided (decision `studio-transform-check`): stylesheet tabs in the workbench; "Check against schema…" in Browse, one `Validate` per document, no new request |

## Packages

### ST-01 Listing requests (spec)
- **Location:** `spec/protocol`, `urdr-protocol`, `clients/typescript` (generated code). **Review** (`spec/protocol`).
- **Do:** the `ListDatabases` and `ListCollection` requests and the `ResourceList` answer (spec/protocol §4a); test vectors; the server answers both with `urdr:NIMP0001` until ST-02 lands.
- **Done when:** both codecs pass the new vectors.

### ST-02 Listing requests (implementation)
- **Crates:** `urdr-server`, `urdr-client`, `urdr-shell`; `clients/typescript`. **Depends on:** ST-01.
- **Do:** answer the requests from the engine's existing listing (`Session::databases`, `collections`, `list`), split over frames under the client's frame limit; `list_databases` and `list_collection` in the Rust and TypeScript clients; `\ls` in the shell.
- **Done when:** against a live server, a reader sees only the databases and collections they may read, a long listing arrives split and complete, and both clients list the same tree as the HTTP API.

### ST-03 Studio scaffold and workbench
- **Location:** `clients/studio`. **Depends on:** ST-01.
- **Do:** a Vite and TypeScript app with the design tokens of `docs/studio/design.md` in light and dark; the connect screen (saved servers, never with a password: the browser's password manager remembers it); the workbench: query tabs, CodeMirror with XQuery and XML highlighting, Run, Explain, output method, context document, timeout, streamed results with Load all and Cancel, errors shown at their span; the status line.
- **Done when:** end-to-end tests in a headless browser against a live server log in, run a query, cancel a long one, show an error at its span and switch themes; the app builds to static files with no server-side code.

### ST-04 Browser
- **Location:** `clients/studio`. **Depends on:** ST-02, ST-03.
- **Do:** the database tree on `ListCollection`, opened lazily; the collection listing; the document preview with highlighting; create and drop databases and collections, upload and delete documents, "query this collection".
- **Done when:** end-to-end tests create, browse, preview, upload and delete through the UI, and a reader sees no actions they may not take.

### ST-05 Serving and container
- **Crates:** `urdr-server`; `Dockerfile`, `docker-compose.yml`. **Depends on:** ST-03. **Review** (security: WebSocket origins).
- **Do:** the server checks the `Origin` of WebSocket upgrades against a configured list, which by default holds only the server's own origin; Studio's static files served by the server under `/studio/` when enabled; a compose file that publishes the server on `127.0.0.1` only, with TLS and login always on; a guide page on opening it to a network.
- **Done when:** a WebSocket upgrade from another origin is refused with `403`; `docker compose up` gives a working Studio on `https://localhost:7878/studio/` reachable only from the host.

### ST-06 Admin screens
- **Location:** `clients/studio`. **Depends on:** ST-04.
- **Do:** users, roles and grants; backups (back up, list, restore, delete); compaction; full-text and deferred value indexes.
- **Done when:** end-to-end tests run each admin action through the UI and see the permission rules of spec/protocol §4b and §4c hold.

### ST-07 Server log
- **Crates:** `urdr-protocol`, `urdr-server`, `urdr-client`; `clients/typescript`, `clients/studio`. **Depends on:** ST-03. **Review** (wire protocol).
- **Do:** the server keeps its newest logins and requests in memory, and appends them to a file if configured; `ReadServerLog` and `ServerLog` (spec/protocol §4d) let administrators read them; the Rust and TypeScript clients read it; Studio's Logs page shows it beside Studio's own log (decision `server-log`).
- **Done when:** protocol tests see logins, failed logins, requests, errors, cancelled and cut-off requests logged, a user who is not an administrator refused, even with `MANAGE_USERS`; the log file gets one JSON line per entry; the test vectors pass in Rust and TypeScript; an end-to-end test reads the server's log in Studio and sees a new request appear.

### ST-08 XML editing
- **Location:** `clients/studio`; part 2 also `spec/protocol`, `urdr-protocol`, `urdr-engine`, `urdr-server`, `urdr-client`, `clients/typescript`. **Depends on:** ST-04; part 2 on SA-03. **Review:** part 2 (wire protocol).
- **Do, part 1:** "Edit as XML" in Browse opens the document in a document tab of the workbench (ST-D8), or switches to its tab if open; XML highlighting, folding and closing tags; well-formedness checked in the browser a moment after each change, marked in the text and listed under Problems; Format, which indents element-only content and leaves text, mixed content and `xml:space="preserve"` exactly as written; Save (Ctrl/⌘S), refused in Studio when the text is not well-formed, and asking first when the stored document changed since Studio read it; unsaved changes marked on the tab, kept in the browser up to 1 MB, and asked about before the tab closes; read only for users who may not write the document.
- **Do, part 2:** a `Validate` request that checks a text against XSD with the server's validator (SA-03), with schemas found as for stored documents (decision `schema-sources`), answering each error with its node's path, which Studio turns into a line and column (decision `validate-request`); Studio sends it after the well-formedness check passes and lists the errors under Problems.
- **Done when:** end-to-end tests open, break, fix, format and save a document, see a changed document make Save ask first and a reader's tab stay read only; for part 2, protocol tests and an end-to-end test see a schema error listed at its line.

### ST-09 Update queries and transactions
- **Location:** `clients/studio`, `clients/typescript`. **Depends on:** ST-03, U-06. **Decisions:** ST-D9, ST-D10 (both decided).
- **Do:** Run takes update queries; the results say how many documents a run changed (`ResultEnd.documents_changed`), and whether it is saved; a query tab can begin a transaction on one database, shown in a bar with its steps and changes, Commit and Roll back; closing the tab asks first and rolls back; write conflicts (`urdr:TXN0001`), `urdr:TXN0002`, `urdr:TXN0003` and `urdr:UPD0001` explained in plain words; Studio's request log records transaction steps; `Client.stream` and `Transaction.stream` return the run's summary.
- **Done when:** end-to-end tests run an update query and see its count, commit and roll back a transaction and see the stored document only after Commit, see a write conflict explained with and without a transaction, and close a tab with an open transaction.
### ST-10 Transforms and schema checks
- **Location:** `clients/studio`. **Depends on:** X-03, ST-08 part 2.
- **Do:** stylesheet tabs in the workbench (ST-D11): new, from a stored stylesheet, or "Transform with XSLT" on a document; Source, Parameters and Timeout; Run and Cancel; every output listed, with Copy, Download and a sandboxed preview of HTML; errors under Messages. "Check against schema…" on documents, collections and databases in Browse, with an optional schema, sub-collections, issues at their lines and Open.
- **Done when:** end-to-end tests run a new and a stored stylesheet (with a relative import) over a stored document, see both results of an `xsl:result-document` stylesheet, a static error and a preview; and check a collection whose documents are valid, invalid and without a schema.
- **Status:** done (`e2e/transform.spec.ts`).

### ST-11 Suggestions and completion
- **Location:** `clients/studio`, `urdr-xq-functions` (the test that keeps Studio's list of functions current); part 2 also `spec/protocol`, `urdr-protocol`, `urdr-xml-validate`, `urdr-engine`, `urdr-shell`, `urdr-server`, `urdr-client`, `clients/typescript`. **Depends on:** ST-08; part 2 on SA-08 for schemas on the web. **Decisions:** ST-D12, ST-D13. **Review:** part 2 (wire protocol).
- **Do, part 1:** completion in query, document and stylesheet tabs (ST-D12); in query tabs, XQuery keywords, the server's built-in functions with their arities (`BUILTIN_FUNCTIONS` of the TypeScript client, made from `urdr_xq_functions::signatures::FUNCTIONS` and checked by the test `function_catalog`), the variables bound before the cursor, the functions the query declares, and inside `collection("…")` and `doc("…")` the databases, collections and documents the user may read, from `ListDatabases` and `ListCollection`; in document tabs, element names, attributes and attribute values the document already uses, children by parent, and closing tags.
- **Do, part 2:** a request that answers a document's schema as an outline: its elements, the children and attributes of each, and the values an attribute or text may take, for XSD, RELAX NG and DTD, found as `Validate` finds schemas (decision `schema-sources`) and needing read access to the schema; Studio asks once per document tab, and again when the schema check sees a changed schema, and suggests from the outline before the document's own names.
- **Done when:** end-to-end tests take a function with Tab, see ghost text, complete a variable, a declared function and a path in `collection()` and `doc()`, and an element, attribute and value in a document tab; part 2: protocol tests and an end-to-end test see a schema's elements suggested where the schema allows them.
- **Status:** part 1 done (`e2e/complete.spec.ts`); part 2 done for XSD and RELAX NG in XML syntax (`DescribeSchema`, decision `describe-schema`; tests `urdr-xml-validate/tests/outline.rs`, `urdr-engine/tests/outline.rs`, the protocol test `describe_schema_outlines_the_schema_a_text_names`, the shell test `describe_schema_in_the_shell` and `e2e/complete.spec.ts`). DTDs and RELAX NG compact syntax are not outlined yet.

### ST-12 Editing keys
- **Location:** `clients/studio`. **Depends on:** ST-08. **Decisions:** ST-D14.
- **Do:** in every editor tab, the editing keys and helpers of VS Code: brackets and quotes typed in pairs, wrapping a selection; Emmet abbreviations on Ctrl/⌘E (the `emmet` package), with Tab through the places left to fill; an opening and closing tag renamed together; comment toggling; moving, copying, deleting and selecting lines; several cursors and column selection; find and replace and go to line. Studio's own keys (Ctrl+K, Ctrl+Enter, Ctrl+S, Shift+Alt+F) keep their meaning.
- **Done when:** end-to-end tests wrap a selection, add and remove a pair, toggle a comment, move, copy and delete lines, change two matches at once, open find and go to line in a query tab, and in a document tab rename a tag pair, expand an abbreviation and comment out XML.
- **Status:** done (`e2e/keys.spec.ts`).

### ST-12b Element actions and keymap presets
- **Location:** `clients/studio` only. **Depends on:** ST-12, ST-11. **Issue:** #666.
- **Do:** in document and stylesheet tabs, the element actions of Oxygen XML Editor: Surround with Tags with a list of the elements allowed at the selection, those that may also hold the selected content first; Surround with the Last Tag; Delete Element Tags; Split Element; Join Elements; Rename Element. A Keys setting (Studio, Oxygen, XMLSpy) under Settings > Studio and in Ctrl+K, kept in the browser, that puts the actions and the common editing keys on each editor's keys; menus show the chosen preset's keys.
- **Done when:** end-to-end tests surround with the schema's list split in two and with a required attribute to fill, surround with the last tag and with a typed name, delete tags, split, join and rename with Oxygen's keys, keep Emmet on Ctrl/⌘E with Studio's keys, surround from the menu, and check the text with XMLSpy's F8.
- **Status:** done (`e2e/elements.spec.ts`).

### ST-12c Editing features from the VS Code extension
- **Location:** `clients/studio` only. **Depends on:** ST-12b. **Issue:** #666.
- **Do:** bring the Urðr-XML VS Code extension's editing features to Studio, porting its pure logic and keeping the two in step. Part 1: XPath colours in expression attributes and attribute value templates; the caret's path in the status line, with Copy XPath; Select Element and Go to Matching Tag; Format that keeps what the schema lets hold text. Part 2: TEI id links (go to an id, list its pointers, rename an id with them) and Evaluate XPath on the open document, their results in a tab of the bottom panel beside Problems (Martin's choice). Part 3: quick fixes from schema problems. Part 4: go to definition, outline and references for XSLT and XQuery across includes and imports, the Outline in a tab of the bottom panel (Martin's choice).
- **Done when:** end-to-end tests cover each part.
- **Status:** parts 1 to 4 in review (`e2e/elements.spec.ts`, `e2e/codenav.spec.ts`).

### ST-13 Projects
- **Location:** `clients/studio` only (ST-D20). **Depends on:** ST-08, ST-10. **Decisions:** ST-D15 to ST-D25.
- **Do, part 1:** a project store in IndexedDB; a Projects page on the rail listing projects with a curated icon and colour, to create, edit and delete them; Query showing one open project, with its own tabs (ST-D23), whose explorer creates, renames and deletes folders and files; XQuery, XPath, XML and XSLT files that open in workbench tabs, are kept as the user types and run as their kind (XPath with the XPath language).
- **Do, part 2:** bookmarks to databases, collections and documents in a project; linking a file to a stored document, opening the stored text into it, and Save to database with the version last read, offered only where the user may write.
- **Do, part 3:** export and import of a project as a zip; a project kept in a folder on disk through the File System Access API where the browser has it.
- **Do, part 4:** a separate, installable offline build of Studio (ST-D22) that opens projects and the editors without a login; its start screen shows projects and the login together; Run, schema checks and database suggestions wait for a login.
- **Do, part 5:** saving a query or stylesheet tab into the open project (the tab becomes the file's), and a copy of a stored document's tab; renaming a file to another kind's extension (ST-D25) switches its tab's editor and warns while the text does not fit; Query's explorer split into sections (the project's files, its bookmarks and the history) that collapse, resize, reorder by dragging their heads, and are remembered; project cards in three rows, with their buttons last; database and collection bookmarks that open by a chevron to list their collections and documents, read live, with documents opening in tabs.
- **Done when:** end-to-end tests create a project with an icon and colour, a folder and files of each kind, switch to another project and back to find its tabs, find them again after a reload, run an XPath file, and delete them (part 1); open a bookmark, and save a linked file to the database, seeing a conflict when the stored document changed (part 2); export a project and import it back (part 3); the offline build opens and edits a project with no server running (part 4); save a query and a stylesheet tab into a project, rename a schema from `.xsd` to `.xq` and back, seeing its editor and warning follow, resize, collapse and reorder the explorer's sections across a reload, and open a collection bookmark's chevron to open documents from it (part 5).
- **Status:** done. Parts 1, 2 and 3 in `e2e/projects.spec.ts`: zip export and import, and projects kept in a folder on disk where the browser has the File System Access API. Part 4 in `e2e/offline.spec.ts`: `npm run build` also writes the offline app to `dist-app` (`vite build --mode app`, `src/lib/app.ts`, `app/`), with a web app manifest and a service worker that keeps every file; publishing it on a site is a CI change for review; XQuery and XPath files are saved as binary resources (protocol 1.6, decision `binary-store`). Part 5 in `e2e/projects.spec.ts` and `e2e/controls.spec.ts`.


### ST-14 Reference checks
- **Location:** `clients/studio` only. **Depends on:** ST-08, ST-11.
- **Do:** in document tabs, once the text is well-formed, check its ids and references in the browser (`src/editor/xmlrefs.ts`): `xml:id` and DTD-declared `ID` values that are not NCNames or are used twice; `IDREF` and `IDREFS` values, declared in the internal DTD subset, that name no id; TEI pointer attributes (`teidata.pointer`, on elements in the TEI namespace or none) whose `#name` parts name no `xml:id` in the document. Pointers into other documents, other schemes and XPointer forms are not checked. List the findings under Problems as References, merged with the server's schema problems, dropping the ones an XSD's `cvc-id` errors already report and, when the server validated against the DTD (protocol 1.7), the ones about DTD-declared attributes. In attributes that refer to ids, suggest the document's ids. Stylesheet tabs are not checked.
- **Done when:** end-to-end tests see a duplicate id and two TEI pointers to missing ids listed at their lines, while a pointer into another document and an XPointer stay unflagged; see the list clear when they are fixed; take an id from the suggestions in a `target`; and see a missing IDREF and a malformed ID of an internal DTD subset listed.
- **Status:** done (`e2e/references.spec.ts`). Checking against RELAX NG, Schematron and DTD on the server, as the user types, came with protocol 1.7 (PR #378); Studio leaves DTD-declared ids to it when the report lists `dtd`.

### ST-15 Desktop app
- **Location:** `clients/desktop` (its own Cargo workspace, outside `layers.txt`), with the desktop build of Studio (`vite build --mode desktop`, `src/lib/desktop.ts`) and `openSocket` in the TypeScript client. No change to `crates/` or `spec/`. **Depends on:** ST-13. **Decisions:** ST-D26 to ST-D31. **Needs Martin's review:** it adds a workflow (`desktop.yml`) and dependencies.
- **Why:** one program that connects to many servers, like MongoDB Compass. Its connections come from native code, which sends no web origin, so servers need no `--allow-origin`; self-signed certificates can be accepted; folders on disk work on every system, not only in Chromium; and it has its own window.
- **Do, part 1:** a Tauri window around Studio's desktop build; connections opened in Rust (TLS 1.3 with rustls, WebSocket with tungstenite) and passed to Studio as a socket; certificates trusted on first use; folders the user picks in the system dialog, read and written only inside them; Linux checks and installers for macOS, Windows and Linux in `desktop.yml`, signed once the secrets exist; `docs/studio/desktop.md`.
- **Do, later:** the app's own menus; Windows code signing; auto-update once builds are signed; forgetting an accepted certificate from Studio's settings.
- **Done when:** the app's tests pass (`cargo test` in `clients/desktop/src-tauri`: a self-signed server refused, then refused as changed, then trusted once pinned, with no `Origin` header sent; folder access refused outside the picked folders, through `..` and through links); the TypeScript client's test of `openSocket`; and by hand, the app logs in to a server started without `--allow-origin`, runs a query, and opens, edits and saves a project in a folder, which opens again after a restart.
- **Status:** part 1 done (#671); part 2 in review (#672).

### ST-16 Offline stylesheets
- **Location:** part 1 `urdr-validate-wasm`, `urdr-xslt` (`host`), `urdr-engine` (its transform uses `urdr_xslt::host`); part 2 `clients/studio` only. **Depends on:** ST-10, ST-13 part 4. **Decisions:** `offline-transform`.
- **Do, part 1:** the browser module runs a stylesheet with the engine's own XSLT processor: includes, imports and `fn:doc` documents from the caller's files, listing those it needed and was not given; outputs, messages and errors as the server's `Transform` gives them; the clock from the caller. The helpers every host shares move into `urdr_xslt::host`.
- **Do, part 2:** Studio runs a project's stylesheet tab with the module when it is not logged in, reading what the run needs from the project, with Cancel and the tab's timeout ending the worker.
- **Done when:** part 1, a parity test runs the same stylesheets through the engine and the module with the same outputs, messages and error codes, and the module's smoke test runs one in Node within its size budget; part 2, an end-to-end test runs a project stylesheet offline with an include and `fn:doc`.
- **Status:** part 1 done (#671); part 2 in review (#672).
