- Release workflow: the desktop app's installers for macOS (`.dmg`), Windows
  (`.exe`, `.msi`) and Linux (`.AppImage`, `.deb`, `.rpm`) are attached to the
  GitHub release of their tag under plain names, with their checksums added to
  `SHA256SUMS`, instead of staying only as 14-day workflow artifacts. A
  release's notes start with `docs/releases/VERSION.md` when that file exists.
