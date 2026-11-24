# Rust toolchain pin

Taken on 24 Nov 2026 by Martin.

`rust-toolchain.toml` names one exact Rust release (1.100.0 at first)
instead of `stable`, and every workflow installs that release. With
clippy warnings treated as errors, a new Rust release every six weeks
could turn every open pull request red at once; now the toolchain moves
only in a pull request that bumps it with
`python3 scripts/rust-toolchain.py bump <version>` and fixes what the new
release reports. The lint job runs `scripts/rust-toolchain.py check`, so
the workflows cannot drift from the file.

The minimum supported Rust stays 1.88 (`rust-version` in `Cargo.toml`).
The MSRV job now really builds with it (`cargo +1.88.0`): before, the
toolchain file overrode the version that job installed, so it had been
checking with the newest release. Two `if let` match guards, which need a
newer Rust, were rewritten, and the shell's line editor went back to
rustyline 17, the newest release that builds with 1.88.
