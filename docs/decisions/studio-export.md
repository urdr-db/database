# Studio exports into a folder, or as a zip

Taken on 28 Nov 2026 by Martin, for work package PR-04's Studio part, from a card ("How should Studio save a database export?", option "Folder if possible, else zip").

Studio's **Export** writes a database or a collection as `urdr export` does (decision `xml-export`), through the TypeScript client's `exportTo`, which `exportPath` in Node.js now uses too, so all three write the same files and manifest.

- **Into a folder where the browser can open one.** Chrome, Edge and the desktop app write straight into a folder the user picks, which must be empty, a file at a time: an export of any size, and nothing held in memory but one document.
- **Else a zip.** Firefox and Safari cannot write folders, so they download a zip holding one folder named after the database (and collection), built in memory with Studio's own zip writer. That writer has no ZIP64, so a zip holds at most 4 GB; a larger export stops with a message that names Chrome, Edge and `urdr export`.
- Chosen over always a zip (memory and the 4 GB limit for everyone) and over folders only (no export at all in Firefox and Safari).
- **Never overwrite.** A folder with anything in it is refused. A name already taken in a folder, whatever its case, stops the export with the message `urdr export` gives, since a disk that takes `A.xml` and `a.xml` as one name would otherwise overwrite one with the other; in a zip, which may be unpacked on such a disk, the same. On a Linux disk `urdr export` keeps both.
- **Back in.** Upload folder imports an export's folder as it was exported, with its declared indexes, and now says how many it declared.

## Risks

- A zip near 4 GB needs that much of the browser's memory, twice over while it is packed. Large exports belong in a folder.
- An export that stops leaves what it wrote in the folder, without `urdr-export.json`, as `urdr export` does; an import treats such a folder as plain files.
