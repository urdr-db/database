# HTTP API

`urdr serve` answers a REST-style API under `/v1` on its TLS port, next to the WebSocket path `/ratatoskr` (work package P1-23, decision 75). It is for scripts, `curl` and languages without a Urdr driver (decision 13). The routes are described in [`http-api.openapi.json`](http-api.openapi.json) (OpenAPI 3.1); a test checks that it matches the routes the server serves.

> Pre-alpha. The API may change until 1.0. Queries run on the evaluator as far as it goes; unsupported constructs answer `urdr:NIMP0001` with status `501`.

## Logging in

Every request but the health check needs a user, sent in one of two ways:

- **HTTP Basic:** `Authorization: Basic base64(user:password)`. TLS protects the password on the way, and the server checks it against the stored SCRAM credential (`docs/security/authentication.md`). Each check costs some milliseconds of CPU, so for repeated requests use a token.
- **A token:** `POST /v1/tokens` with Basic returns `{"token": "…", "expires_in": 3600}`. Send it as `Authorization: Bearer …` for an hour. Tokens live in the server's memory only. A restart, `DELETE /v1/tokens/current` with the token, a new password for the user, or dropping the user ends them. A user holds at most 20 tokens at once; a new one ends their oldest. The same tokens log in over Ratatoskr with the `TOKEN` login, and Ratatoskr's `CreateToken` makes tokens this API takes (decision `login-tokens`).

A missing or wrong login gets `401` with `WWW-Authenticate: Basic`. What a user may do is the same as over the wire protocol (`docs/security/permissions.md`). A refusal is `403`.

**Limits on logging in.** At most 4 password checks run at once; a request that waits more than 2 seconds for one gets `429` with `urdr:HTTP0007`. After 5 failed logins from one address, that address must wait 1 second before the next login, then 2, 4 and so on up to 60 seconds, answered with `429`, `urdr:HTTP0006` and `Retry-After`. A successful login, or 15 minutes without a failure, starts the count again. Failed SCRAM logins on the Ratatoskr protocol count too, and an IPv6 address counts by its `/64`. Tokens are not limited this way.

**Browsers.** A browser keeps a Basic login and sends it on requests that other web sites make too. So the server refuses requests a browser marks `Sec-Fetch-Site: cross-site` (`403`, `urdr:HTTP0005`), and takes a query only as `application/json` (`415`, `urdr:HTTP0004` otherwise), which a browser sends across sites only after asking the server first, and the server never agrees.

**The request log.** Every request but the health check is written to the server's request log, like a Ratatoskr request, when it is answered: the user (or, for a failed login, the name given), the client's address, the method, path and status code, what it named, a query's first 4 KB and the number of items, and the error (decision `http-scope`, guide page [Security](guide/security.md)). A request body, a password or a token is never logged. In the log an HTTP request shows as the protocol request that does the same, such as `Execute` for `POST /v1/query`.

**Slow clients.** A request's head must arrive within 30 seconds of the server being ready for it; that also closes a connection idle for 30 seconds between requests. A request body may pause for at most 30 seconds (`408`, `urdr:HTTP0008`).

```sh
# With the self-signed certificate of `urdr init --self-signed`:
CA=urdr-data/tls/server.crt
curl --cacert $CA -u admin https://localhost:7878/v1/databases
TOKEN=$(curl -s --cacert $CA -u admin -X POST https://localhost:7878/v1/tokens | jq -r .token)
curl --cacert $CA -H "Authorization: Bearer $TOKEN" https://localhost:7878/v1/databases
```

## Routes

Every answer carries `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`. The API shares its origin with Urðr Studio, and a stored document, a stylesheet's result or a raw query result may be XHTML with scripts; these headers keep a browser that opens such an answer from running them as the server's own page.

