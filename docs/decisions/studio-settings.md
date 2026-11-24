# Studio Settings: account, preferences, users and roles

Taken on 24 Nov 2026 by Martin, from mock-ups of each option in light and
dark (pull requests #445 and #448).

Studio's Admin page becomes **Settings**, with a **You** group (My
account, Studio preferences) and a **Server** group (Users, Roles and the
other administration pages).

- **Layout:** users and roles are a list with a wide, resizable side panel
  for the selected one (layout A), as Browse and Indexes are; not a full
  page with tabs, nor a list collapsed to a rail.
- **Grants:** edited in an access table, one row per database with a
  None, Read, Write or Manage switch, collections and server rights below.
  Steps a role already gives are shaded, own grants only add to them, and
  a Result column shows what the user ends up with. This replaces the
  list of raw grants and its Add grant dialog. A role's grant on a whole
  database shows on its collections too.
- **My account:** who you are, your access per database and where it
  comes from, password and sign-out.
- **Recent sign-ins:** shown to administrators only, on account and user
  pages, from the server's in-memory log (decision `server-log`) and
  labelled "since the server started", since the log empties on restart.
- **Studio preferences:** its own section for theme, saved servers and
  query history, kept in this browser, apart from server facts.
- **Roles:** members added and removed in place, the same access table,
  and Duplicate; the built-in `admin` role is a read-only first row.

All of it is built in Studio on the existing protocol requests, with no
server or protocol change (decision `studio-backends`). Role descriptions
or disabling a user would need server support and Martin's approval.
