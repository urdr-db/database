# Rust client reference

Every public function and method of `urdr-client` 0.4.0, in one place,
with a link to where it is explained. The types and their fields are
documented in the crate itself: run `cargo doc -p urdr-client --open`
in the Urdr repository, or let your editor show them as you type.

`db` is a `Client`, from `Client::connect`. Methods that change or read
data take the database name first, then a path inside it. Every method
that talks to the server is `async` and returns
`Result<_, ClientError>`; the others are marked "(not async)". "Needs"
names the right the logged-in user must have; without it the call fails
with `urdr:PERM0001`.

Types named `v1::...` are the protocol's own messages, re-exported as
`urdr_client::v1`.

## Connecting

| Call | What it does |
| --- | --- |
| `Client::connect(&options)` | Opens a TLS connection and logs in. [Connecting](connecting.md#every-connection-setting) |
| `ConnectOptions::new(address, username, password)` | Options with the defaults: the system's certificates, 16 MiB frames, 30 s to connect and log in (not async). |
| `db.close()` | Says goodbye and closes the connection; takes the client by value. |
| `db.user()` | The logged-in user (not async). |
| `db.welcome()` | What the server said when connecting: `version` (protocol), `server_version`, `languages`, `auth_mechanisms` and more (not async). |
| `db.create_token()` | A login token for this user, valid an hour: `v1::Token { token, expires_in_seconds }`. [Login tokens](connecting.md#login-tokens) |
| `db.revoke_token(token)` | Ends a login token early. |

## Queries

| Call | What it does |
| --- | --- |
| `db.query(&query)` | Runs a query and collects its items: `QueryResult { items, elapsed_micros, documents_changed }`. [Running queries](queries.md) |
| `db.query_stream(&query)` | Runs a query and hands out its items as they arrive: a `QueryStream`. [Streaming](queries.md#large-results-streaming) |
| `stream.next()` | The next `Item`, or `None` at the end. |
| `stream.cancel()` | Stops the query on the server; `true` if it was stopped. [Cancelling](queries.md#cancelling) |
| `stream.elapsed_micros()`, `stream.documents_changed()` | The figures, once the stream has ended (not async). |
| `db.explain(&query)` | The plan the server would use, as text. [Explain](queries.md#seeing-how-a-query-runs-explain) |
| `Query::new(text)` | A query with the defaults; then `.context`, `.variable`, `.language`, `.language_version`, `.output`, `.parameter`, `.timeout_ms` and `.cores` (not async). [Every query option](queries.md#every-query-option) |
| `item.text()` | An item's bytes as a `String`; also `item.data`, `item.kind` and `item.type_name` (not async). [What comes back](queries.md#what-comes-back) |

## XSLT

| Call | What it does |
| --- | --- |
| `db.transform(&transform)` | Runs a stylesheet; returns every result, the main one first. [Transforming with XSLT](xslt.md) |
| `db.transform_with_messages(&transform, &mut messages)` | The same, and collects the text of each `xsl:message`. |
| `Transform::stored(database, path)`, `Transform::sent(database, path, text)` | A run of a stored or a sent stylesheet; then `.source`, `.source_text`, `.param`, `.initial_template`, `.initial_mode`, `.timeout_ms` and `.assertions` (not async). [Every transform option](xslt.md#every-transform-option) |

## Databases, collections and documents

| Call | What it does | Needs |
| --- | --- | --- |
| `db.create_database(name)` | Creates a database. [Databases and collections](documents.md#databases-and-collections) | `create-database` |
| `db.drop_database(name)` | Drops a database with everything in it. | `manage` |
| `db.list_databases()` | The databases you may read, by name. | |
| `db.create_collection(database, path)` | Creates a collection; its parent must exist. | `manage` |
| `db.drop_collection(database, path)` | Drops a collection with everything in it. | `manage` |
| `db.list_collection(database, path)` | One level: `Listing { collections, resources }`; `""` for the top. | `read` |
| `db.store_document(database, path, mode, data)` | Stores an XML document; returns its new version. [Storing](documents.md#storing-a-document) | `write` |
| `db.store_document_if(database, path, mode, data, expected)` | The same, only if it is still at version `expected`. [Saving safely](documents.md#saving-safely-when-several-people-edit) | `write` |
| `db.store_binary_if(database, path, mode, data, expected)` | Stores a file byte for byte. [Binary files](documents.md#binary-files-and-query-files) | `write` |
| `db.retrieve_document(database, path)` | A document's bytes. | `read` |
| `db.retrieve_document_versioned(database, path)` | Its bytes and version. | `read` |
| `db.retrieve(database, path)` | A document or binary file: `Retrieved { data, version, kind }`. | `read` |
| `db.delete_document(database, path)` | Deletes a document or file. | `write` |
| `db.delete_document_if(database, path, expected)` | The same, only if it is still at version `expected`. | `write` |
| `db.import(source, database, collection)` | Loads a file or folder tree: `ImportReport`. [Loading a folder](documents.md#loading-a-folder) | `write` |
| `db.import_with(source, database, collection, options)` | The same, choosing the bulk mode and compaction. | `write` |
| `urdr_client::import_kind(path)` | How an import would store a file: `Xml`, `Binary` or `Skip` (not async). | |
| `db.validate(database, path, data, schema)` | Checks a text against its schema without storing it: `v1::ValidationReport`. [Checking](documents.md#checking-a-document-against-a-schema) | `read` |
| `db.describe_schema(database, path, data, schema)` | What the schema allows for each element: `v1::SchemaOutline`. | `read` |
| `db.set_allow_http_schemas(agreed)`, `db.allows_http_schemas()` | Lets `validate` and `describe_schema` download schemas over plain `http:` once the user agreed; off by default (not async). [Validation](../validation.md) | |

## Transactions

| Call | What it does |
| --- | --- |
| `db.begin(database)` | Begins a transaction: a `Transaction` that borrows the client. [Transactions](documents.md#transactions-several-steps-saved-together) |
| `tx.query`, `tx.query_stream` | Queries in the transaction. |
| `tx.store_document`, `tx.store_document_if`, `tx.store_binary_if` | Stores in the transaction, without the database argument. |
| `tx.retrieve`, `tx.retrieve_document`, `tx.retrieve_document_versioned` | Reads as the transaction sees it. |
| `tx.delete_document`, `tx.delete_document_if` | Deletes in the transaction. |
| `tx.commit()` | Saves every step at once. |
| `tx.rollback()` | Throws every step away. |
| `tx.id()`, `tx.database()` | The transaction's id and database (not async). |
| `db.transaction(id, database)` | Picks up a transaction this connection began and has not ended (not async). |

## Indexes

| Call | What it does | Needs |
| --- | --- | --- |
| `db.list_indexes(database, collection)` | A collection's indexes, or every collection's for `""`: `Vec<v1::CollectionIndexes>`. | `read` |
| `db.create_fulltext_index(v1::CreateFullTextIndex { .. })` | Declares a full-text index. [Full-text search](../full-text.md) | `manage` |
| `db.drop_fulltext_index(database, collection, name)` | Drops one. | `manage` |
| `db.create_range_index(v1::CreateRangeIndex { .. })` | Declares a range index. [Indexes](../indexes.md) | `manage` |
| `db.drop_range_index(database, collection, name)` | Drops one. | `manage` |
| `db.set_value_index(database, collection, on)` | Turns a collection's value index off or on. | `manage` |
| `db.defer_value_index(database, collection)` | Turns the value index off for a big load. | `write` |
| `db.build_value_indexes(database, collection)` | Builds the deferred value indexes in one step. | `manage` on the database |

## Users, roles and grants

| Call | What it does | Needs |
| --- | --- | --- |
| `db.create_user(name, password)` | Creates a user; only a SCRAM credential is sent. [Which user](connecting.md#which-user-should-the-program-log-in-as) | `manage-users` |
| `db.set_password(name, password)` | Changes a password; anyone may change their own. | `manage-users`, or yourself |
| `db.drop_user(name)` | Drops a user. | `manage-users` |
| `db.list_users()` | Every user with their roles and grants: `Vec<UserInfo>`. | `manage-users` |
| `db.create_role(name)`, `db.drop_role(name)` | Creates or drops a role. | `manage-users` |
| `db.list_roles()` | Every role but `admin`, with its grants: `Vec<RoleInfo>`. | `manage-users` |
| `db.add_role(user, role)`, `db.remove_role(user, role)` | Gives or takes a role. | `manage-users` |
| `db.grant(&holder, &grant)`, `db.revoke(&holder, &grant)` | Gives or takes a right: `Holder::User(..)` or `Holder::Role(..)`, and `Grant::server`, `Grant::database` or `Grant::collection` with a `Privilege`. | `manage-users` |
| `db.privileges()` | Your own roles and grants. | |

## Running the server

| Call | What it does | Needs |
| --- | --- | --- |
| `db.compact_database(name)` | Shrinks a database's files: `v1::DatabaseCompacted`. [Compaction](../compaction.md) | `manage` |
| `db.check_indexes(name)` | Compares every index with the documents: `v1::IndexesChecked` (protocol 1.21). [Checking the indexes](../indexes.md#checking-the-indexes) | `manage` |
| `db.backup_database(name)` | Backs a database up: `v1::BackupInfo`. [Backups](documents.md#backups) | `manage` |
| `db.list_backups(database)` | The backups you may see; `""` for every database. | `manage` |
| `db.restore_database(database, id, name)` | A new database `name` from a backup. | `admin` role |
| `db.delete_backup(database, id)` | Deletes a backup. | `admin` role |
| `db.download_backup(database, id, folder)` | Writes a backup's files into a new or empty folder. | `admin` role |
| `db.upload_backup(folder, database)` | Sends such a folder back as a backup of `database`, to restore. | `admin` role |
| `db.backup_files(..)`, `read_backup_file(..)`, `start_backup_upload(..)`, `write_backup_upload(..)`, `finish_backup_upload(..)`, `cancel_backup_upload(..)` | The steps of a download and an upload, one request each (protocol 1.19). | `admin` role |
| `db.read_server_log(after, limit)` | The request log's entries after id `after`. [Monitoring](../monitoring.md) | `admin` role |
| `db.read_metrics()` | The server's counters: `v1::Metrics`. | `admin` role |
| `db.limits()`, `db.set_query_cores(cores)`, `db.forget_query_cores()` | The most threads one query may use on the server and where the number comes from (`v1::LimitsState`), setting it while the server runs, and forgetting the number set (protocol 1.17). The server keeps it; a number of its configuration holds over it. [Changing the threads of a query](../security.md#changing-the-threads-of-a-query-while-the-server-runs) | `admin` role |
| `db.list_sandbox()` | The folders and hosts queries may reach; users see what their grants cover (protocol 1.15). [Sandbox](../security.md#opening-folders-and-hosts-while-the-server-runs) | |
| `db.open_folder(folder, writable)`, `db.close_folder(folder)`, `db.open_host(host)`, `db.close_host(host)` | Opens or closes a folder (under a folder root) or a host to queries while the server runs. | `admin` role |
| `db.list_schemas()` | The schema sites and the kept copies of downloaded schemas. [Validation](../validation.md) | |
| `db.add_schema_site(site)`, `db.remove_schema_site(site)` | Lets schemas be downloaded from a site, or stops it. | `admin` role |
| `db.refresh_schemas(urls)`, `db.forget_schemas(urls)` | Downloads kept schemas again, or drops them. | `admin` role |

## Errors

| Type | What it is |
| --- | --- |
| `ClientError` | Every failure: `Server`, `Config`, `Io`, `Tls`, `Auth`, `Protocol` or `Closed`; `.code()` gives a server error's code. [Errors](errors.md) |
| `ServerError` | An error the server reported: `code`, `message`, `span`, `fatal`, `namespace_uri`; `.is_version_conflict()`. |

## Constants

| Name | Value |
| --- | --- |
| `DEFAULT_PORT` | `7878` |
| `MIN_PASSWORD_LEN` | `8` |
| `CANCELLED` | `"urdr:CANC0001"` |
| `ALPN` | `b"ratatoskr/1"`, the TLS protocol name the client asks for |
| `BULK_IMPORT_BYTES`, `COMPACT_AFTER_IMPORT_BYTES` | 16 MiB each: the size of XML from which an import defers the value index, and compacts at its end |
| `IMPORT_XML_EXTENSIONS`, `IMPORT_BINARY_EXTENSIONS` | The file extensions an import stores as XML, and byte for byte |
