- `urdr-client`, `urdr-engine`, `urdr-shell`: `urdr import --all`, `\import ... --all`,
  `ImportFiles::All` and the TypeScript client's `all: true` also store
  images, PDFs and every other file of a folder byte for byte as binary
  resources; hidden files and folders are still skipped. Every import
  now skips eXist-db's `__contents__.xml` backup descriptors, and
  `urdr import` notes skipped files that `--all` would keep (decision
  `import-all-files`).
