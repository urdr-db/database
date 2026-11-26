- `urdr-engine`: `fn:doc` and `fn:doc-available` read a stored document
  named by an address the query or stylesheet computes when it is first
  asked for, with the user's permissions and in the snapshot of the
  documents read before the run, instead of failing with `FODC0002`; the
  parameters of a transformation name documents as external variables do.
  The TEI stylesheets now run on stored documents (decision `late-reads`).
- `urdr-xslt`: `document()` with a literal address, alone or against
  `document('')`, is resolved against its module when compiling, so hosts
  read it before the run.
