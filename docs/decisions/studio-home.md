# Studio Home: a launchpad that grows with the server

Taken on 24 Nov 2026 by Martin, from mock-ups on the design canvas "Urdr
Studio design" (proposal E, which merged the "Tidier launchpad" and
"Server at a glance" proposals).

Home is one page that works with and without a server and adds what the
server can tell once Studio is logged in.

- **Always:** a greeting; "Continue where you left off" with the last
  query and the open project; recent queries with how their last run went;
  a Learn card with a query to try and pages of the guide. All of it is
  kept in the browser.
- **Without a server** (the offline app): the projects take the place of
  the databases, a "Your servers" card lists the saved servers with
  **Log in**, and the offline app opens on Home.
- **Logged in:** a Server band and the databases as tiles. For an
  administrator the band shows the server's metrics (uptime, connections,
  requests, failures, disk), the tiles show each database's size and last
  backup, and Activity shows the server's own log. Other users see the
  server's version, how many databases they can read and write, their
  roles and this session's requests, and whether they may write each
  database.
- **Freshness:** the server's numbers are read when Home opens and with
  **Refresh**; Home does not poll. Live numbers stay on Logs › Metrics.

It is built in Studio on existing requests (`ReadMetrics`,
`ReadServerLog`, `ListBackups`, `ShowPrivileges`), with no server or
protocol change (decision `studio-backends`).
