# Dependency updates

Taken on 24 Nov 2026 by Martin.

Dependabot (`.github/dependabot.yml`) opens update pull requests once a
month: one per ecosystem and folder (the Rust workspace, the desktop
app's Rust and npm packages, the TypeScript client, Studio and the GitHub
Actions), each holding every minor and patch update, and a second one per
folder holding every major update, which usually needs code changes and is
taken up by hand. The RustCrypto crates (sha2, hmac, pbkdf2) move together,
since they only work at matching versions. `@types/node` follows the Node
version CI runs and TypeScript majors are migrations of their own, so
neither gets major updates from Dependabot. criterion stays on 0.7:
0.8 builds C code, which the cross-compiled clippy jobs cannot do.
Security fixes
still arrive at once, outside the schedule, and `cargo deny` and
`npm audit` keep checking advisories nightly.

These pull requests run CI like any other and skip only the changelog
fragment check. A Rust update that needs a newer Rust than the minimum
fails the MSRV job. The pinned Rust release moves by hand (decision
`rust-toolchain-pin`).

Before this, updates were made by hand when needed, so they piled up
into large, risky jumps.

The first run, on 24 Nov 2026, opened a pull request for each major
version, and most failed because they needed code changes or each other.
Majors were grouped and the exceptions above added the same day.

The December 2026 update of rustls marked its `ring` provider as
deprecated, so it was taken up by hand (decision `tls-library`).
