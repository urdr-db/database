# Ratatoskr wire protocol

Status: draft outline. The message schema format and full message definitions are work package P0-19 and need the maintainer's approval.

Licensed under Apache-2.0 (see `spec/LICENSE`) so that anyone can implement a client.

## Transport

- TCP with mandatory TLS 1.3 on its own port. WebSocket carrying the same frames for browsers.
- Plaintext only on localhost when explicitly enabled.

## Frames

Every frame is length-prefixed:

| Field | Size | Meaning |
| --- | --- | --- |
| length | u32, big-endian | Bytes that follow |
| type | u8 | Message type |
| flags | u8 | More-to-follow, compressed, and so on |
| request id | u32 | Correlates responses to requests; many requests share one connection |
| payload | length - 6 bytes | Message body |

## Message groups

| Group | Messages |
| --- | --- |
| Session | `Hello` (protocol version, features), `Auth` (SCRAM-SHA-256 or token), `Ready`, `Goodbye` |
| Query | `Prepare`, `Execute` (query, external variables, options such as `version` and output method), `ResultChunk`, `Cancel`, `Cursor` (fetch next page) |
| Transactions | `Begin` (isolation), `Commit`, `Rollback` |
| Resources | `Store`, `Retrieve`, `Delete`, `List` |
| Admin | database, collection, index, user and grant commands |
| Events | `Subscribe` / `Event` for change streams |
| Errors | `Error` with W3C error code, message and source span |

## Versioning

The client sends the major and minor versions it supports in `Hello`; the server picks the highest common one. Within a major version, changes are additive only.
