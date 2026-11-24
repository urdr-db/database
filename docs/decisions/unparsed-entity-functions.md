# Unparsed entities through public `urdr:` functions

Taken on 24 Nov 2026 by Martin, for work package X-04.

XSLT's `unparsed-entity-uri` and `unparsed-entity-public-id` are built on
two engine functions, `urdr:unparsed-entity-uri` and
`urdr:unparsed-entity-public-id`, which queries may call too and which are
documented like `xpath:evaluate` (decision `xsl-evaluate`). They are
useful in queries over parsed files with a DTD. Stored documents keep no
DTD, so for them both return empty strings.

Other option considered: hiding the two functions in a private namespace
that only generated stylesheet code can call.

Status on 24 Nov 2026: being built; until then the XSLT functions return
empty strings.
