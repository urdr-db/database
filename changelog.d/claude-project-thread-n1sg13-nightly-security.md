- `urdr-fuzz`: a `login_messages` fuzz target for what a client can send
  before it logs in (the `Hello`, `AuthStart` and `AuthResponse` bodies
  and the SCRAM messages they carry), run nightly with the others.
- CI: the nightly run checks for new security advisories in the Rust
  dependencies (`cargo deny check advisories`) and in what the TypeScript
  client and Studio ship (`npm audit`).
