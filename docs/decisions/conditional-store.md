# Saves can require the version they read

Taken on 21 Nov 2026 by Martin, for the whole database (gap list, "Conditional saves"); Studio's XML editor is the first user.

Every stored document and binary resource has a **version**, an opaque token. Every store gives the document a new version that neither it nor any other document of the database had before: today the token is the catalog ID the store already allocates, which is never reused (not after a delete, a restart or a compaction), so no change to the file format is needed. A rename keeps the version. Clients compare versions for equality only; their form may change between releases, for example once XQuery Update changes documents in place.

A store or delete may name the version it expects. The database then stores or deletes only if the document is still at that version: nobody stored, deleted or created it since. Otherwise it does nothing and fails with `urdr:RES0004`, which HTTP answers with `412 Precondition Failed`. A document that no longer exists fails the same way. The store mode is checked first, so `create` still fails with `urdr:RES0002` and `replace` with `urdr:RES0001`. The check and the write run as one job on the database's thread, so no other store can come between them.

Versions travel everywhere a document does:

- **Ratatoskr:** `StoreDocument.expected_version` and `DeleteDocument.expected_version`; `ResourceDone.version` after a store (the new version) and a retrieve (the version of the bytes sent, from the same snapshot); `ResourceEntry.version` in listings.
- **HTTP:** `ETag` on `GET` and on `PUT`'s answer; `If-Match: "tag"` on `PUT` and `DELETE`; `If-Match: *` (only if it exists) and `If-None-Match: *` (only if it does not). Forms the server cannot honour, such as weak tags or lists, are refused with `400` rather than ignored. Listings carry `version`.
- **Clients:** the Rust client's `store_document_if`, `retrieve_document_versioned` and `delete_document_if`; the TypeScript client's `expectedVersion` option on `storeDocument` and `deleteDocument`, `retrieveDocumentVersioned` and `retrieveDocumentTextVersioned`, and `UrdrError.isVersionConflict`. The shell's `\ls` shows versions, and `\store DB PATH FILE VERSION` and `\delete DB PATH VERSION` take one.

Chosen over a plain number (clients would sort or do arithmetic on it, and TypeScript loses precision above 2^53), a hash of the content (every store pays for hashing, which slows big imports) and the "changed" time (two stores in one microsecond, or a clock set back, would match). Deletes are covered because a blind delete loses another person's edit as surely as a blind overwrite. A new code was chosen over reusing `urdr:RES0002` (HTTP 409), so a client can tell "someone else edited this" from "that name is taken".

**Known gap.** A database restored from a backup starts again from the backup's IDs. If it is restored under the name of a database that kept changing after the backup was taken, a version read before the restore could, rarely, match a different document after it. Clients should read documents again after a restore.
