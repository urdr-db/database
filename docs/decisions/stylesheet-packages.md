# Stylesheets find their packages in a `packages/` folder of their database

Taken on 23 Nov 2026 by Martin, for work package X-04.

**Choice.** A stylesheet run in the server, by the `Transform` request or
by `fn:transform` in a query, finds the packages its `xsl:use-package`
names among the documents in the collection `packages` of its own
database and the collections below it. A document there counts when its
element is `xsl:package` with a `name`; its version is its
`package-version`, `1` without one. When several versions match the
range `xsl:use-package` gives, the highest is used. Only documents the
user may read are looked at, so a package behind a missing permission is
not found (`XTSE3000`), as one that is not stored. A kept compiled
stylesheet (decision `stylesheet-cache`) remembers which versions were
offered and the digest of each package it read, and is compiled again
when either changes.

**Alternatives.** Reading the package name as a stored path
(`name="urdr:/db/lib/common.xsl"`) needs no setup, but packages from
real libraries are named with web addresses and would not resolve.
Looking through every readable document for `xsl:package` finds them
anywhere, but each compile would read whole databases until an index of
packages exists. Leaving packages out of the server until later was the
fourth option.

**Known gaps.** The folder is looked through on every compile, reading
each document in it; that is cheap for the few packages a database
holds. Packages are not shared between databases.