| Method and path | Does | Success |
| --- | --- | --- |
| `POST /v1/tokens` | Make a token (Basic only) | `201`, JSON |
| `DELETE /v1/tokens/current` | End the token of this request | `204` |
| `GET /v1/databases` | Databases the user can see | `200`, list |
| `PUT /v1/databases/{database}` | Create a database | `201` |
| `DELETE /v1/databases/{database}` | Drop it, with everything in it | `204` |
| `GET /v1/databases/{database}/collections` | All collections the user may read, in path order | `200`, list |
| `GET /v1/databases/{database}/collections/{path}` | A collection's sub-collections and resources | `200` |
| `PUT /v1/databases/{database}/collections/{path}` | Create a collection (its parent must exist) | `201` |
| `DELETE /v1/databases/{database}/collections/{path}` | Drop it, with everything in it | `204` |
| `GET /v1/databases/{database}/documents/{path}` | Fetch an XML document or binary resource | `200` |
| `PUT /v1/databases/{database}/documents/{path}` | Store one | `204` |
| `DELETE /v1/databases/{database}/documents/{path}` | Delete one | `204` |
| `POST /v1/query` | Run a query | `200` |
| `POST /v1/transform` | Run an XSLT stylesheet | `200` |
| `POST /v1/validate` | Check a document against its schemas (XSD, RELAX NG, Schematron, DTD) | `200` |
| `POST /v1/databases/{database}/transactions` | Begin a transaction | `201`, JSON |
| `POST /v1/transactions/{id}/commit` | Commit it | `204` |
| `DELETE /v1/transactions/{id}` | Roll it back | `204` |
| `GET /v1/health` | Whether the server is up; no login | `200`, JSON |

`{path}` may contain `/`: `haller/1750` is a collection, `haller/1750/12.xml` a document in it.

**Storing.** A request body with an XML content type (`application/xml`, `text/xml` or any `…+xml`) is stored as an XML document. It must be well-formed, or the answer is `400` with `urdr:DOC0001`. Any other content type stores a binary resource, kept byte for byte. Documents and binary resources share one name space in a collection. `?mode=create` fails with `409` if the name exists; `?mode=replace` fails with `404` if it does not; the default, `upsert`, does either. Bodies may be as large as the server's document limit (512 MiB unless `[limits] document_size` says otherwise); a larger one answers `413`.

**Fetching.** An XML document comes back as `application/xml`, as stored in the sense of architecture invariant 21; a binary resource as `application/octet-stream`.

**Saving only if unchanged** (decision `conditional-store`). Every document and binary resource has a version. `GET` answers with it as an `ETag` header, a token in double quotes such as `"1f40"`, and so does a successful `PUT`; listings give the same token, without quotes, as `version`. Send it back as `If-Match` on `PUT` or `DELETE` to change the document only if nobody stored, deleted or created it since you read it. If someone did, the answer is `412` with `urdr:RES0004` and nothing changes. This is how an editor avoids overwriting someone else's work:

```sh
curl -sD - https://localhost:7878/v1/databases/dict/documents/haller/1.xml -u admin   # ETag: "1f40"
curl -X PUT -H 'Content-Type: application/xml' -H 'If-Match: "1f40"' --data-binary @1.xml \
  https://localhost:7878/v1/databases/dict/documents/haller/1.xml -u admin            # 204, or 412
```

`If-Match: *` stores only if the document exists and `If-None-Match: *` only if it does not, both answering `412` otherwise. Weak tags (`W/"…"`), lists of tags and `If-None-Match` with a tag are refused with `400` rather than ignored, so a request is never taken as guarded when it is not. A `?mode=` that contradicts the header, such as `?mode=create` with `If-Match: *`, is refused with `400`. The mode is checked before the tag: `?mode=create` on an existing document still answers `409`.

**Listings** answer in JSON, or in XML with `Accept: application/xml`:

```json
{"path": "haller",
 "collections": ["haller/1750"],
 "resources": [{"name": "1.xml", "kind": "xml", "size": 120,
                "created": "2026-11-19T23:40:49.123456Z", "changed": "2026-11-19T23:40:49.123456Z",
                "version": "1f40"}]}
```

```xml
<collection path="haller"><collection path="haller/1750"/><resource name="1.xml" kind="xml" size="120" created="…" changed="…" version="1f40"/></collection>
```

## Queries

`POST /v1/query` takes a JSON body, sent with `Content-Type: application/json`:

```json
{"query": "declare variable $word external; //lemma[. = $word]/ancestor::entry/@num",
 "language": "xquery",
 "context": {"database": "dict", "path": "haller/1.xml"},
 "variables": {"word": "všemír"},
 "timeout_ms": 5000,
 "cores": 1,
 "timezone": "+01:00"}
```

