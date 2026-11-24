# Studio has a design mode with a stand-in server

Taken on 24 Nov 2026, for track ST.

Working on how Studio looks should not need Rust, a running Urdr or
Docker. `npm run design` starts Vite's development server in design mode:
Studio opens already logged in to a stand-in server that lives in the
page and answers from sample data (`clients/studio/src/design`). Every
screen shows with realistic content in seconds, and edits to styles and
components appear at once.

- **A stand-in `Client`, not a fake wire.** The stand-in implements the
  `@urdr/client` methods Studio calls, keeping databases, documents,
  users, roles, indexes, backups and the server log in memory, so
  creating, uploading and deleting work while the page is open. Faking
  the Ratatoskr frames instead would mean re-implementing the protocol.
  A method it does not have rejects and says so, rather than pretending.
- **Not Urdr.** Queries are not evaluated: the stand-in answers with
  items from the sample documents a `collection("…")` or `doc("…")`
  names, or with a fixed set, and marks unbalanced brackets and quotes as
  `err:XPST0003`. Permissions follow the sample roles only roughly. The
  Playwright tests against the real server remain the judge of behaviour;
  a screen that looks right in design mode still has to pass them.
- **Who is logged in.** `admin` by default; `?as=editor`, `?as=reader`
  or `?as=guest` log in as the sample users with fewer rights, and
  `?login` shows the login screen, where any address and password log in
  as the user name given.
- **Never shipped.** Only a build in mode `design` imports the stand-in
  (`DESIGN` in `src/lib/app.ts`), so production, offline-app and desktop
  bundles do not contain it.
- **Kept in step by hand.** A new client method Studio starts to call
  needs a few lines in `src/design/client.ts` to show in design mode. This
  is the cost of the approach; the alternatives (running the released
  Docker image, or a component gallery) were weighed and set aside
  because they need Docker or show no whole screens.

Nothing changes in the server, the protocol or the TypeScript client.
