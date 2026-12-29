# TypeScript client reference

Every function and method of `@urdr/client` 0.3.1, in one place, with a
link to where it is explained. The types and their fields are
documented in the package itself: your editor shows them as you type.

`db` is a `Client`, from `connect` or `connectWebSocket`. Methods that
change or read data take the database name first, then a path inside
it. All methods return promises unless marked otherwise. "Needs" names
the right the logged-in user must have; without it the call fails with
`urdr:PERM0001`.

## Connecting

| Call | What it does |
| --- | --- |
| `connect({ host, port, username, password, token, ca, servername, maxFrameSize })` | Opens a TLS connection from Node.js and logs in. [Connecting](connecting.md#every-connection-setting) |
| `connectWebSocket({ url, username, password, token, maxFrameSize })` | The same over WebSocket, for browsers (and Node.js 22). [From a browser](connecting.md#from-a-browser) |
| `db.close()` | Says goodbye and closes the connection (returns nothing). Pending requests reject with `ConnectionClosedError`. |
| `db.user`, `db.sessionId` | The logged-in user and the server's id for this connection (properties). |
| `db.welcome` | What the server said when connecting: `version` (protocol), `languages`, `authMechanisms` and more (property). |
| `db.supportsUpdates` | Whether the server runs update queries and transactions (property). |
| `db.createToken()` | A login token for this user, valid an hour: `{ token, expiresInSeconds }`. [Login tokens](connecting.md#login-tokens) |
| `db.revokeToken(token)` | Ends a login token early. |

## Queries

| Call | What it does |
| --- | --- |
| `db.queryJson(query, options)` | Runs a query; each item parsed from JSON. [Running queries](queries.md) |
| `db.query(query, options)` | Runs a query; `{ items, itemCount, elapsedMicros, documentsChanged }`. [Results](results.md) |
| `db.stream(query, options)` | Runs a query; yields each `ResultItem` as it arrives, then returns the summary. [Streaming](queries.md#large-results-streaming) |
| `db.explain(query, options)` | The query's plan as text, without running it. [Explain](queries.md#seeing-how-a-query-runs-explain) |

Options: `context`, `variables`, `language`, `languageVersion`,
`output`, `parameters`, `timeoutMs`, `cores`, `signal`
([every query option](queries.md#every-query-option)).

## XSLT

| Call | What it does |
| --- | --- |
| `db.transform(stylesheet, options)` | Runs a stylesheet on the server; an array of results, main result first. [Transforming with XSLT](xslt.md) |

`stylesheet` and `options.source` are `{ database, path }` or
`{ database, path, text }`. Options: `source`, `parameters`,
`initialTemplate`, `initialMode`, `timeoutMs`, `cores`, `signal`,
`onMessage`, `assertions` ([every transform option](xslt.md#every-transform-option)).

## Databases, collections and documents

| Call | What it does | Needs |
| --- | --- | --- |
| `db.createDatabase(name)` | Creates a database; you get `manage` on it. | `create-database` |
| `db.dropDatabase(name)` | Drops a database and everything in it. | `manage` |
| `db.createCollection(database, path)` | Creates a collection; its parent must exist. | `manage` |
| `db.dropCollection(database, path)` | Drops a collection and everything in it. | `manage` |
| `db.listDatabases()` | The databases you may read, by name. | |
| `db.listCollection(database, path?)` | `{ collections, resources }` one level down; `path` empty for the top. | `read` |
| `db.storeDocument(database, path, content, { mode, expectedVersion })` | Stores an XML document; resolves with its new version. [Storing](documents.md#storing-a-document) | `write` |
| `db.storeBinary(database, path, content, { mode, expectedVersion })` | Stores any file byte for byte. [Binary files](documents.md#binary-files-and-query-files) | `write` |
| `db.retrieveDocumentText(database, path)` | A document as a string. | `read` |
| `db.retrieveDocument(database, path)` | A document as bytes. | `read` |
| `db.retrieveDocumentTextVersioned(database, path)` | `{ text, version }`. [Saving safely](documents.md#saving-safely-when-several-people-edit) | `read` |
| `db.retrieveDocumentVersioned(database, path)` | `{ data, version }`. | `read` |
| `db.retrieve(database, path)` | `{ data, version, kind }` for an XML document or binary resource. | `read` |
| `db.deleteDocument(database, path, { expectedVersion })` | Deletes a document or binary resource. | `write` |
| `db.validate(database, path, content, { schema, allowHttp })` | Checks a text against its schema without storing it. [Validation](documents.md#checking-a-document-against-a-schema) | `read` |
| `db.describeSchema(database, path, content, { schema, allowHttp })` | What the document's schema allows, per element, for an editor's suggestions. [Validation guide](../validation.md#what-a-schema-allows) | `read` |
| `importPath(db, source, database, collection, options)` | Imports a file or folder from disk (Node.js only). [Loading a folder](documents.md#loading-a-folder) | `write` (and `manage` for new collections) |
| `db.importFiles(database, collection, entries, options)` | The same, with files from anywhere, such as a browser's folder picker. | as above |
| `readFolder(source)` | The entries of a folder on disk, for `importFiles` (Node.js only). | |

## Transactions

| Call | What it does |
| --- | --- |
| `db.begin(database)` | Begins a transaction; resolves with a `Transaction`. [Transactions](documents.md#transactions-several-steps-saved-together) |
| `tx.query`, `tx.queryJson`, `tx.stream` | Queries inside the transaction. |
| `tx.storeDocument(path, content, options)`, `tx.storeBinary(...)` | Stores inside the transaction. |
| `tx.retrieve(path)`, `tx.retrieveDocument(path)`, `tx.retrieveDocumentText(path)`, `tx.retrieveDocumentVersioned(path)` | Reads as the transaction sees the data. |
| `tx.deleteDocument(path, options)` | Deletes inside the transaction. |
| `tx.commit()` | Saves every step at once. |
| `tx.rollback()` | Throws every step away. |
| `tx.id`, `tx.database`, `tx.client` | The server's id for it, its database and its connection (properties). |
| `db.transaction(id, database)` | A `Transaction` object for an open transaction of this connection, by id. |

## Indexes

Explained in [Indexes](../indexes.md) and [Full-text search](../full-text.md).
All need `manage` on the collection, except listing.

| Call | What it does |
| --- | --- |
| `db.listIndexes(database, collection?)` | Each collection's value index state, full-text and range indexes. |
| `db.createFullTextIndex(database, collection, name, { units, inline, replaceInline, skip, language, noLatinRules, lemmas })` | Declares and builds a full-text index for `ft:search`. |
| `db.dropFullTextIndex(database, collection, name)` | Drops it. |
| `db.createRangeIndex(database, collection, name, { target, fields })` | Declares and builds a range index, such as `//book` keyed by `@year` as `"integer"`. |
| `db.dropRangeIndex(database, collection, name)` | Drops it. |
| `db.setValueIndex(database, collection, on)` | Turns a collection's value index on or off. |
| `db.deferValueIndex(database, collection)` | Turns it off for a big import ... |
| `db.buildValueIndexes(database, collection)` | ... and builds it in one step afterwards (needs `manage` on the database). |

## Users, roles and grants

Explained in [Users, security and limits](../security.md). All need
`manage-users`, except `showPrivileges` and changing your own password.

| Call | What it does |
| --- | --- |
| `db.createUser(name, password)` | Creates a user. The password never leaves the client; only a SCRAM credential made from it does. At least 8 characters. |
| `db.dropUser(name)` | Drops a user. |
| `db.setPassword(name, password)` | Changes a password. |
| `db.createRole(name)`, `db.dropRole(name)` | Creates or drops a role. |
| `db.addRole(user, role)`, `db.removeRole(user, role)` | Gives a user a role or takes it away. |
| `db.grant(holder, grant)`, `db.revoke(holder, grant)` | `holder` is `{ role }` or `{ user }`; `grant` is such as `{ privilege: "read", database: "library", collection: "books" }` or `{ privilege: "create-database" }`. |
| `db.listUsers()`, `db.listRoles()` | Every user or role, with their grants. |
| `db.showPrivileges()` | Your own roles and every grant that applies to you. Anyone may call it. |

## Running the server

| Call | What it does | Needs |
| --- | --- | --- |
| `db.compactDatabase(name)` | Shrinks a database's files. [Compaction](../compaction.md) | `manage` |
| `db.checkIndexes(name, { signal }?)` | Compares every index with the documents: an `IndexCheck` with `problems` and `problemCount` (protocol 1.21). [Checking the indexes](../indexes.md#checking-the-indexes) | `manage` |
| `db.backupDatabase(name)` | Backs a database up into the server's backups folder. [Backups](../backups.md) | `manage` |
| `db.listBackups(database?)` | The backups you may see. | |
| `db.restoreDatabase(database, id, name)` | Makes a new database `name` from a backup. | `admin` role |
| `db.deleteBackup(database, id)` | Deletes a backup. | `admin` role |
| `downloadBackup(db, database, id, folder)` | Node.js: writes a backup's files into a new or empty folder. | `admin` role |
| `uploadBackup(db, folder, database)` | Node.js: sends such a folder back as a backup of `database`, to restore. | `admin` role |
| `downloadBackupTo(db, database, id, sink)`, `uploadBackupFrom(db, source, database)` | The same anywhere, Studio's browser too: writes a backup's files through a `BackupSink`, and uploads them from a `BackupSource`. | `admin` role |
| `db.backupFiles(database, id)`, `db.readBackupFile(...)`, `db.startBackupUpload(database)`, `db.writeBackupUpload(...)`, `db.finishBackupUpload(...)`, `db.cancelBackupUpload(...)` | The steps of a download and an upload, one request each (protocol 1.19). | `admin` role |
| `db.readServerLog(after, limit)` | The server's request log from an entry on. [Monitoring](../monitoring.md) | administrator |
| `db.readMetrics()` | What the server has counted since it started. [Monitoring](../monitoring.md) | administrator |
| `db.limits()`, `db.setQueryCores(cores)`, `db.forgetQueryCores()` | The most threads one query may use on the server and where the number comes from (`LimitsState`), setting it while the server runs, and forgetting the number set (protocol 1.17). The server keeps it; a number of its configuration holds over it. [Changing the threads of a query](../security.md#changing-the-threads-of-a-query-while-the-server-runs) | administrator |
| `db.listSandbox()`, `db.openFolder(folder, writable?)`, `db.closeFolder(folder)`, `db.openHost(host)`, `db.closeHost(host)` | The folders and hosts queries may reach, and opening or closing them while the server runs (protocol 1.15). [Sandbox](../security.md#opening-folders-and-hosts-while-the-server-runs) | listing: any user, who sees what their grants cover; changes: administrator |
| `db.listSchemas()`, `db.addSchemaSite(site)`, `db.removeSchemaSite(site)`, `db.refreshSchemas(urls)`, `db.forgetSchemas(urls)` | Web sites schemas may be downloaded from, and the copies kept. [Schemas on the web](../validation.md#schemas-on-the-web) | administrator |

## Errors

| Class | When |
| --- | --- |
| `UrdrError` | The server refused a request: `code`, `message`, `span`, `fatal`, `isVersionConflict`, `isWriteConflict`. [Errors](errors.md) |
| `ConnectionClosedError` | The connection is closed or was lost. [Reconnecting](errors.md#reconnecting) |
| `Error` | Network and certificate problems from Node.js, and features the server is too old for. |

## Constants

| Name | Value |
| --- | --- |
| `DEFAULT_PORT` | `7878` |
| `CLIENT_VERSION` | The package version, such as `"0.3.1"`. |
| `PROTOCOL_VERSION` | The newest protocol version the client speaks, `{ major: 1, minor: 17 }`. |
| `MIN_PASSWORD_LENGTH` | `8` |
| `BULK_IMPORT_BYTES`, `COMPACT_AFTER_IMPORT_BYTES` | 16 MiB: the import size from which bulk mode and compaction start. |
