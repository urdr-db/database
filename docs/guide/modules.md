# Library modules

A **library module** is a file of XQuery functions and variables that other
queries import, so shared code lives in one place instead of being pasted
into every query. Urdr loads library modules that are stored in a
database (decisions `stored-modules` and `module-imports`).

## Store a module

A module is a text file that starts with a `module namespace`
declaration. Store it in a collection as a binary resource, as `urdr
import`, the shell's `\import` and Studio's **Upload folder** already do
for `.xq`, `.xqm`, `.xql`, `.xqy` and `.xquery` files:

```xquery
(: /edition/modules/text.xqm :)
module namespace t = "urn:edition:text";
import module namespace u = "urn:edition:util" at "util.xqm";

declare function t:title($s as xs:string) as xs:string {
  u:upper($s) || "!"
};
```

```sh
urdr import ./modules --database edition --collection modules
```

The text must be UTF-8 (a byte order mark is fine). A module stored as an
XML document is refused.

## Import it

Name the module's place with `at`:

```xquery
import module namespace t = "urn:edition:text" at "/edition/modules/text.xqm";
t:title("letter")
```

| `at` location | Means |
| --- | --- |
| `/database/path` | That stored module |
| `urdr:/database/path` | The same, as stylesheets write it |
| A relative path inside a stored module | Relative to that module: `util.xqm` above is `/edition/modules/util.xqm`, `../lib/x.xqm` climbs one collection |
| A relative path in your query | Relative to the query's `declare base-uri` if it names a place in the server, otherwise to the query's context document |

```xquery
declare base-uri "/edition/queries/";
import module namespace t = "urn:edition:text" at "../modules/text.xqm";
t:title("letter")
```

Several locations load every file, for a module split across files:
`at "/edition/modules/a.xqm", "/edition/modules/b.xqm"`. Modules may
import each other. `fn:load-xquery-module` loads modules the same way,
from its `location-hints` option.

Web addresses, files on the server's disk and eXist-db's
`xmldb:exist:///db/...` locations are refused: the server runs only code
stored in a database. Write eXist-db locations as `/database/path`, as
for `doc()`.

## Who may load a module

A module runs with the privileges of whoever runs the query. So whoever
can change a module could make your queries do anything you may do. To
load a module you need `read` on it, **and everyone who may write to its
collection must already hold every privilege you have**: then running
their code gives none of them more than they already have. It is the
rule Urdr already applies before one user may take over another's
account.

In practice:

- An application an administrator stores in a collection that others
  may only read works for everyone. This is eXist-db's usual `/db/apps`
  layout.
- A developer's module collection works for every user whose privileges
  the developer holds too, and for the developer.
- An administrator imports only modules that only administrators may
  change.
- A collection everyone may write to holds modules only for users with no
  more privileges than everyone.

Privileges are compared one by one: if you may read `/edition/private`
and a module's writer may not, you cannot import that writer's modules.
Fix it by giving the writer that privilege, or by taking their `write`
on the module collection away. The check uses current grants on every
run, so a change takes effect at once.

## When a module changes

A query that imports modules is compiled once and kept. Before each run
Urdr checks every module it imported: storing a module again, deleting
it, losing `read` on it, or a change in who may write to it makes the
next run compile again. You never run an outdated copy.

## Errors

Every problem finding a module is `err:XQST0059`, and the message says
which: no `at` location, a relative location with nothing to resolve
against, a location outside the server, nothing stored there, an XML
document instead of text, no `read` permission, or a writer without all
of your privileges (named to users who may manage users). A static error
inside a module, such as an unknown variable, points at your query's
`import module` and names the module's place, line and column.

## Not yet

- A runtime error raised inside a module's function reports a position
  in the module's text without naming the module.
- `fn:static-base-uri()` and relative `doc()` URIs inside a module use
  the query's base URI, not the module's place.
- A query in an open transaction reads modules as last committed.
- Finding a module by its namespace alone, without `at`.
- Publishing a Studio project's module folder to a collection with one
  click (planned, decision `module-imports`); until then use `urdr
  import` or **Upload folder**.
