- `urdr-compare`: `urdr-xslt-run` reads a `file:` URI such as
  `file:///C:/x/d.xml` as the Windows path `C:/x/d.xml`, with
  `urdr_qt3_runner::urdr::uri_path`, now public. It took it as `/C:/x/d.xml`,
  which Windows cannot open, so every document failed with `FODC0002` and three
  `xslt_run` tests failed in the 0.5.0 release run on Windows.
