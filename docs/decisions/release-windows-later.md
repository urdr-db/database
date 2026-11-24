# Windows does not block a release

Taken on 24 Nov 2026 by Martin.

A release no longer waits for Windows. `release.yml` tests and builds
Windows through `release-windows.yml`, and when that fails, for a build
error or a failing test, the release still publishes everything else:
the Linux and macOS binaries, the Docker image, the npm package and the
Studio zips. The draft release then says the Windows binary is pending,
and the run is marked failed so it is seen.

Once Windows is fixed, **Release (Windows)** started by hand with the
release's tag tests and builds that tag on Windows and adds
`urdr-VERSION-x86_64-pc-windows-msvc.zip` to the release, with
`SHA256SUMS` updated. If the tag itself cannot pass on Windows, the run
can build a later commit with the fix instead, as long as it carries the
same version.

Martin chose this over blocking on Windows test failures and over
letting only build failures through. Most Windows-only failures so far
were Windows quirks (file URIs, file handles, timeouts). A real bug that
showed up only on Windows (the buffer manager copying a freed page)
stays covered: the Windows binary is only published after the Windows
tests pass, and such a failure is visible on the release run.

The same change starts the desktop app's build (`desktop.yml`) for the
new tag at the end of a published release, which a tag made with the
workflow's token did not do by itself, and speeds up Windows jobs by
leaving the build folders out of Microsoft Defender's scans and linking
with rust-lld (`.github/actions/windows-build`).
