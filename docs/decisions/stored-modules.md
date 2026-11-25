# Library modules are loaded from the database

Taken on 23 Nov 2026 by Martin, after an audit of what can be done without Urðr Studio.

On the server, `import module` loads XQuery library modules that are stored as documents in a database, the way stylesheets and their imports are read today (decision `transform-request`). The location hint names the module as `/database/path`, or relative to the importing module's own path. Loading a module needs `read` on it, like any document. A module is analysed again when its stored document changes, so a query never runs an outdated copy. `fn:load-xquery-module` uses the same source.

Chosen over a folder on the server's disk that an administrator lists, which would need file access to the server to deploy code and a second set of permission rules, over offering both, and over leaving `import module` unavailable, which keeps every query self-contained and Urdr weak for building applications. This is the base for later endpoints that run stored queries. The design of the module cache and its work package come next.

**Refined on 25 Nov 2026** (decision `module-imports`): `read` alone is not enough. A module is also loaded only if everyone who may write to its collection holds every privilege of the caller, since the module runs with the caller's privileges. The module cache keeps compiled queries with each module's stamp, and relative locations in a query use its `declare base-uri`, then its context document.
