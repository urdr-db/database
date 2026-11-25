- `urdr-xslt`: `CompileOptions::xml11` and `TransformOptions::xml11` run a
  transformation by the XML 1.1 rules; an XML 1.1 namespace undeclaration
  in a stylesheet takes the prefix out of scope. The XSLT runner offers
  `XML_1.1` for the tests that need it (X-05).
- `urdr-xml-serialize`: a C0 control character in XML 1.0 output is
  `SERE0006`; with `version="1.1"` it is written as a character reference (X-05).
