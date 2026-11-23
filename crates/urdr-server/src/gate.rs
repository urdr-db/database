//! Caps on open connections, overall and from one address (security
//! report M2).
//!
//! [`crate::Server::run`] asks the [`Gate`] for a [`Pass`] as soon as it
//! accepts a TCP connection, before the TLS handshake, and closes the
//! connection at once if there is none: refusing costs the server no
//! handshake. The pass is given back when the connection ends. Addresses
//! count as for failed logins ([`urdr_http_api::address_key`]): IPv6 by
//! its `/64`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};

use urdr_http_api::address_key;

/// Why a connection was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The server has as many connections open as it allows.
    Full,
    /// The address has as many connections open as one may have.
    Address,
}

#[derive(Debug, Default)]
struct Open {
    total: usize,
    by_address: HashMap<IpAddr, usize>,
}

/// Counts open connections against the caps.
#[derive(Debug)]
pub struct Gate {
    /// Most connections open at once; 0 for no cap.
    max: usize,
    /// Most connections open at once from one address; 0 for no cap.
    per_address: usize,
    open: Mutex<Open>,
}

/// An open connection's place, given back when dropped.
#[derive(Debug)]
pub struct Pass {
    gate: Arc<Gate>,
    key: IpAddr,
}

impl Gate {
    /// A gate with these caps; 0 turns one off.
    #[must_use]
    pub fn new(max: usize, per_address: usize) -> Arc<Self> {
        Arc::new(Self {
            max,
            per_address,
            open: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Open> {
        // Each change is one step on two counters kept together.
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A place for a connection from `peer`, or why there is none.
    ///
    /// # Errors
    /// [`Refused`] when a cap is reached.
    pub fn enter(self: &Arc<Self>, peer: IpAddr) -> Result<Pass, Refused> {
        let key = address_key(peer);
        let mut open = self.lock();
        if self.max > 0 && open.total >= self.max {
            return Err(Refused::Full);
        }
        let mine = open.by_address.get(&key).copied().unwrap_or(0);
        if self.per_address > 0 && mine >= self.per_address {
            return Err(Refused::Address);
        }
        open.total += 1;
        open.by_address.insert(key, mine + 1);
        Ok(Pass {
            gate: Arc::clone(self),
            key,
        })
    }

    /// Connections open now.
    #[must_use]
    pub fn open(&self) -> usize {
        self.lock().total
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        let mut open = self.gate.lock();
        open.total = open.total.saturating_sub(1);
        if let Some(n) = open.by_address.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                open.by_address.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn caps_overall_and_per_address() {
        let gate = Gate::new(3, 2);
        let a1 = gate.enter(ip("192.0.2.1")).unwrap();
        let _a2 = gate.enter(ip("192.0.2.1")).unwrap();
        assert_eq!(gate.enter(ip("192.0.2.1")).unwrap_err(), Refused::Address);
        let _b1 = gate.enter(ip("192.0.2.2")).unwrap();
        assert_eq!(gate.enter(ip("192.0.2.3")).unwrap_err(), Refused::Full);
        assert_eq!(gate.open(), 3);
        drop(a1);
        let _c1 = gate.enter(ip("192.0.2.3")).unwrap();
        assert_eq!(gate.enter(ip("192.0.2.1")).unwrap_err(), Refused::Full);
    }

    #[test]
    fn ipv6_counts_by_network() {
        let gate = Gate::new(0, 1);
        let _a = gate.enter(ip("2001:db8::1")).unwrap();
        assert_eq!(gate.enter(ip("2001:db8::2")).unwrap_err(), Refused::Address);
        let _b = gate.enter(ip("2001:db8:0:1::1")).unwrap();
    }

    #[test]
    fn zero_means_no_cap() {
        let gate = Gate::new(0, 0);
        let passes: Vec<_> = (0..1000)
            .map(|_| gate.enter(ip("192.0.2.1")).unwrap())
            .collect();
        assert_eq!(gate.open(), 1000);
        drop(passes);
        assert_eq!(gate.open(), 0);
        assert!(gate.lock().by_address.is_empty());
    }
}
