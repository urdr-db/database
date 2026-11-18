//! Authentication, roles and grants, query sandbox and resource limits.
//!
//! Layer: 6. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! So far this crate holds the SCRAM login ([`scram`]) and the built-in
//! administrator account ([`users`]) needed by Phase 1 slice 1 (P1-21).
//! Roles, grants and the sandbox come when P1-21 widens.
#![forbid(unsafe_code)]

pub mod scram;
pub mod users;
