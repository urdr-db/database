# Studio works with Urdr only, behind one seam

Taken on 23 Nov 2026 by Martin, after an audit of what Urðr Studio can do on its own.

Studio is Urdr's front end and talks only to Urdr, through `@urdr/client` (decision `studio-client`). It does not add backends for other XML databases such as BaseX or eXist-db. Studio keeps its calls to the server in one layer (`clients/studio/src/lib`), so screens do not call the client directly where a shared helper fits, and another backend stays possible later without a rewrite. Without a server, Studio stands alone as an editor for the user's own files (decision `studio-projects`).

Chosen over adding BaseX and eXist-db backends, which would leave many screens (permissions, Explain, indexes, schema sites) half working, and over Urdr only with no seam, which would make any later backend a rewrite.
