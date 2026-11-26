# A relative `document()` reference needs a base URI, and a sent source has the stylesheet's

Taken on 26 Nov 2026, from the maintainer's answers on two decision
cards ("Raise XTDE1162, as the spec says" and "Give them the
stylesheet's address").

- **Choice.** `document()` resolves a relative reference held in a node
  against that node's base URI, and raises `XTDE1162` when the node has
  none. Before, it fell back to the stylesheet's base URI. A source
  document that is sent with a request and names no place of its own
  has the stylesheet's base URI as its base URI, and no document URI.
- **What the Recommendation says.** Section 20.1: when the first
  argument is a node and there is no second argument, the reference is
  resolved against the base URI of that node, and it is a dynamic error
  (`XTDE1162`) when that base URI is absent. A string is resolved
  against the static base URI, which is the stylesheet's; that did not
  change. What base URI a source document has is left to whoever
  supplies it.
- **Why the sent source gets one.** A source can be sent without a
  place: the Transform request's `source_text` without `source`, which
  Studio uses for a project file or an unsaved tab chosen as the source
  when it runs a stylesheet on the server. The relative references in
  such a source resolved against the stylesheet before, and stylesheets
  rely on it. Raising the error there would break them for no gain, so
  the source takes the address the references were resolved against
  all along. A sent stylesheet without a place has a default address in
  the same way (decision `transform-request`).
- **Not its document URI.** `document-uri()` of such a source is empty:
  `doc()` of the stylesheet's address gives the stylesheet, not the
  source. `base-uri()` of its nodes gives the stylesheet's address,
  where it gave nothing before.
- **Where.** The server's Transform request, with and without a
  streamed source, and the offline transformer when `sourceBase` is
  empty (Studio always sends one there). A source sent with a place
  (`source` beside `source_text`, `sourceBase`) is read as if stored
  there, as before. The node `fn:transform` gets as `source-node` keeps
  its own base URI.
- **Still `XTDE1162`.** A node that has no base URI: a text node, an
  attribute or another node without a parent that was made where no
  base URI applies, and the nodes of a source that a program embedding
  `urdr-xslt` parses without a base URI.
- **How.** `urdr_xml_parse::ParseOptions::unnamed` builds a tree whose
  `base_uri` is its base URI but not its document URI.
