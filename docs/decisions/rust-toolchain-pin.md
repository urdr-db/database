# Rust toolchain pin

Taken on 24 Nov 2026 by Martin.

`rust-toolchain.toml` names one exact Rust release (1.100.0 at first)
instead of `stable`, and every workflow installs that release. With
clippy warnings treated as errors, a new Rust release every six weeks
could turn every open pull request red at once; now the toolchain moves
only in a pull request that bumps it with
`python3 scripts/rust-toolchain.py bump <version>` and fixes what the new
release reports. The workflows read the version from the file, through
`.github/actions/rust` (until 22 Dec 2026 they repeated it in an outside
action's name, and a script kept the two equal).

The minimum supported Rust (`rust-version` in `Cargo.toml`) rises from
1.88 (decision 31) to 1.95. The MSRV job had installed 1.88, but the
toolchain file overrode it, so it had been checking with the newest
release, and the code had quietly come to need 1.95: `if let` guards in
`match` arms, and rustyline 19 in `urdr-shell`. Keeping 1.88 would have
meant rewriting those and holding rustyline at 17; Martin chose to raise
the minimum instead. The MSRV job now builds with `cargo +1.95.0`, which
wins over the toolchain file. The desktop app (`clients/desktop`) keeps
its own minimum.
