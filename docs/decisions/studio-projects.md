# Studio keeps projects in the browser, apart from the database

Taken on 23 Nov 2026 by Martin, for work package ST-13.

A **project** is a named set of a user's own working files (XML, XQuery,
XPath and XSLT), in folders, with bookmarks to databases, collections and
documents. It belongs to Studio. The database does not know projects
exist.

- **Where the files live.** In the browser's IndexedDB, for the address
  Studio is served from. Where the browser offers the File System Access
  API (Chrome and Edge), a project can instead be a folder on the user's
  disk, so its files are real files that can be backed up or kept in git.
  Every project can be exported and imported as a zip. Studio asks the
  browser to keep its storage (`navigator.storage.persist()`).
- **Saving to the database.** A project file can be linked to a stored
  document. Its database path and the version Studio last read are kept
  with the file; "Save to database" stores it with that expected version
  (decision `conditional-store`), so another user's change is never
  overwritten silently. The server checks the user's `write` privilege as
  for every store; Studio offers the action only where `ShowPrivileges`
  says the user may write.
- **What a project holds.** A folder tree of the user's own files, and
  bookmarks to databases, collections and documents. A bookmark whose
  target is gone shows as missing; it does not fail the project.
- **Sharing.** Projects are personal. People share them as zip files or
  through a folder on disk (for example under git). There is no live
  sharing.
- **Offline and sync.** A project's own files always work offline.
  Database items are read live when opened and need a connection. There
  is no offline copy of stored documents and no background sync: every
  write to the database is a click the user made.
- **One project at a time.** The Projects page, on the rail beside Query,
  lists every project as a card with its icon and colour, each picked from
  a curated list (12 icons in Studio's icon style, and the six server
  colours with two more). Opening one shows its files in Query's explorer;
  its icon and colour mark it there and in the title bar. Each project
  keeps its own tabs, so switching back finds them as they were; queries
  outside any project live in a scratch space with no project open.
- **Whose projects.** Browser storage belongs to the browser profile, so
  projects do too: everyone using that profile sees them. A login cannot
  truly guard browser storage, so projects are not split per Urdr user;
  separate browser profiles keep people apart.
- **Working without a server.** A Studio served by a server, from the
  container or online, always asks for a login first. Opening projects
  without logging in is for a separate offline build of Studio only
  (installable, ST-13 part 4), where Run, schema checks and database
  suggestions wait until the user logs in.
- **Installing the offline build** (ST-D24, 23 Nov 2026). It is an
  installable web app from its own site, or from a release zip served
  anywhere, and one app connects to many servers: each server lists the
  app's address with `--allow-origin`. Serving it from each server (one
  app and one set of projects per server) and a desktop wrapper were
  turned down for now; the desktop app is ST-15, after v0.3.0.
- **A file's kind follows its extension** (ST-D25, 23 Nov 2026). A file
  is edited and run as the kind its name gives it, also after a rename:
  `order.xsd` renamed to `order.xq` opens as XQuery, its text unchanged,
  and its open tab switches editor. Studio never guesses the kind from
  the text, since a query can be a single element constructor, but it
  warns while the text plainly does not fit: XML (a declaration, a
  doctype, a schema or a stylesheet) named as a query, a query named as
  XML, or a `.xsl` file without the XSLT namespace. The rename dialog
  says beforehand when the kind changes. Sniffing the kind from the text,
  and refusing renames across kinds, were turned down: the first is
  unreliable and surprising, the second blocks a deliberate change.
- **Staying out of the core.** Projects are Studio code only
  (`clients/studio`). They add no protocol request and no change to the
  server, engine or storage. Martin's standing rule: extending the server
  for Studio can be proposed when it makes sense, but always needs his
  review and is never done automatically.

Weighed against keeping projects in a database the user picks (works
across devices with no server code, but the drafts sit in the database),
a separate store on the server (works across devices and could be shared
live, but needs new server code, a protocol and permissions of its own)
and browser storage alone (simplest, but a cleared browser loses the
files and nothing reaches another machine). Live sharing and background
sync were turned down for now; both need a server-side store.

The costs: browser storage is per address, so Studio served from two
servers keeps two sets of projects; export, import and disk folders are
the way across. Folders on disk work only in Chromium browsers.
