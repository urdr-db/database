- Urðr Studio: the project switcher in Query edits the open project (name,
  icon, colour), a project in a folder on disk included. **Add databases**
  in a project's "In the database" section picks the server's databases
  it works with, and Browse's **Add to project** adds a database,
  collection or document to any project, not only the open one
  (ST-13).
- Urðr Studio: `npm run dev` and `npm run design` build the TypeScript
  client in `clients/typescript` first when its build is missing or out of
  date, so a fresh checkout no longer fails with "Failed to resolve import
  "@urdr/client"".
