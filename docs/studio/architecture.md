# How Studio is built

This page is for people changing Urðr Studio. Using it is covered by the
guide page [Using Studio](../guide/studio.md), serving it by
[running.md](running.md), and its look by [design.md](design.md). The
plan is `docs/work-packages/studio.md`.

## What it is

Studio is a single-page web app in `clients/studio`, written in React
and TypeScript and built with Vite. It has no server of its own. `npm run
build` makes a folder of static files, and `urdr serve --studio DIR`
serves that folder under `/studio/` on the database's own port. The
files are read once at start (decision `studio-serving`).

In the browser, Studio is just another client. It connects with the
TypeScript client (`clients/typescript`, `connectWebSocket` from
`browser.ts`) to `wss://HOST:7878/ratatoskr` and logs in with the
user's password, using SCRAM-SHA-256, since a browser cannot read the
TLS channel binding. Everything Studio can do, the server checks against
that user's grants, exactly as for the shell. Studio hides what the user
may not do (`lib/perms.ts`), but that is only courtesy: the server
enforces it. That is also why each new feature must reach the Rust
client and the shell too, not only Studio (decision `tool-parity`).

Studio is kept apart from the database core (decision
`studio-boundary`). The CI check *Studio boundary*
(`.github/workflows/studio-boundary.yml`) fails a pull request that
changes `clients/studio/` together with `crates/` or `spec/`; a core
change Studio needs goes in its own pull request for the maintainer to
review, unless the maintainer adds the `studio: core approved` label.
Keeping that line now is what lets Studio move to its own repository
later without untangling it.

## Layout of the code

| Folder | What is there |
| --- | --- |
| `src/screens/` | One component per page: `Connect`, `Home`, `Workbench` (the query and document tabs), `Browse`, `Indexes`, `SchemaCheck`, `ProjectsPage`, `Logs`, `Metrics`, `Admin`, `Guides` |
| `src/components/` | Shared pieces: dialogs, menus, splitters, the search box, the plan tree, the project tree |
| `src/editor/` | Everything CodeMirror: the query editor, document tabs, completions, keys, highlighting, the in-browser XML check |
| `src/lib/` | State and helpers without UI: saved servers, tabs and history, projects, permissions, plans, request logs, metrics, theme |
| `src/guides/` | The user guide, bundled at build time and rendered as React |
| `src/styles/` | `tokens.css` (the design values) and `app.css`; `scripts/check-css.mjs` checks them against design.md |
| `src/design/` | Design mode's stand-in server and its sample data (`npm run design`, decision `studio-design-mode`); only design builds import it |
| `e2e/` | Playwright tests against a real server |

## The editor

Studio has **one** CodeMirror view in the workbench. Each tab is an
`EditorState` with its own extensions: query tabs get XQuery
highlighting and completion, while document and stylesheet tabs get XML
support from `documentEditor.ts`. Switching tabs swaps the state, so
switching is cheap and each tab keeps its undo history.

**Completions** (`complete.ts`) show a drop-down of what fits at the
cursor, with the highlighted entry previewed as ghost text. What they
offer depends on the tab:

- **Query tabs** (`xqueryComplete.ts`): keywords; the server's built-in
  functions from the TypeScript client's `BUILTIN_FUNCTIONS`; the
  query's own functions and the variables bound before the cursor; and
  inside the string of `collection("…")` or `doc("…")`, the databases,
  collections and documents the user may read. `BUILTIN_FUNCTIONS` is
  generated from the server's own function table, and the test
  `function_catalog` in `urdr-xq-functions` fails when the two drift
  apart. It lives in the client, not in Studio, so a new function never
  needs a Studio change (decision `studio-boundary`).
- **Document tabs** (`xmlComplete.ts`): when the server can describe
  the document's schema (`DescribeSchema`, decision `describe-schema`),
  the elements, attributes and values it allows. Besides those, and when
  there is no schema, the names the document already uses. Closing tags
  come from the syntax tree.
- **Stylesheet tabs** (`xslComplete.ts`): one outline made in the
  browser by the schema validator (`stylesheetOutlineOffline` in
  `offlineCheck.ts`) from schemas that ship in `public/schemas`
  (read at `file:///urdr-schemas/`): XSLT 3.0's, and TEI's or HTML's
  for the namespaces the stylesheet writes in (its literal result
  elements, and what its root binds that `exclude-result-prefixes`
  leaves in). The output elements may stand wherever a sequence
  constructor may, and hold the instructions. A second source suggests
  in the attributes that hold XPath and in attribute value templates:
  the server's built-in functions (`BUILTIN_FUNCTIONS`), XSLT's own,
  and the stylesheet's functions, variables, templates and modes, from
  the same reading as code navigation (`xslSymbols.ts`). Both are
  ported from the Urðr-XML VS Code extension, which suggests the same.

