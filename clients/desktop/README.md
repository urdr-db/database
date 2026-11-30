# Urðr Studio desktop app

Urðr Studio as a desktop program for macOS, Windows and Linux, built with
[Tauri](https://tauri.app) (work package ST-15, `docs/work-packages/studio.md`).
It shows the desktop build of Studio (`npm run build:desktop` in
`clients/studio`, written to `clients/studio/dist-desktop`) and adds, in Rust:

- `src-tauri/src/socket.rs`: connections to servers opened by the app,
  which send no web origin, so servers need no `--allow-origin`;
- `src-tauri/src/trust.rs`: certificates the system does not trust,
  accepted once per server after a system dialog shows their fingerprint;
- `src-tauri/src/folders.rs`: projects in folders the user picked, and
  nowhere else;
- `src-tauri/src/ssh.rs`: connections through an SSH host, with the
  system's `ssh -W` (`examples/fake-ssh.rs` stands in for it in tests);
- `src-tauri/src/download.rs`: schemas a document names on the web, which
  the window's policy does not let Studio download itself.

Studio's side of these is `clients/studio/src/lib/desktop.ts`.

```sh
npm ci
npm run dev      # Studio's development server in the app's window
npm run build    # Studio's desktop build, then the installers
(cd src-tauri && cargo test)
```

`src-tauri` is its own Cargo workspace, not part of the database's.
Building, certificates, folders, releases and signing:
`docs/studio/desktop.md`. Signing the macOS app on a Mac:
`scripts/sign-macos.sh`.
