- CI: Rust is pinned to 1.100.0 in `rust-toolchain.toml` and in every
  workflow, moved with `scripts/rust-toolchain.py bump` (decision
  `rust-toolchain-pin`). The MSRV job now really builds with Rust 1.88;
  `urdr-xq-plan` and `urdr-xq-exec` drop two `if let` guards and
  `urdr-shell` uses rustyline 17 so that it does.
