# Using Urdr over HTTP

This part of the guide is for people who want to reach Urdr from a
language that has no Urdr client: Python, R, a shell script, or
anything else that can make web requests. It uses Urdr's **HTTP API**,
which the server offers next to its own protocol, on the same port.

An HTTP API works like a web site made for programs instead of people.
Each thing you can do has an address, such as
`https://localhost:7878/v1/query`, and you ask for it the way a browser
asks for a page: you send a request (`GET` to read, `PUT` to store,
`POST` to run something, `DELETE` to remove) and get back an answer
with a **status code** (`200` means it worked, `404` that something was
not found) and a body, usually JSON. No driver to install: `curl` on the
command line and Python's [`requests`](https://requests.readthedocs.io)
library are all the examples here use.

The pages in this part:

1. **Using Urdr over HTTP** (this page): certificates, logging in with
   a password or a token, and a small Python helper the other pages use.
2. [Running queries](queries.md): XQuery and XPath, user input as
   variables, JSON, XML and raw answers, time limits, XSLT and
   validation.
3. [Storing and fetching documents](documents.md): databases,
   collections, documents, safe saving with versions, and transactions.
4. [Errors](errors.md): status codes and error codes, and which are
   worth retrying.
5. [Example: a catalog tool in Python](example-app.md): a complete
   script that puts it all together.

Every address, header and option is listed in the
[HTTP API reference](../../http-api.md); these pages explain how to use
them. The examples use the `library` database of
[Your first database](../first-database.md): a collection `books` with
the document `books/catalog.xml`. They were run against Urdr 0.4.0 with
`curl` and Python 3.13 with `requests` 2.34.

## HTTP or a client?

The HTTP API covers what most scripts need: queries, documents,
transactions, XSLT and validation. The [TypeScript](../typescript/connecting.md)
and [Rust](../rust/connecting.md) clients can do more, and some things
only they can do:

- **streaming** a large result item by item, and **cancelling** a
  running query while keeping the connection (over HTTP the whole answer
  is made before it is sent, and closing the connection stops the query);
- **explain**, which shows how a query would run;
- **indexes**, **users and grants**, **backups**, **compaction** and the
  server's log (do these with `urdr shell` or a client);
- **a login that never sends the password** (see below).

[What works today](../what-works.md) has the full table.

## Certificates

Urdr only speaks HTTPS, the same encryption web sites use. Encryption
alone is not enough: your program also has to be sure it is talking to
*your* server and not to someone in between. It checks that with the
server's **certificate**, a small file that says "I am `localhost`" (or
`db.example.org`) and is signed by someone your program trusts.

- **A certificate from a public authority**, such as Let's Encrypt or
  your university's IT (see
  [Running a server in production](../production.md)), is trusted by
  `curl` and Python already. Nothing to do.
- **A self-signed certificate**, which `urdr init --self-signed` makes
  for development, is trusted by nobody until you say so. Point your
  program at the server's `urdr-data/tls/server.crt` (with Docker, copy
  it out first: `docker cp urdr:/data/tls/server.crt .`).

```sh
CA=urdr-data/tls/server.crt
curl --cacert $CA https://localhost:7878/v1/health
# {"status":"ok"}
```

Without `--cacert`, `curl` stops with
`SSL certificate problem: self-signed certificate`, and Python with
`CERTIFICATE_VERIFY_FAILED`. That is the check working.

**Never turn the check off**: no `curl -k` (`--insecure`) and no
`verify=False` in Python. The password or token you send is then
readable by anyone in between. If the check fails, fix the certificate
or point at the right file instead.

The name you connect to must be a name on the certificate.
`urdr init --self-signed --hostname localhost` makes one for
`localhost`, so `https://127.0.0.1:7878` fails the check; use
`https://localhost:7878`, or make the certificate with the name you
use.

`/v1/health` answers without a login. It is there for load balancers
and for checking that the server is up.

## Logging in

Every other request needs a user. There are two ways to send one.

**A password**, with HTTP Basic login: the user name and password go
with every request, encrypted by HTTPS.

```sh
curl --cacert $CA -u "admin:$URDR_PASSWORD" https://localhost:7878/v1/databases
# ["library"]
```

**A token**, which is better for anything that sends more than a few
requests. You send the password once to `POST /v1/tokens` and get back
a token, a long random string that works as a temporary password for an
hour. Then you send the token instead:

```sh
TOKEN=$(curl -s --cacert $CA -u "admin:$URDR_PASSWORD" -X POST \
  https://localhost:7878/v1/tokens | jq -r .token)
curl --cacert $CA -H "Authorization: Bearer $TOKEN" https://localhost:7878/v1/databases
curl --cacert $CA -H "Authorization: Bearer $TOKEN" -X DELETE \
  https://localhost:7878/v1/tokens/current   # ends the token when you are done
```

Why a token is better:

- **The password travels once**, not with every request. The clients
  and the shell log in so that the password never travels at all
  (SCRAM); HTTP Basic cannot do that, so the less often it is sent,
  the better.
- **It is fast.** Checking a password is deliberately slow, a few
  milliseconds of work for the server each time, so that guessing
  passwords is slow too. A token is checked at once.
- **It ends by itself** after an hour, and at once with
  `DELETE /v1/tokens/current`, a server restart, a new password, or when
  the user is dropped. A user can hold 20 tokens at a time; a new one
  ends the oldest.

Treat a token as you would the password: do not log it or put it in a
URL.

