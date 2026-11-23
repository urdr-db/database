# Studio checks queries as the user types by asking the server to explain them

Taken on 23 Nov 2026 by Martin, for track ST.

A query tab marks the query's syntax and static errors a moment after the
user stops typing, where they are, as a red wavy underline and a dot in
the gutter, with the server's message and, for common slips, plain words
on what to do. Studio asks the server to explain the query (`Execute`
with `explain`, spec/protocol), which parses and plans it without running
it, reading and changing nothing. The errors are exactly the ones Run
would give, and no server, protocol or engine change is needed.

Options considered:

- **Explain on the server (chosen).** Uses the real compiler. Needs a
  login, so the offline app checks nothing until one, and each pause in
  typing is one small request (a few milliseconds on the server).
- **The server's parser compiled to WebAssembly, in a worker.** Instant
  and offline, no requests. Needs a new crate for the bindings, a WASM
  build step and CI changes, all for review. Martin asked for the ground
  to be prepared for it: the check goes through a `QueryChecker`
  interface (`clients/studio/src/editor/queryCheck.ts`), and a checker
  registered with `setLocalChecker` is used before the server's and
  without a login. Adding one is a later, reviewed change.
- **A new `Check` request** that only parses and analyses. Lightest for
  the server, but a protocol change with a shell command and client
  methods (decision `tool-parity`) for a gain Explain already gives.

To stay light on slow machines and servers, a check starts only after a
pause in typing (half a second, growing to two seconds when checks are
slow), a newer edit cancels the check in flight on the server too, and
texts over 200,000 characters are left to Run. The checks are not
written to Studio's Logs page, like the document tabs' schema checks,
so they do not push the user's own requests out of it; they do appear in
the server's own log.

Studio adds its own hints for code the server accepts but that rarely
means what it says. The first: an element given to `ft:search` as its
query, as eXist-db's `<query>` syntax does. Urdr's query is a string, so
the element is turned into its text and its structure is ignored.
