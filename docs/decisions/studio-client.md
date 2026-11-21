# Urðr Studio is a web app on the TypeScript client

Taken on 21 Nov 2026, for track ST (work package ST-03).

Studio, the client for administering Urdr and trying queries, is a
TypeScript web app. It talks to the server over the Ratatoskr protocol's
WebSocket transport with `@urdr/client`, so it streams results, cancels
queries and explains plans like every other client, and it uses
CodeMirror for the editor. It builds to static files that the server or
any container can serve, so it runs in a browser on the same machine or,
when the administrator opens it, on a network. A desktop wrapper can reuse
the same UI later.

Chosen over a native Rust UI with egui (no browser access, and painted
into a canvas when compiled to WebAssembly: no normal text selection and
weak accessibility), over the same web app on the HTTP API (no streaming,
cancel or explain, and a token on every request) and over iced (few ready
widgets, no good code editor).

The interface is written in React, chosen on 21 Nov 2026 over Svelte
(fewer ready parts, and its newest version is less widely known), Preact
(React parts need a compatibility layer) and no framework (every list, tab
and form written by hand). React's larger download matters little for an
app served from the user's own server.
