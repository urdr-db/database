# Track: library modules stored in the database

Applications built on eXist-db and BaseX keep their shared code in XQuery library modules and import them with `import module namespace x = "..." at "..."`. Until this track, every query on the server failed such an import with `err:XQST0059`, so those applications could not move to Urdr without pasting every module into every query. Decision `stored-modules` (23 Nov 2026) settled that modules are loaded from the database; this track designs and builds the rest.

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| MOD-D1 | Who may load a stored module into someone's query | Decided by Martin (25 Nov 2026): `read` on the module, and everyone who may write to its collection must already hold every privilege of the person running the query (decision `module-imports`). A module runs with the caller's privileges, so with `read` alone anyone with `write` on a module's collection could act as every user who imports it, administrators included. Chosen over `read` alone (decision `stored-modules` as first taken), over collections an administrator lists for code (a new setting in every tool, and it still trusts whoever manages a listed collection) and over trusting whoever last stored the file (an on-disk format change) |
| MOD-D2 | What a relative `at` location in a query sent as text resolves against | Decided by Martin (25 Nov 2026): the query's `declare base-uri` if it names a place in the server (`/database/...` or `urdr:/database/...`), else its context document's path, else the query fails with `XQST0059` asking for an absolute path. Inside a stored module, relative locations resolve against the module's own path (decision `stored-modules`). Chosen over the context document only, over absolute paths only, and over a new "run as if stored at" request field (a protocol change in every tool) |
| MOD-D3 | Whether compiled queries that import modules are kept between runs | Decided by Martin (25 Nov 2026): yes; the plan cache remembers each module's path and stamp, and before each use stamps every module again as the caller and checks MOD-D1 again, compiling afresh when anything changed. Chosen over compiling every run and over keeping parsed modules only |
| MOD-D4 | How Studio projects and databases connect for modules | Decided by Martin (25 Nov 2026): modules run only from the database; a project maps its folders to collections ("publish targets"), kept in the project record and, for a project in a folder on disk, in `urdr-project.json`, and publishes them with one click using conditional stores. Studio only, no server change. Chosen over per-file links only, over the server storing projects (reverses decision `studio-projects`) and over automatic two-way sync |

## Packages

### MOD-01 Import modules stored in a database
- **Crates:** `urdr-xq-analyze`, `urdr-xq-exec`, `urdr-security`, `urdr-engine` (maintainer review: `urdr-security`).
- **Do:** MOD-D1 to MOD-D3. The analyzer asks the host for library modules with their places (`ModuleResolver::library`), passes each import the importing module's static base URI, gives a placed module its path as base URI, and names a module's place, line and column in errors inside it. The engine reads modules as the caller (binary resources holding UTF-8 text), refuses web, file and `xmldb:` locations, applies MOD-D1 (`AccessControl::writers_lacking`), keeps plans with module stamps, and offers the same modules to `fn:load-xquery-module`.
- **Must not touch:** the protocol, storage, Studio.
- **Done when:** `crates/urdr-engine/tests/stored_modules.rs` passes: absolute, `urdr:` and relative locations, modules importing each other, one namespace in two files, each refusal with its reason, `read` needed, an application only administrators change runs for everyone, a developer's modules run for users with fewer privileges only, a collection everyone writes holds modules only for everyone, a changed or deleted module and a changed grant take effect on the next run, errors in modules point at the import, `fn:load-xquery-module`; plus the unit tests of the plan cache, the analyzer (`tests/library_places.rs`) and `writers_lacking`.

### MOD-02 Migration guide
- **Crate:** none (docs). Done together with MOD-01, since the guide merged first.
- **Do:** remove "stored library modules are not importable yet" from `docs/guide/migrating.md` and explain rewriting `xmldb:exist:///db/...` locations and how MOD-D1 fits eXist-db's `/db/apps` layout.
- **Done when:** the guide's examples run against a server with MOD-01.

### MOD-03 Studio publish targets
- **Crate:** `clients/studio` only.
- **Do:** MOD-D4.
- **Done when:** a project folder mapped to a collection publishes new and changed files with their expected versions, lists them first, reports conflicts, and the mapping survives export, import and a folder project reopened from disk.

## Known gaps

- A dynamic error raised inside a module's function carries a span in the module's text, without naming the module; static errors are placed correctly.
- `fn:static-base-uri()` and relative `fn:doc` URIs inside a module still use the query's base URI, not the module's place.
- A query in an open transaction reads its modules as last committed, not as the transaction sees them.
- `xsl:import` and `xsl:include` read stylesheets with `read` alone; applying MOD-D1 to stylesheets is a separate decision.
