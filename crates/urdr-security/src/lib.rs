//! Authentication, roles and grants, query sandbox and resource limits.
//!
//! Layer: 6. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! It holds the SCRAM login ([`scram`]), the built-in administrator
//! ([`users`]), and users, roles, grants and the permission check
//! ([`access`]) (P1-21). The sandbox comes when P1-21 widens.
#![forbid(unsafe_code)]

pub mod access;
pub mod scram;
pub mod users;
