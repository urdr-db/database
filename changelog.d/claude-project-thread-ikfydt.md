- CI: pull requests skip each crate's tests, the QT3 and XSLT 3.0 reports
  and the TypeScript job when the same code already passed on the pull
  request or on `main`; a new push also cancels older runs of the extra
  label checks (decision `ci-skip-passed`, `docs/ci.md`).
