//! Authentication, roles and grants, query sandbox and resource limits.
//!
//! Layer: 6. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! It holds the SCRAM login ([`scram`]), the built-in administrator
//! ([`users`]), and users, roles, grants and the permission check
//! ([`access`]), and the query sandbox that keeps files, network and
//! processes closed unless granted and allowed ([`sandbox`]) (P1-21).
#![forbid(unsafe_code)]

pub mod access;
pub mod sandbox;
pub mod scram;
pub mod users;
