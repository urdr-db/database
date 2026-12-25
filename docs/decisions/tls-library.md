# TLS uses aws-lc-rs

Taken on 25 Dec 2026 by Martin.

**Choice.** The server, the Rust client (and so the `urdr` shell) and the engine's schema downloads use rustls with the `aws-lc-rs` cryptography library instead of `ring`. Connections agree on their key with `X25519MLKEM768` when both sides know it, and with X25519 or a NIST curve when one does not.

**Why.** A TLS connection starts with both sides agreeing on a secret key. A large quantum computer could work out keys agreed in the usual way, so traffic recorded today could be read years later. `X25519MLKEM768` combines the usual way with ML-KEM, which is designed to withstand that; an attacker has to break both. `ring` has no such key exchange and had its last release in March 2025. rustls 0.23.48 therefore marked its `ring` provider as deprecated, which our lint settings turn into an error, and recommends `aws-lc-rs`, which its own team maintains the provider for as well.

**What it costs, and gains.** Measured on 25 Dec 2026 on the development machine (Linux, x86-64), client and server in one process without a network between them:

| | `ring`, rustls 0.23.46 | `ring`, rustls 0.23.49 | `aws-lc-rs`, rustls 0.23.49 |
| --- | --- | --- | --- |
| Opening a connection, computing on both sides | 1.8 ms | 2.9 ms | 0.8 ms with ML-KEM, 0.7 ms without |
| Post-quantum key exchange | no | no | yes |
| `urdr` for Linux, as released (without debug information) | | 30.5 MB | 32.6 MB |

Opening a connection sends about 1.2 KB more from the client and 1.1 KB more from the server. Nothing changes once it is open, except that encrypting was about 10 % faster.

**What to watch.** `aws-lc-rs` wraps AWS-LC, a much larger library in C and assembly than `ring`, which contains both too. Its crate `aws-lc-sys` had five security advisories in March 2026, all fixed, mostly in certificate code rustls does not use. `cargo deny` checks advisories on every pull request and nightly. Building needs a C compiler, as before, and on Windows no assembler, because rustls asks for the prebuilt objects.

**Not chosen.**

- Staying on `ring` and silencing the warning: the smallest change, but no post-quantum key exchange and a library that hardly moves.
- Holding rustls back: rustls had five advisories in 2026, so the next one would have forced this choice in a hurry.
- Refusing clients without the post-quantum key exchange: many TLS libraries in use do not have it yet.
