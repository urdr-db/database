# Stylesheets run through a `Transform` request, and every result comes back

Taken on 22 Nov 2026 by Martin, for work package X-03.

**Calling.** Clients run an XSLT stylesheet with a request of its own,
`Transform` (Ratatoskr 1.1, frame types 20 and 21), `POST /v1/transform`
over HTTP, `\transform` in the shell and `transform` in both clients. The
request names the stylesheet and the source document by database and
path, or carries their text "as if stored at" a path, like `Validate`
(decision `validate-request`). The stylesheet's base URI is
`urdr:/database/path`, so `xsl:import`, `xsl:include` and relative
`fn:doc` URIs resolve against its place in the database, and
`/database/path` names a document of any database. Modules and documents
are read with the caller's permissions; files and web addresses are not
read. As for queries, the documents a stylesheet names with literal
arguments are read before it runs, in one snapshot.

`fn:transform` inside queries comes as well (Martin chose both), on the
same engine code, in a later pull request. Calling only through
`fn:transform` was weighed and set aside as the first step: a query reads
only documents named before it starts, so the server would have to find
the stylesheet, and every document the stylesheet reads, inside the
query's options map; and an options map is clumsy for the shell and
HTTP. `Execute` with language `XSLT`, which the schema has reserved since
1.0, was not used either: it has no place for a source text, the initial
template or mode, or several named results.

**Results.** The principal result and each `xsl:result-document` come
back to the caller, serialized as their output definitions say, with
their `href`, output method, media type and encoding; the principal one
first, with an empty `href`. Nothing is stored. The alternatives were
failing with an error until multi-step transactions exist, and storing
the results in a collection inside the request, which would duplicate
the transactions work and could leave half the pages written. Over HTTP
the default answer is the principal result as it is, so a browser shows
the page, with `Urdr-Result-Documents` counting the rest; `?results=all`
returns them all in JSON. The shell prints the principal result and
`\transform-save` writes the others into a folder, refusing an `href`
that would leave it.

**Messages and assertions.** Added on 23 Nov 2026, as Martin chose: the
text of each `xsl:message` comes back with the result, in
`TransformMessage` frames (Ratatoskr 1.12) sent before the results or the
error, in `"messages"` of the `?results=all` answer over HTTP, printed as
`message:` lines by the shell and handed to the clients. `xsl:assert` is
checked only when the request asks (`assertions`), as XSLT processors
usually leave it off. The alternatives were dropping messages, or writing
them to the server's log, where the person running the stylesheet cannot
see them.

**Known gaps.** A whole `Transform` travels in one frame, so a sent text
must fit the frame limit (16 MiB by default). Compiled stylesheets are
now kept (decision `stylesheet-cache`), and Studio runs stylesheets in
stylesheet tabs (ST-10).

**A sent stylesheet with no place.** Fixed on 24 Nov 2026: a
`stylesheet_text` sent with neither database nor path has the base URI
`urdr:/`, as a stylesheet run by `fn:transform` from a query, so
`doc('/database/path')` reads stored documents. Before, its base URI was
`urdr:///`, under which no stored document could be named
(`err:FODC0005`).