Only `query` is required. `language` is `xquery` (the default) or `xpath`. `context` names the document that is the initial context item. `cores` is the most threads the query runs the turns of its loops on: without it, or with 0, the server's number holds (`limits.query_cores`), and a request can ask for fewer, never for more. The answer is the same for every number (decision `query-cores`). `timezone` is the implicit timezone for this query, an offset such as `+01:00`, `-05:00` or `Z`: dates and times written without a timezone are taken to be in it, and `current-dateTime()` reports it. Without it the server's `timezone` setting holds, which is UTC unless configured (decision `implicit-timezone`). `variables` binds external variables by local name, or `Q{uri}name`. A value can be:
- a string, number or boolean;
- an array, which is a sequence;
- `null`, which is the empty sequence;
- `{"type": "xs:date", "value": "2026-11-19"}` for another atomic type;
- `{"xml": "<a/>"}` for a document;
- `{"json": "…"}` for parsed JSON.

User input belongs in variables, never in the query text.

The answer depends on `Accept`:

- **JSON** (the default, `application/json`) is a JSON array with one member per result item, each serialized with the JSON output method: `["1"]`, `[1, "x", true]`. An element or document is a plain JSON object (decision `xml-to-json`, mapping in [`docs/xml/serialization.md`](xml/serialization.md#xml-as-plain-json)): `<entry num="1"><lemma>dům</lemma></entry>` gives `{"entry": {"@num": "1", "lemma": "dům"}}`. Two query-string options change it:
  - `?arrays=sense,example` makes elements with these names arrays even when one occurs alone, so a client can always read `entry.sense[0]`;
  - `?json=w3c` gives each element or document as a string of its XML, as Serialization 3.1 describes; `?json=direct` is the default.
- **XML** (`application/xml`) is one well-formed document, whatever the query returns. Each item is wrapped in an `item` element in the namespace `urn:urdr:results`. Its `kind` says what the item is. Atomic values also carry `type`.

  ```xml
  <r:results xmlns:r="urn:urdr:results">
    <r:item kind="element"><lemma>všemír</lemma></r:item>
    <r:item kind="attribute">1</r:item>
    <r:item kind="atomic" type="xs:integer">3</r:item>
  </r:results>
  ```

  Elements, documents (without their XML declaration), text, comments and processing instructions are written as they are. Attributes give their value. Atomic values, maps and arrays become escaped text.

- **Raw** (`?output=raw`) is the whole result serialized as the query itself says, as one document, with the media type that goes with it (decision `http-scope`). It is for queries that make a page, a text or a CSV file, declared in the query's prolog after binding the `output` prefix, which XQuery does not predeclare (`declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";`): `declare option output:method "html"` answers `text/html; charset=UTF-8`, `"text"` answers `text/plain`, `"xml"` (also when the query declares no method) `application/xml`, `"json"` `application/json`; `declare option output:media-type` gives another type, and `output:encoding` another character set. `Accept`, `json` and `arrays` do not apply. Adjacent atomic values are joined by a space, or by `output:item-separator`; JSON output must be one item (`err:SERE0023` otherwise). Without `?output=raw` nothing changes. The answer carries `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`, so that a browser that opens it does not run its scripts as the server's own page.

  ```sh
  curl --cacert $CA -u admin -H 'Content-Type: application/json' \
    'https://localhost:7878/v1/query?output=raw' \
    -d '{"query": "declare namespace output = \"http://www.w3.org/2010/xslt-xquery-serialization\"; declare option output:method \"html\"; <html><body><h1>{count(collection(\"dict\")//entry)}</h1></body></html>"}'
  ```

The whole result is computed before the answer starts, under the server's memory and result-size limits (`docs/server.md`, "Limits").

## Transactions

Each request is a transaction of its own, unless it names an open one (work package U-06; the wire protocol's §4e works the same way). `POST /v1/databases/{database}/transactions` begins one and answers `201` with its id, `{"id": "kq3…"}`. Requests that send the id as `Urdr-Transaction` are its steps: `GET`, `PUT` and `DELETE` on documents of that database, `GET` on its collections, which then lists what the transaction sees (decision `xml-export`), and `POST /v1/query`. They see the transaction's earlier steps, and nobody else sees them until `POST /v1/transactions/{id}/commit`, which saves everything at once and answers `204`. `DELETE /v1/transactions/{id}` throws everything away, and answers `204` also when there is nothing left to roll back.

```sh
T=$(curl -s -X POST https://localhost:7878/v1/databases/dict/transactions -u admin | jq -r .id)
curl -X PUT -H "Urdr-Transaction: $T" -H 'Content-Type: application/xml' --data-binary @1.xml \
  https://localhost:7878/v1/databases/dict/documents/haller/1.xml -u admin
curl -X POST -H "Urdr-Transaction: $T" -H 'Content-Type: application/json' \
  -d '{"query": "delete node doc(\"dict/haller/2.xml\")//sense[2]"}' https://localhost:7878/v1/query -u admin
curl -X POST https://localhost:7878/v1/transactions/$T/commit -u admin                  # 204
```

- **Whose.** Only the user who began a transaction can use it. To anyone else its id answers `404` with `urdr:TXN0003`, as an ended one does. A user may hold 16 open at once; one more is refused with `429` and `urdr:HTTP0010`.
- **How long.** HTTP has no connection to end with, so a transaction stays open until it is committed or rolled back, or until no step used it for the server's transaction timeout (five minutes unless `[limits] transaction_idle_time` says otherwise). Then it is rolled back, and its id answers `404`.
- **Conflicts.** When two transactions change the same document, the second to write it gets `409` with `urdr:TXN0001`, and its transaction is rolled back; begin again and retry. A step that fails before it changed anything (a missing document, a query error) leaves the transaction open.
- **One database.** A document step on another database answers `400` with `urdr:TXN0002`; so does an update query that would change one. Queries may read other databases as they are now.
- **Steps take turns.** Steps of one transaction run one at a time.
- **Binary resources too.** A `PUT` with a non-XML content type stores a binary resource as a step, and `GET` in the transaction returns it, like an XML document.

Every query answer carries `Urdr-Documents-Changed`: how many stored documents an update query created, changed, renamed or deleted, `0` for others.

## Stylesheets

`POST /v1/transform` runs an XSLT stylesheet (decision `transform-request`; guide page [Running XSLT stylesheets](guide/xslt.md)). Like a query, it takes a JSON body sent with `Content-Type: application/json`:

```json
{"stylesheet": {"database": "dict", "path": "xsl/entry.xsl"},
 "source": {"database": "dict", "path": "entries/water.xml"},
 "parameters": {"title": "Headword"},
 "timeout_ms": 5000}
```

Only `stylesheet`, with `database` and `path`, is required. Either object may add `"text"`: the document's text, sent instead of stored and read as if stored at its path, so the stylesheet's imports and includes resolve as they would for the stored one. A source may also be only `{"text": "…"}`. Without a source the stylesheet needs an initial template: `initial_template` names one (`main` or `Q{uri}main`), and `initial_mode` picks the mode templates are applied in. `parameters` sets the stylesheet's top-level `xsl:param`s, written as query variables are. `"assertions": true` checks `xsl:assert` instructions, which are off otherwise. `timeout_ms` and `cores` are as for a query. Imports, includes and relative `doc()` URIs resolve against the stylesheet's path; `/database/path` names a document of any database. Running needs `read` on the stylesheet, its modules and the source.

The answer is the principal result as the stylesheet's output definition writes it, with its media type: `text/html; charset=utf-8` for the `html` method, `application/xml` for `xml`, `text/plain` for `text`. Nothing is stored. A stylesheet that writes more results with `xsl:result-document` gets the header `Urdr-Result-Documents` with their number. `?results=all` answers with every result in JSON instead, the principal one first with an empty `href`:

```json
{"results": [{"href": "", "method": "html", "media_type": "text/html", "encoding": "UTF-8", "data": "<section>…</section>"},
             {"href": "entries/water.html", "method": "html", "media_type": "text/html", "encoding": "UTF-8", "data": "<p>water</p>"}]}
```

`data` is the result as text; a stylesheet whose output names an encoding other than UTF-8 should be run without `results=all`. That answer also has `"messages"`: the text of each `xsl:message`, and of each failed `xsl:assert`, as XML, and each warning a mode asked for (`warning-on-no-match`, `warning-on-multiple-match`) as text starting with `warning: `, in the order the stylesheet made them. When the transformation fails, the error answer carries `"messages"` too, so a terminating `xsl:message` says why; the principal-only answer has no messages. XSLT errors answer `400` with their W3C code (`err:XTSE0010`) and the place in the stylesheet in the message; the other errors are those of queries.

## Validation

`POST /v1/validate` checks a document against its schemas, in XML Schema, RELAX NG (with embedded Schematron rules), Schematron and DTD, without storing anything (decision `validate-request`; guide page [Checking documents against a schema](guide/validation.md)). It takes a JSON body, sent with `Content-Type: application/json`:

```json
{"database": "archive", "path": "letters/1752.xml", "schema": "../schemas/letters.xsd"}
```

`database` and `path` are required. Without `text`, the stored document is checked; with `"text": "…"`, that text is checked as if stored at `path`. `schema` names the schema as `/database/path` or relative to `path`; `"allow_http": true` lets the server download schemas on plain `http:` from listed sites, which a client sends only after the user agreed, told that such a download can be read and changed on the way and that the server's copy is then used by everyone (decision `schema-sources`); without it, every schema the document's `xml-model`, `xsi:schemaLocation`, `xsi:noNamespaceSchemaLocation` or DOCTYPE hint names is used, each in its own language ([Which schema is used](guide/validation.md#which-schema-is-used)). Checking needs `read` on the document's collection and on each schema. The answer is a report:

```json
{"status": "invalid", "schemas": ["/archive/schemas/letters.xsd"],
 "issues": [{"constraint": "cvc-datatype-valid.1.2.1", "path": "/letters[1]/letter[2]/@n",
             "message": "'twelve' is not a valid xs:integer",
             "language": "xsd", "severity": "error"}],
 "note": "", "languages": ["xsd"], "http_schemas": []}
```

`status` is `valid`, `invalid` or `no-schema`; with `no-schema`, `note` says why nothing was checked (the document names no schema, or names one that is not stored); otherwise it says what was left out, or is empty. Each issue's `language` is `xsd`, `relax-ng`, `schematron` or `dtd`, and its `severity` `error`, `warning` or `info`: Schematron checks marked as advice are warnings and information and leave the status `valid`. `languages` lists the languages checked. `http_schemas` lists plain `http:` schemas that were not downloaded because `allow_http` was not set and the server has no copy. A schema on the web is downloaded once from a site the administrator lists and kept (decision `schema-sources`); one on another site answers `403` with `urdr:PERM0001`, and one whose download fails `400` with `urdr:SCHM0001`. A path gives each element's position among its same-named siblings. A text that is not well-formed answers `400` with `urdr:DOC0001`, a schema that is not a usable schema `400` with `urdr:SCHM0001`, and a missing document `404`.

## Health check

`GET /v1/health` (or `HEAD`) answers `200` with `{"status": "ok"}` while the server is up, for containers and load balancers (decision `http-scope`). It needs no login and tells nothing else, not even the server's version. It is not written to the request log and not counted in the metrics, since a load balancer asks every few seconds. Like the rest of the API it is served over TLS, so a check from a load balancer either trusts the server's certificate or skips checking it for this one request.

```sh
curl --cacert $CA https://localhost:7878/v1/health
```

## Errors

Errors answer with a status and a JSON body: `{"code": "urdr:RES0001", "message": "…"}`.

| Status | Codes |
| --- | --- |
| `400` | query errors (`err:…`), `urdr:RES0003` (bad name), `urdr:DOC0001` (not well-formed), `urdr:HTTP0001` (bad request), `urdr:TXN0002` (another database), `urdr:UPD0001` |
| `401` | `urdr:AUTH0001`: no or wrong login |
| `403` | `urdr:PERM0001`, `urdr:HTTP0005` (a cross-site request) |
| `404` | `urdr:RES0001`, `urdr:HTTP0003` (no such route), `urdr:TXN0003` (no such open transaction) |
| `406` | `urdr:HTTP0002`: neither JSON nor XML is acceptable |
| `408` | `urdr:HTTP0008`: the request body stopped arriving |
| `409` | `urdr:RES0002`, `urdr:TXN0001` (another transaction changed the document first; retry) |
| `412` | `urdr:RES0004`: the document changed since the version in `If-Match` was read, or an `If-Match: *` or `If-None-Match: *` did not hold |
| `413` | `urdr:HTTP0009`: the request body is larger than the server accepts |
| `415` | `urdr:HTTP0004`: a query or transformation not sent as `application/json` |
| `422` | `urdr:LIMT0001`, `urdr:LIMT0002`: the query hit a server limit |
| `429` | `urdr:HTTP0006` (too many failed logins from this address), `urdr:HTTP0007` (too many logins at once), with `Retry-After`; `urdr:HTTP0010` (too many open transactions) |
| `500` | `urdr:STOR0001` |
| `501` | `urdr:NIMP0001` |
| `503` | `urdr:LIMT0005`: the queries running now hold all the memory the server gives queries; nothing was changed, send it again later (decision `query-memory-budget`) |
| `504` | `urdr:TIME0001`: the query ran out of time |
