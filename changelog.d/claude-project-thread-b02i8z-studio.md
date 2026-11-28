- Studio: Export to folder (Chrome, Edge, the desktop app) or Export as zip (other
  browsers) in a database's or collection's menu writes what `urdr export` writes,
  and Upload folder says how many indexes it declared from an export's manifest
  (PR-04, decision `studio-export`). The TypeScript client's new `exportTo`
  writes an export into any `ExportSink`; `exportPath` uses it.
