- `urdr-qt3-runner`: test files get valid `file:` URIs on Windows
  (`file:///D:/...` instead of `file://D:\...`), so queries that resolve
  against their base URI, such as the XQFTTS stop-word cases, work there.
