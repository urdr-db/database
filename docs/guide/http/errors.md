# Errors over HTTP

Every error answer has two parts: an HTTP **status code**, which says
roughly what kind of problem it is, and a JSON body with Urdr's own
**error code** and a sentence:

```
HTTP/1.1 404 Not Found
Content-Type: application/json

{"code": "urdr:RES0001", "message": "document \"books/none.xml\" not found"}
```

Decide by the `code`, not by the status: several codes share a status
(`409` is both "already exists" and "write conflict", which call for
different handling). The `UrdrError` of the
[Python helper](connecting.md#a-small-helper) has both, as `e.status`
and `e.code`, and `e.message`.

`err:` codes are the W3C's own, the same in every XQuery and XSLT
processor; `urdr:` codes are Urdr's. The full list is on
[Error codes](../errors.md).

## The codes a script meets most often

| Status | Code | Means | What to do |
| --- | --- | --- | --- |
| `400` | `err:XPST0003` and other `err:` codes | The query is not valid XQuery, or failed while running. The message says where. | Fix the query. |
| `400` | `urdr:DOC0001` | Not well-formed XML. | Show the message: it says where the parser stopped. |
| `400` | `urdr:RES0003` | A bad name, such as a document outside any collection. | Fix the path. |
| `401` | `urdr:AUTH0001` | No login, a wrong password, or an expired token. | Check the credentials, or get a new token. Do not retry a password in a loop. |
| `403` | `urdr:PERM0001` | Logged in, but not allowed. | Grant the script's user the right it needs. |
| `404` | `urdr:RES0001` | Not found: database, collection or document. | Usually a 404 for your own users too. |
| `404` | `urdr:TXN0003` | The transaction is over (committed, rolled back, or idle for 5 minutes). | Begin a new one. |
| `409` | `urdr:RES0002` | Already exists. | Pick another name, or ignore it when you only wanted to make sure it exists. |
| `409` | `urdr:TXN0001` | Write conflict: another transaction changed the same document first; nothing was saved. | Run the whole transaction again ([below](#retrying)). |
| `412` | `urdr:RES0004` | Someone saved the document after you read it; nothing was stored. | Reload and merge, or ask the user. |
| `415` | `urdr:HTTP0004` | A query, transform or validation not sent as `application/json`. | Send the `Content-Type` header. |
| `422` | `urdr:LIMT0001`, `urdr:LIMT0002` | The query held too much in memory, its result is too big to send, or its function calls were nested too deeply; the message says which. | Return less, or page through it. Check that a recursive function ends. |
| `429` | `urdr:HTTP0006`, `urdr:HTTP0007` | Too many failed logins from this address, or too many logins at once. | Wait as long as `Retry-After` says. |
| `503` | `urdr:LIMT0005` | The server is busy: the queries running at the same time hold all the memory it lets queries hold together. Nothing was changed. | Send the same request again a little later. |
| `504` | `urdr:TIME0001` | The query ran out of time. | Make it cheaper, or raise `timeout_ms`. |

## Errors that are not Urdr's

Some failures never reach the server, so there is no error code:

- **The certificate check failed**: `curl` reports `SSL certificate
  problem`, Python raises `requests.exceptions.SSLError`. Point at the
  right certificate file ([Certificates](connecting.md#certificates)).
- **Nothing answers**: `curl: (7) Failed to connect`, Python's
  `requests.exceptions.ConnectionError`. The server is down, or the
  address or port is wrong.
- **No answer in time**: Python's `requests.exceptions.Timeout`, after
  the `timeout` you gave `requests`.

All three are `OSError`s in Python, so `except OSError` catches them
together.

## Retrying

Most errors will not go away by trying again. Three are worth retrying,
each in its own way:

- **`409` `urdr:TXN0001`**, a write conflict. Another writer got there
  first and nothing of yours was saved, so the same work again is safe.
  Retry the *whole* unit of work, from beginning the transaction, a
  few times with a short, growing, random pause:

  ```python
  import random, time

  for attempt in range(1, 6):
      tx = db.request("POST", "/databases/library/transactions").json()["id"]
      try:
          db.query(update, variables=values, transaction=tx)
          db.request("POST", f"/transactions/{tx}/commit")
          break
      except UrdrError as e:
          db.request("DELETE", f"/transactions/{tx}")  # already rolled back after a conflict
          if e.code != "urdr:TXN0001" or attempt == 5:
              raise
          time.sleep(0.02 * 2 ** attempt * random.random())
  ```

- **`429`** with `Retry-After`: wait that many seconds, then try once
  more. For logins this follows failed attempts, so check the password
  first.
- **Lost connections** (`ConnectionError`) for reads, which are safe to
  repeat. For a store or update whose answer was lost, you cannot know
  whether it was saved: fetch the document and compare its `ETag`
  before repeating it.

Do not retry a version conflict (`412`, `urdr:RES0004`) the same way:
there the user's edit was based on an old copy, and somebody has to
decide how to merge it.

## Turning errors into your own HTTP answers

A web service in Python that calls Urdr can pass most codes on as they
are, and treat everything else as a server error:

```python
PASS_ON = {"urdr:RES0001": 404, "err:FODC0002": 404, "urdr:RES0002": 409,
           "urdr:RES0004": 409, "urdr:TXN0001": 409, "urdr:PERM0001": 403,
           "urdr:DOC0001": 400, "urdr:TIME0001": 504}

def status_for(error):
    if isinstance(error, UrdrError):
        return PASS_ON.get(error.code, 500)
    return 503  # the database is unreachable
```

Log the message, but think twice before showing it to the public: it
can contain parts of your query.
