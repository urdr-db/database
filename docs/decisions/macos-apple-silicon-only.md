# macOS releases are for Apple silicon only

Taken on 30 Nov 2026 by Martin. Narrows decision 73 (packaging).

Releases build, test and sign one macOS binary of `urdr`,
`urdr-VERSION-aarch64-apple-darwin.tar.gz`, for Macs with Apple silicon.
The Intel build (`x86_64-apple-darwin`, cross-built and never run in CI)
is dropped, from 0.5.3 on. Urðr Studio's desktop app in urdr-db/studio is
likewise built for Apple silicon only.

The Intel job had to wait for a second macOS runner that was often not
free; twice in a row it was cancelled before it started, which held back
the macOS binary of every release. Intel Macs can still run the Docker
image, or build `urdr` from source.
