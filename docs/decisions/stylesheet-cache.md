# Compiled stylesheets are known by their content

Taken on 23 Nov 2026 by Martin, for work package X-03.

**Choice.** The engine keeps up to 64 compiled XSLT stylesheets
(`urdr_xslt::StylesheetCache`), dropping the one unused longest. A
stylesheet is known by a SHA-256 digest of its base URI and text, and
each kept stylesheet remembers the digest of every module it imported or
included. Every run, from the `Transform` request or from `fn:transform`
in a query, still reads the principal stylesheet and each of its modules
with the caller's permissions, and uses the kept compiled form only when
every text is unchanged; otherwise it compiles again and keeps the new
form. The entry points made ready to run (initial template or mode) are
kept with it. Stylesheets compiled with static parameters
(`fn:transform`'s `static-params`) are not kept, and neither is one
whose static expressions ran `fn:transform` or whose static variables
hold functions (decision `static-expressions-transform`). A stylesheet that uses
packages (decision `stylesheet-packages`) is kept too: it remembers the
versions offered for each package name and the digest of each package
it read, and is compiled again when either changes.

**Alternative.** Knowing a stored stylesheet by its path and the version
of each module (decision `conditional-store`). That skips reading the
texts, but still needs a lookup and a permission check per module on
every run, and stylesheets sent with the request, as Studio sends them,
would never be found again.

**What it costs.** The texts are read on every run, which is cheap next
to compiling them. The cache lives in memory and is lost on restart.
