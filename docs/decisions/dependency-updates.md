# Dependency updates

Taken on 24 Nov 2026 by Martin.

Dependabot (`.github/dependabot.yml`) opens update pull requests once a
month: one per ecosystem and folder (the Rust workspace, the desktop
app's Rust and npm packages, the TypeScript client, Studio and the GitHub
Actions), each holding every minor and patch update. A major version gets
a pull request of its own, since it may need code changes. Security fixes
still arrive at once, outside the schedule, and `cargo deny` and
`npm audit` keep checking advisories nightly.

These pull requests run CI like any other and skip only the changelog
fragment check. A Rust update that needs a newer Rust than the minimum,
1.88, fails the MSRV job. rustyline's major versions and the pinned
`dtolnay/rust-toolchain` release are left out (decision
`rust-toolchain-pin`).

Before this, updates were made by hand when needed, so they piled up
into large, risky jumps.
