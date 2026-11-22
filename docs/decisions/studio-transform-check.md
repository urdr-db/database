# Studio runs XSLT in workbench tabs and checks stored documents from Browse

Proposed on 22 Nov 2026, for work package ST-09; Martin has the choice
on two decision cards and this records the recommended options, which
are what is built.

**Stylesheets.** A stylesheet tab is a third kind of workbench tab,
beside query tabs and document tabs (ST-D8). Its editor is the document
editor (XML highlighting, well-formedness as you type, Format); its
toolbar picks the source document, the parameters and the timeout; Run
sends its text with `Transform` (decision `transform-request`), as if
stored at its document's place when it has one, so that imports resolve
there. Each output is listed, the principal result first; HTML can be
previewed in an `iframe` with an empty `sandbox`, so it runs no scripts,
and under Studio's content security policy, so it loads nothing from
other sites. A stored stylesheet opens as a document tab that also runs,
so it can be edited, saved and run in one place.

Weighed against a separate Transform page with a form: that page would
need a second editor and results panel, and editing the stylesheet while
trying it would mean switching pages. The cost of tabs is a busier
workbench.

**Schema checks.** "Check against schema…" in Browse checks one
document, or every XML document of a collection or database. Studio
lists the documents with `ListCollection`, reads each one and sends it
with `Validate` (decision `validate-request`), four at a time, and maps
each issue's path to a line as the editor does. No protocol change.

Weighed against a new request that checks a collection on the server:
faster for thousands of documents, because each would not travel to the
browser and back, but a wire protocol change that needs review. It can
come later if large collections are checked often. A schema picker only
in document tabs was too small: it cannot check many documents at once.