There is no language server process. The crates `urdr-xq-lsp` and
`urdr-xq-fmt` are placeholders for a later one. Completion runs in the
browser on data the server sends.

**Keys** (`keys.ts`, decision ST-D14) follow VS Code: wrapping pairs,
Emmet on Ctrl/⌘E, paired tag renames, comments, line moves, several
cursors, find and replace. Ctrl/⌘. or Ctrl+Space opens suggestions
for wherever the cursor is. While the editor has focus it takes keys the
browser also uses (Ctrl/⌘ D, E, F, G, H, L). Elsewhere the browser keeps
them.

**Keymap presets** (`keymaps.ts`, issue #666): Studio (the keys above),
Oxygen and XMLSpy, chosen under Settings > Studio > Keys or with Ctrl+K
("Keys: …") and kept in the browser. Each editor carries every preset's
bindings, each active only while its preset is chosen and above the
editor's own keys, so changing the preset rebuilds no editor; where a
preset leaves a key alone, Studio's own binding still works. Menus name
an action's key with `actionKey`, so they follow the preset.

**Element actions** (`elements.ts`, `elementActions.ts`, issue #666), in
document and stylesheet tabs: Surround with Tags, Surround with the Last
Tag, Delete Element Tags, Split Element, Join Elements and Rename
Element, as in Oxygen XML Editor. They work on a tolerant scan of the
text's tags (`elements.ts`, ported from the Urðr-XML VS Code extension
and kept in step with it), which skips comments, CDATA, processing
instructions and the DOCTYPE and matches tags in a half-edited text.
Surround with Tags lists the elements allowed where the selection is,
from the same names completion uses (`elementChoices` in
`xmlComplete.ts`: the schema outline merged with the document's own
names), split into those that may also hold the selected content and
the rest. Rename selects both tag names, so typing renames both.
Select Element and Go to Matching Tag (ST-12c) come from the same scan,
and so does the caret's path (`pathAt`), which the document editor
reports shortly after the caret stops (`onCaretPath`) and the status
line shows as a button that copies it. The right-click menu lists them
all, with the preset's keys.

**Format** (`format.ts`, ported from the extension and kept in step,
behind `formatXml` in `xmlcheck.ts`) indents element-only content and
keeps mixed content as written; Workbench passes it whether the schema
outline lets an element hold text, so such an element is kept too.

**Ids and the Found tab** (`idLinks.ts`, `xpath.ts`, `lib/found.ts`,
ST-12c part 2). Go to Id, Find Pointers and renaming an id read the ids
and references with `analyse` from `xmlrefs.ts`, the reference check's
own reading, so what links is what is checked. Find Pointers and
Evaluate XPath fill a document tab's **Found** tab, beside Problems
(Martin's choice). Evaluate XPath runs the extension's stylesheet
(`xpathStylesheet`, ported and kept in step) with the browser's XSLT
processor (`transformOffline`), so it needs no server and sees unsaved
text; each node's `fn:path` is placed in the text with `locate`, as
schema problems are.

**Quick fixes** (`fixes.ts`, ST-12c part 3), the extension's fixes on
Studio's own reading of the outline (`elementSpecs`, `outlineDescribes`
in `xmlComplete.ts`) and of the elements (`elements.ts`). The document
linter works them out for each schema problem at its place and hands
them to the problem (`Problem.fixes`) and to its diagnostic's actions;
`applyFix` applies one only to the text it was made for. When the first
outline of a tab arrives, the tab is checked again (`recheck`, which
gives the linter a `checkAgain` effect so it runs on an unchanged text),
so problems found before it get their fixes.

**Definitions, references and the Outline** (ST-12c part 4). The
extension's model, ported and kept in step: `codeNav.ts` (declarations,
references, `resolve`, `definitions`, `references`, and `load`, which
follows includes and imports by `new URL(href, base)`), with
`xslSymbols.ts` and `xquerySymbols.ts` reading a module's text.
`codeNavigation.ts` is Studio's side: the Found entries, the Outline's
entries, and `db:/database/path` URIs for stored modules (`storedUri`,
`storedRef`), beside `project:/path` for project files. Workbench reads
a module from an open tab first, then the project (`find` in
`offlineCheck.ts`) or the server (`retrieveText`), and opens another
module's tab with the place to select once its text is in (`revealing`).
F12 and Shift+F12 ask the workbench first (`navigate` in both editors'
handlers); in a document tab that is no stylesheet it declines, and the
keys go to ids and their pointers. The Outline is a tab of the bottom
panel (Martin's choice), worked out from the text a moment after it
changes.

**XPath colours** (`xpathColours.ts`, ST-12c): the document editor's XML
language nests the XQuery mode (`xqueryLanguage`) over the values of
expression attributes, by name as the extension does, and over the
`{…}` of attribute value templates in a stylesheet. Code that looks for
an attribute at a position uses `resolve`, not `resolveInner`, so it
stays out of those nested trees.

**Attribute cards** (`xmlHover.ts`). Pointing at an attribute in a
document tab shows the values the schema outline allows, the document's
ids for a reference, or the values the document already uses, from the
same data completion has. No server request of its own.

**Problem popups** (`problemCard.ts`). Every popup that shows a problem
draws it as one block: the attribute and element cards, CodeMirror's own
popup for other marked text, and the gutter dot's list. For the last two,
`problemPopups()` (used in place of `lintGutter()`) gives CodeMirror each
problem with `renderMessage` set to the block and hides CodeMirror's own
fix buttons and source line, so its tooltips, and the way they stay open,
are kept.

**Reaching a hover card** (`hoverCone.ts`). CodeMirror closes a hover
card as soon as the pointer leaves the text it is about, so a card that
opens a little away from that text closed on the way to it. Both editors
draw an invisible cone from the last point the editor saw to the card's
corners: while the pointer moves inside it, the editor does not hear of
the moves and the card stays. When the pointer rests short of the card
for 300 ms, or leaves the cone, the editor hears where it is and decides
as before. This covers problem cards, attribute and element cards and the
lint gutter's problem lists.
Once the pointer is on a card, the card keeps its side of the line:
CodeMirror would otherwise move a card that grows (more fixes, all
allowed values) to the other side when it no longer fits, out from
under the pointer. A card too tall for its side scrolls.

**Checking XML** (`xmlcheck.ts`, `quickCheck.ts`). After each pause in
typing, Urdr's own XML parser, compiled to WebAssembly, checks
well-formedness in a worker of its own, and the server's `Validate`
request checks against the schema. The worker keeps a large document
from freezing the editor, and is not the schema check's worker, so it
never waits behind a long schema check. A Studio built without the
module (`npm run validator`) uses the browser's own XML parser on the
page instead. The server parses again on save and refuses what is not
well-formed, so the check only tells the user sooner.
Once the text is well-formed, `xmlrefs.ts` checks its ids and references
in the same worker: duplicate and malformed `xml:id` and DTD `ID` values,
`IDREF` and `IDREFS` targets declared in the internal subset, and TEI
pointers (`#id`) within the document. It needs no server change. Its
findings are merged with the server's, without the ones it already
covers: an XSD's `cvc-id` errors, and, when the report's languages
(protocol 1.7) include `dtd`, everything about attributes the DTD
declares. TEI pointers, and xml:id under RELAX NG (which checks the form
of ids, not their targets), stay Studio's. The same scan gives the ids
that completion suggests in those attributes.

**Checking queries** (`queryCheck.ts`, decision `live-query-check`).
A moment after the user stops typing, a query tab asks the server to
explain the query, which compiles it without running it, and marks the
error it reports at its span, with plain words added for common slips
(`=` for `:=`, an unbound variable, a function with the wrong number of
arguments). Studio's own hints are found in the browser: today an
element given to `ft:search` as its query. Who checks is a
`QueryChecker`; `setLocalChecker` puts one that runs in the browser
(such as the server's parser compiled to WebAssembly) in front of the
server's, which is the seam for checking offline later. The pause before
a check grows with how long checks take, a newer edit cancels the check
in flight, and very long texts are not checked. The checks go through
the unlogged client (`unlogged` in `lib/requests.ts`), so they stay out
of the Logs page.

**Checking project files against their schemas** (`offlineCheck.ts`,
`validator/`, decision `offline-validation`). A project file is checked
in the browser, with or without a login, by `urdr-validate-wasm`: the
server's validators compiled to WebAssembly, run in a worker
(`validator/worker.ts`) so a large schema does not freeze the editor.
`npm run build` builds the module first (`npm run validator`, which runs
`cargo xtask build-wasm src/validator/pkg`; it needs Rust, the
`wasm32-unknown-unknown` target and the pinned `wasm-bindgen-cli`). A
development server without the module runs, and checks no project file
against a schema (`VALIDATOR_BUILT`). A check is a conversation: the
validator lists the schema addresses it needed and was not given, and
`checkOffline` finds them (a project file for `project:/` addresses,
else a download over https kept in the `urdr-schemas` cache) and asks
again. Documents stored in Urðr are still checked by the server.

**Running stylesheets without a server** (`offlineTransform.ts`, decision
`offline-transform`). Not logged in, a stylesheet tab's **Run** calls the
same module's `transform`, the engine's own XSLT processor, instead of
the client's `transform`. A run is the same conversation:
`transformOffline` reads the modules and `fn:doc` documents the run
needed with `find` from `offlineCheck.ts`, and runs again. The run has a
worker of its own, apart from the checks', so Cancel and the tab's
timeout end it by terminating that worker; the next run starts a new
one. Studio passes the current time, which WebAssembly cannot read.
Outputs and messages fill the tab as a server run's do.

**Previewing HTML outputs** (`components/HtmlPreview.tsx`,
`public/preview.html`, decision `preview-page`). An HTML output is shown
in `preview.html`, framed with `sandbox="allow-scripts"`: the page's own
policy loads the output's web styles, images and fonts and runs only
its own script, named by its hash, which waits for the HTML by message,
swaps it in and keeps the scroll. The desktop app serves the page on its
`urdr-preview` scheme. A frame of inline text would inherit Studio's policy, which
blocks them. If the page does not say it is ready within three seconds
(a host that will not let it be framed), `HtmlPreview` falls back to an
inline `srcdoc` frame with no sandbox rights. A stylesheet tab keeps the
outputs it previews (`previews`); while it has any, Workbench runs it
again 600 ms after its text, its Source tab's text or a project file
changes (`refreshSoon`), keeping the outputs and the view until the new
ones come. **Preview with its stylesheet** reads the XML tab's
`xml-stylesheet` instruction (`xmlStylesheetHref` in `lib/transform.ts`),
opens the stylesheet tab with the XML tab as Source, and runs it once its
text is read (`pendingRun`).

## Where the user is

`lib/route.ts` turns Studio's place (the page, Browse's database,
collection and previewed document, the guide page) into the address's
hash and back (decision `studio-history`). App writes the hash as the
place changes, adding a history entry for a new place and replacing it
when only the previewed document changes, and on `popstate` goes to the
place the entry names. Browse and Guides report their place through
`onLocation` and `onPage`. While a Back or Forward is being followed, the
address is left alone until the user acts or three seconds pass.

## What stays in the browser

Studio stores nothing on the server that the user did not store on
purpose:

| What | Where | Module |
| --- | --- | --- |
| Saved servers: address, user, label, colour (never a password; the browser's password manager keeps that) | `localStorage` | `lib/servers.ts` |
| Query tabs and history | `localStorage` | `lib/storage.ts` |
| Panel sizes, theme | `localStorage` | `lib/layout.ts`, `lib/theme.ts` |
| **Projects**: the user's own files and folders | IndexedDB, one record per file | `lib/projects.ts` (decision `studio-projects`) |
| Projects kept in a folder on disk: the folder's handle in IndexedDB, the files on disk, with `.urdr-project.json` for the project's settings | File System Access API | `lib/folderStore.ts` |
| Project zip files, export and import | downloads and uploads only | `lib/projectZip.ts`, `lib/zip.ts` |
| Publish targets: a project folder mapped to a collection, with each file's last published version and a hash of its text (MOD-03) | the project record, or `.urdr-project.json` for a folder project | `lib/projects.ts`, `lib/publish.ts` |
| Studio's own request log | memory, while the page is open | `lib/requests.ts` |

The server never sees a project. It sees only what the user later stores
in a database, as an ordinary store; publishing a folder is a series of
such stores, each with an expected version or `create` mode.

## Logs and metrics pages

For administrators, the Logs page polls `readServerLog` and the metrics
view polls `readMetrics`. Neither read is itself logged by the server,
so polling does not fill the log with its own requests. Rates are worked
out from the difference between two reads (`lib/metrics.ts`). Beside the
server's log, Studio shows its own (`lib/requests.ts`): every request
this page sent, with how long it took and how it ended.

## The guide inside Studio

`src/guides/content.ts` reads `docs/guide/` at build time. The guide's
README fixes the order and the groups: a list item without a link is a
group. `markdown.tsx` renders the Markdown as React elements, never as
raw HTML. `examples.ts` finds the queries Studio can open in a new tab:
code blocks marked `xquery`, and the first query typed in an `urdr>`
shell session, with a `\context` carrying on to later blocks on the same
page. That is why `docs/user-guide-maintenance.md` asks guide examples to
use those two forms, and why maintainer notes stay out of `docs/guide/`.

## Tests

`npm run typecheck` and `npm run check-css` run on every build. The
Playwright tests in `e2e/` start a real server (`global-setup.ts`) and
drive each page in a browser: connecting, browsing, completion, editor
keys, guides, logs and admin. Run them with `npm run e2e`.

`npm run design` is for working on the look, not a test: Studio runs
against a stand-in server with sample data (`src/design`), needing no
Rust and no Urdr. What it shows still has to pass the tests above.
