- CI: Rust is pinned to 1.100.0 in `rust-toolchain.toml` and in every
  workflow, moved with `scripts/rust-toolchain.py bump` (decision
  `rust-toolchain-pin`). The minimum supported Rust rises from 1.88 to
  1.95, which the code already needed, and the MSRV job now really builds
  with it.
