# Studio's Edit and Manage modes

Taken on 25 Nov 2026 by Martin, from mock-ups on the design canvas "Urdr
Studio design" (Edit and Manage boards).

Studio has two views of the same app. **Edit** is for writing: projects,
queries, stylesheets, XML and schemas. **Manage** adds the server's
administration. A mode never grants or removes a right; the server still
decides what each user may do.

- **What Edit hides:** Logs in the rail; the Server group of Settings
  (Users, Roles, Backups, Schema sites, Indexes); Home's Server band,
  activity, database sizes, last backups and New database tile; New
  database, Back up and Compact in Browse.
- **What both show:** Home with the latest projects (up to two rows;
  above the databases in Edit, below them in Manage), Query, Projects,
  Browse, Guides and Settings › You.
- **Picking the mode:** without a server, or for a user who manages
  nothing (no `admin` role, `manage-users`, `create-database` or `manage`
  grant), Studio is in Edit with no switch. Anyone else gets an Edit /
  Manage switch in the title bar; Studio keeps the choice per server and
  user in the browser and starts in Manage the first time. The mode does
  not follow the project type.
- **Reaching a hidden page:** Search Studio still lists every page; one
  only Manage shows is marked **Manage**, and opening it switches to
  Manage with a note that offers **Back to Edit**. An address naming Logs
  does the same.
- **Deferring a value index** before an import, which writers may do,
  moves to the collection's menu in Browse, so it is in Edit too;
  Settings › Indexes keeps it for Manage.

It is built in Studio alone, on what Studio already reads (roles and
grants from `ShowPrivileges`), with no server or protocol change
(decision `studio-backends`).