Wrong credentials answer `401` with `urdr:AUTH0001`. After 5 failed
logins from one address, the server makes that address wait, from 1
second up to a minute, and answers `429` with a `Retry-After` header in
the meantime ([Users, security and limits](../security.md)). So a
script with a wrong password should stop, not try again in a loop.

### Which user should a script log in as?

Do not use `admin` in a script. Create a user for it with only the
rights it needs, so a mistake cannot drop databases. Users and grants
are not part of the HTTP API; make them once in the shell:

```
urdr> \create-user catalog-app
urdr> \grant write library to user catalog-app
```

`read` lets a user query and fetch, `write` adds storing and changing,
and `manage` adds creating and dropping collections. Keep the password
out of your script: read it from an environment variable, as the
examples here do with `URDR_PASSWORD`.

## From Python

With [`requests`](https://requests.readthedocs.io)
(`pip install requests`), a request looks like this:

```python
import os
import requests

CA = "urdr-data/tls/server.crt"
login = ("catalog-app", os.environ["URDR_PASSWORD"])

r = requests.get("https://localhost:7878/v1/databases", auth=login, verify=CA, timeout=60)
r.raise_for_status()
print(r.json())  # ['library']
```

`verify` names the certificate file to trust; leave it out for a server
whose certificate a public authority signed. `timeout` (in seconds)
keeps a script from waiting forever if the server never answers.

Pass `verify` on **each request**, as above, rather than setting it
once on a `requests.Session`: when the environment variable
`REQUESTS_CA_BUNDLE` or `CURL_CA_BUNDLE` is set, as it is on many
company and university machines, it silently wins over the session's
setting, and the check fails with `CERTIFICATE_VERIFY_FAILED`.

### A small helper

The other pages use this helper. It logs in with a token, renews the
token when it expires, sends `verify` and a time limit with every
request, and turns error answers into Python exceptions. Save it as
`urdr_http.py` next to your script:

```python
"""A small helper for Urdr's HTTP API, built on requests."""
import requests


class UrdrError(Exception):
    """An error answer from Urdr: its HTTP status, error code and message."""

    def __init__(self, response):
        try:
            body = response.json()
        except ValueError:
            body = {}
        self.status = response.status_code
        self.code = body.get("code", f"HTTP {response.status_code}")
        self.message = body.get("message", response.text)
        self.messages = body.get("messages", [])  # xsl:message texts, for failed transforms
        self.retry_after = response.headers.get("Retry-After")
        super().__init__(f"{self.code}: {self.message}")


class Urdr:
    """One Urdr server, logged in with a token that is renewed when it expires."""

    def __init__(self, url, user, password, ca=True, timeout=60):
        self.url = url.rstrip("/") + "/v1"
        if not ca:
            raise ValueError("ca must be a certificate file or True; never turn checking off")
        self.ca = ca  # the server's certificate file, or True for the system's list
        self.timeout = timeout  # seconds to wait for an answer
        self._login = (user, password)
        self.http = requests.Session()
        self._new_token()

    def _new_token(self):
        r = self.http.post(self.url + "/tokens", auth=self._login,
                           verify=self.ca, timeout=self.timeout)
        if r.status_code != 201:
            raise UrdrError(r)
        self.http.headers["Authorization"] = "Bearer " + r.json()["token"]

    def request(self, method, path, **kwargs):
        """Sends one request; raises UrdrError for an error answer."""
        r = self.http.request(method, self.url + path, verify=self.ca,
                              timeout=self.timeout, **kwargs)
        if r.status_code == 401:  # the token expired (after an hour) or the server restarted
            self._new_token()
            r = self.http.request(method, self.url + path, verify=self.ca,
                                  timeout=self.timeout, **kwargs)
        if r.status_code >= 400:
            raise UrdrError(r)
        return r

    def query(self, query, context=None, variables=None, transaction=None, **options):
        """Runs a query; returns the list of result items, as JSON values."""
        body = {"query": query, **options}
        if context:
            body["context"] = {"database": context[0], "path": context[1]}
        if variables:
            body["variables"] = variables
        headers = {"Urdr-Transaction": transaction} if transaction else {}
        return self.request("POST", "/query", json=body, headers=headers).json()

    def close(self):
        """Ends the token and the session."""
        try:
            self.request("DELETE", "/tokens/current")
        finally:
            self.http.close()
```

```python
import os
from urdr_http import Urdr

db = Urdr("https://localhost:7878", "catalog-app", os.environ["URDR_PASSWORD"],
          ca="urdr-data/tls/server.crt")
print(db.query("1 + 1"))  # [2]
db.close()
```

The helper keeps the password in memory so it can get a new token when
the old one ends. If that is not acceptable for your program, drop
`_login` after the first token and log in again by hand when a request
fails with `401`.

`requests.Session` reuses the HTTPS connection between requests, so
keep one `Urdr` object for the whole script rather than making one per
request.

## From other languages

Nothing here is specific to Python. In R, `httr2` sends the same
requests (`req_auth_bearer_token`, `req_body_json`, `req_options(cainfo
= "server.crt")`); in a shell script, `curl` and `jq` as above. What
matters is the same everywhere: check the certificate, log in with a
token, send queries as JSON, and pass user input as variables.

## Reference

- Every route, header and option: [HTTP API reference](../../http-api.md),
  and as an OpenAPI description:
  [`http-api.openapi.json`](../../http-api.openapi.json), which tools
  such as Swagger UI or code generators read.
- Logins and limits: [Users, security and limits](../security.md).
