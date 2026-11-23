//! Authentication, roles and grants, query sandbox and resource limits.
//!
//! Layer: 6. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! It holds the SCRAM login ([`scram`]), the built-in administrator
//! ([`users`]), and users, roles, grants and the permission check
//! ([`access`]), and the query sandbox that keeps files, network and
//! processes closed unless granted and allowed ([`sandbox`]) (P1-21), and
//! the sites schemas may be downloaded from ([`schema_sites`], SA-08).
#![forbid(unsafe_code)]

pub mod access;
pub mod sandbox;
pub mod schema_sites;
pub mod scram;
pub mod users;
