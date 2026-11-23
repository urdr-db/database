# Studio keeps its place in the address's hash, for Back and Forward

Taken on 23 Nov 2026, for track ST.

The browser's Back and Forward buttons move between Studio's pages, the
databases and collections shown in Browse, and the guide pages. Studio
writes where the user is into the address's hash, such as
`#/browse/library/books?doc=one.xml` or `#/guides/full-text.md`, adds a
history entry for each new place, and goes back to the place an entry
names when the user presses Back or Forward. An address with a place
opens there after the login, and a reload, which logs in again with the
tab's kept token (decision `login-tokens`), reopens it, so it can be
reloaded or bookmarked.

- **The hash, not the path.** Studio is static files, served by the
  server under `/studio/` or from any site (the offline app). A path the
  server does not know would not load after a reload; a hash never
  reaches the server.
- **What makes an entry.** A page, a database or collection in Browse,
  and a guide page. Previewing another document in the same collection
  replaces the entry rather than adding one, so moving down a listing
  does not fill the history. Switching query tabs, scrolling, and the
  sections inside Admin do not make entries.
- **While going back.** Studio passes through other places on the way
  (a collection before its previewed document); the address is left
  alone until the user does something, or for three seconds, after which
  it is corrected to where Studio got to.

Nothing changes in the server or the protocol.
