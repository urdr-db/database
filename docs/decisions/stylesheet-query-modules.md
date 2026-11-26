# Stylesheets on the server load stored XQuery modules

Taken on 26 Nov 2026, from the maintainer's answer on a decision card
("Yes, with the rules queries have").

- **Choice.** A stylesheet the server runs may call
  `fn:load-xquery-module`. It loads library modules stored in a
  database, as a query of the same user does: the user needs `read` on
  the module and on what it imports, and the module runs only if
  everyone who may change it already holds every privilege the user
  has (decision [`module-imports`](module-imports.md)). This holds for
  the transform request and for a stylesheet that `fn:transform` runs
  inside a query.
- **Location hints.** A hint is written as `/database/collection/module.xqm`,
  or relative to the stylesheet that was asked for: the stored
  stylesheet of the request, or the one `fn:transform` names. A query's
  relative hints resolve against its context document; a stylesheet has
  a place of its own, so that is used instead. Web addresses and files
  on disk are refused, as everywhere.
- **Why.** Until 26 Nov 2026 the function was switched off in
  stylesheets on the server (`FOQM0006`; before that day `FOQM0002`),
  only because no module source was handed to them. A stylesheet runs
  with its user's privileges and may already read every document that
  user may read, so loading a module the same user could load from a
  query opens nothing new, and an application can keep shared XQuery
  functions in one place for its queries and its stylesheets.
- **Where it stays off.** A static expression (`use-when`, a static
  variable) calls nothing of the host and answers `FOQM0006`. A host
  that offers no modules (`TransformOptions::modules` is `None`, the
  default; `TransformHost::modules` answers `None`, the default) keeps
  the function switched off.
- Rejected: keeping it switched off, so that only queries load modules.
