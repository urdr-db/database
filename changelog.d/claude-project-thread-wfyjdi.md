- `urdr-engine`: `Validate` checks every schema a document names in its own
  language: RELAX NG in XML or compact syntax with the Schematron rules a
  grammar embeds (as TEI's `tei_all.rng` carries them), ISO Schematron with
  its `xml-model` phase, and DTDs from the DOCTYPE, besides XML Schema. RELAX
  NG, DTDs and their includes and external entities come from the database
  (DTDs and compact syntax as binary resources) or from listed schema sites,
  like XSD. Issues say their language and severity, Schematron advice leaves
  a document valid, and every language reports paths in one form (SA-08).
- `spec/protocol`: protocol 1.7 adds `ValidationIssue.language`,
  `ValidationIssue.severity` and `ValidationReport.languages`.
- `urdr-shell`, `urdr-client`, `@urdr/client`, `urdr-http-api`: show and
  return each issue's language and severity and the languages checked.
- `urdr-studio`: Schematron advice shows as a warning in Problems, and RELAX
  NG and DTD errors as errors.
