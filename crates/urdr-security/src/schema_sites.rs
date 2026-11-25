//! The sites schemas may be fetched from (package SA-08, decision
//! `schema-sources`).
//!
//! A document may name its schema by a web address, such as TEI's
//! `https://tei-c.org/release/xml/tei/custom/schema/relaxng/tei_all.rng`.
//! The server downloads such a schema once and keeps the copy, but only
//! when every one of these holds:
//!
//! 1. the address is `https:`, with no user name or password in it; or
//!    plain `http:` when the user who asks has agreed to it after being
//!    told the dangers ([`SchemaSites::check_with`], decision
//!    `schema-sources`: a plain download can be read and changed on the
//!    way, and its copy is then used by everyone);
//! 2. its host matches a pattern the administrator listed
//!    ([`SchemaSitesConfig::hosts`], `[schemas] hosts` in `urdr.toml`),
//!    with the same patterns as the query sandbox's hosts;
//! 3. every address the host name resolves to is a public one
//!    ([`is_public`]): never the server itself, its private network,
//!    link-local addresses (where cloud metadata services live) or any
//!    other special range. The connection then goes to an address that
//!    was checked, not to the name again, so a name that resolves
//!    differently a second time (DNS rebinding) cannot slip through;
//! 4. each redirect passes 1 to 3 again.
//!
//! The list is separate from the sandbox's and needs no `network` grant:
//! a schema download only reads one document, once, and its bytes are
//! used only as a schema. It is empty by default, so nothing is fetched
//! until an administrator lists a site. The checks are the server's, so
//! they are the same for every client.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use crate::access::AccessError;
use crate::sandbox::HostPattern;

/// Default largest schema document fetched: 32 MiB. TEI's `tei_all.rng`
/// is under 4 MiB.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 32 << 20;
/// Default most bytes the fetched copies may take together: 512 MiB.
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 512 << 20;
/// Default most fetched copies kept.
pub const DEFAULT_MAX_FILES: usize = 1000;
/// Default longest one download may take, redirects included.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Most redirects followed for one download.
pub const MAX_REDIRECTS: usize = 5;

/// What the administrator allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaSitesConfig {
    /// Host patterns: `tei-c.org`, `*.example.org` (subdomains, not the
    /// domain itself), either with `:PORT`. Empty allows nothing.
    pub hosts: Vec<String>,
    /// Largest document one download may return.
    pub max_file_bytes: u64,
    /// Most bytes all kept copies may take together.
    pub max_total_bytes: u64,
    /// Most copies kept.
    pub max_files: usize,
    /// Longest one download may take, from the first connection to the
    /// last byte, redirects included.
    pub timeout: Duration,
}

impl Default for SchemaSitesConfig {
    fn default() -> Self {
        Self {
            hosts: Vec::new(),
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            max_files: DEFAULT_MAX_FILES,
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

/// A schema address that passed [`SchemaSites::check`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaUrl {
    /// The address as checked, without any `#fragment`, with the host in
    /// lower case.
    pub url: String,
    /// The host name, or an IP address (IPv6 without brackets).
    pub host: String,
    /// The port, 443 (80 for `http:`) unless the address names one.
    pub port: u16,
    /// What follows the host and port: path and query, at least `/`.
    pub path: String,
    /// `false` for a plain `http:` address, which is fetched without TLS.
    pub secure: bool,
}

/// The resolved list of schema sites and the download limits.
#[derive(Clone, Debug)]
pub struct SchemaSites {
    hosts: Vec<HostPattern>,
    config: SchemaSitesConfig,
    /// Patterns an administrator added while the server runs, besides
    /// the configuration's.
    added: Vec<String>,
    internal: bool,
}

impl Default for SchemaSites {
    fn default() -> Self {
        Self::none()
    }
}

impl fmt::Display for SchemaSites {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} schema site pattern(s)", self.hosts.len())
    }
}

impl SchemaSites {
    /// No sites: no schema is ever fetched.
    #[must_use]
    pub fn none() -> Self {
        Self {
            hosts: Vec::new(),
            config: SchemaSitesConfig::default(),
            added: Vec::new(),
            internal: false,
        }
    }

    /// Resolves `config`. Fails if a host pattern is malformed or a limit
    /// is zero.
    pub fn new(config: &SchemaSitesConfig) -> Result<Self, AccessError> {
        let hosts = config
            .hosts
            .iter()
            .map(|h| HostPattern::parse(h))
            .collect::<Result<Vec<_>, _>>()?;
        if config.max_file_bytes == 0
            || config.max_total_bytes == 0
            || config.max_files == 0
            || config.timeout.is_zero()
        {
            return Err(AccessError::Invalid(
                "schema download limits must be above zero".to_owned(),
            ));
        }
        Ok(Self {
            hosts,
            config: config.clone(),
            added: Vec::new(),
            internal: false,
        })
    }

    /// Checks a host pattern as [`SchemaSitesConfig::hosts`] takes them
    /// and returns it in lower case. `AccessError::Invalid` if malformed.
    pub fn pattern(text: &str) -> Result<String, AccessError> {
        HostPattern::parse(text.trim())?;
        Ok(text.trim().to_ascii_lowercase())
    }

    /// These sites with `added`, the patterns an administrator added
    /// while the server runs, in place of any added before. The
    /// configuration's own patterns stay ([`SchemaSites::fixed`]).
    pub fn with_added(&self, added: &[String]) -> Result<Self, AccessError> {
        let mut out = self.clone();
        out.hosts = self
            .config
            .hosts
            .iter()
            .chain(added)
            .map(|h| HostPattern::parse(h))
            .collect::<Result<Vec<_>, _>>()?;
        out.added = added.to_vec();
        Ok(out)
    }

    /// The patterns from the configuration, which only it can change.
    #[must_use]
    pub fn fixed(&self) -> &[String] {
        &self.config.hosts
    }

    /// The patterns an administrator added while the server runs.
    #[must_use]
    pub fn added(&self) -> &[String] {
        &self.added
    }

    /// Lets downloads reach addresses inside the server's own network,
    /// such as `127.0.0.1`, which [`is_public`] refuses otherwise. For a
    /// program that embeds the engine and serves its own schemas locally,
    /// and for tests with a local web server. The server's configuration
    /// has no setting for it.
    #[must_use]
    pub fn allowing_internal_addresses(mut self) -> Self {
        self.internal = true;
        self
    }

    /// True if no site is listed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    /// The limits.
    #[must_use]
    pub fn limits(&self) -> &SchemaSitesConfig {
        &self.config
    }

    /// Checks that `url` may be fetched: `https:`, no user information,
    /// and a listed host. `AccessError::Denied` names what is wrong, and
    /// for an unlisted host the pattern that would allow it, so a message
    /// can tell the administrator what to add.
    pub fn check(&self, url: &str) -> Result<SchemaUrl, AccessError> {
        self.check_with(url, false)
    }

    /// [`SchemaSites::check`], also allowing a plain `http:` address on a
    /// listed host with `plain_http`: only when the user who asks has
    /// agreed to it. The other checks are the same.
    pub fn check_with(&self, url: &str, plain_http: bool) -> Result<SchemaUrl, AccessError> {
        let parsed = parse_url(url, plain_http, "schema address")?;
        let default_port = if parsed.secure { 443 } else { 80 };
        // Patterns write IPv6 addresses in brackets.
        let name = if parsed.host.contains(':') {
            format!("[{}]", parsed.host)
        } else {
            parsed.host.clone()
        };
        if self.hosts.iter().any(|h| h.matches(&name, parsed.port)) {
            Ok(parsed)
        } else {
            Err(AccessError::Denied(format!(
                "{} is not on the server's list of schema sites; an administrator \
                 can add {:?} to [schemas] hosts in urdr.toml or start the server \
                 with --allow-schema-host",
                parsed.host,
                if parsed.port == default_port {
                    name
                } else {
                    format!("{name}:{}", parsed.port)
                }
            )))
        }
    }

    /// Checks that a download of `url` may connect to `address`, one of
    /// the addresses its host resolved to.
    pub fn check_address(&self, url: &SchemaUrl, address: IpAddr) -> Result<(), AccessError> {
        if self.internal || is_public(address) {
            Ok(())
        } else {
            Err(AccessError::Denied(format!(
                "{} resolves to {address}, an address inside the server's own \
                 network, which schema downloads never reach",
                url.host
            )))
        }
    }
}

/// Whether `url` is a plain `http:` address, whatever else is wrong
/// with it.
#[must_use]
pub fn is_plain_http(url: &str) -> bool {
    url.split_once("://")
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("http"))
}

/// Splits an `https:` address, or with `plain_http` an `http:` one, into
/// host, port and path. `what` names the address in messages.
pub(crate) fn parse_url(url: &str, plain_http: bool, what: &str) -> Result<SchemaUrl, AccessError> {
    let denied = |why: &str| AccessError::Denied(format!("{what} {url:?}: {why}"));
    let url = url.split('#').next().unwrap_or(url);
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(denied("not an absolute https: address"));
    };
    let secure = scheme.eq_ignore_ascii_case("https");
    if !secure && !(plain_http && scheme.eq_ignore_ascii_case("http")) {
        return Err(denied(if plain_http {
            "only https: and http: addresses are fetched"
        } else if scheme.eq_ignore_ascii_case("http") {
            "schemas are fetched over plain http: only when the user agrees to it"
        } else {
            "schemas are fetched over https: only"
        }));
    }
    let default_port = if secure { 443 } else { 80 };
    if url.chars().any(|c| c.is_control() || c == ' ' || c == '\\') {
        return Err(denied(
            "the address holds spaces, backslashes or control characters",
        ));
    }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    if authority.contains('@') {
        return Err(denied(
            "addresses with a user name or password are not fetched",
        ));
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (h, after) = v6
            .split_once(']')
            .ok_or_else(|| denied("bad IPv6 address"))?;
        h.parse::<Ipv6Addr>()
            .map_err(|_| denied("bad IPv6 address"))?;
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':').ok_or_else(|| denied("bad port"))?),
        };
        (h.to_ascii_lowercase(), port)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h.to_ascii_lowercase(), Some(p)),
            None => (authority.to_ascii_lowercase(), None),
        }
    };
    let port = match port {
        None | Some("") => default_port,
        Some(p) => p
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| denied("bad port"))?,
    };
    let host = host.trim_end_matches('.').to_owned();
    let name_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b':');
    if !name_ok {
        return Err(denied(
            "the host name must be ASCII (write international names in punycode)",
        ));
    }
    let path = if path.is_empty() {
        "/".to_owned()
    } else if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_owned()
    };
    let shown_host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.clone()
    };
    let shown_port = if port == default_port {
        String::new()
    } else {
        format!(":{port}")
    };
    let scheme = if secure { "https" } else { "http" };
    Ok(SchemaUrl {
        url: format!("{scheme}://{shown_host}{shown_port}{path}"),
        host,
        port,
        path,
        secure,
    })
}

/// Whether `address` is an ordinary public internet address. Refused are
/// the unspecified, loopback, private (RFC 1918, unique local), shared
/// (RFC 6598), link-local, multicast, broadcast, documentation,
/// benchmarking and reserved ranges, and IPv6 forms that carry an IPv4
/// address (mapped, compatible, NAT64, 6to4) when that address is not
/// public. IPv6 must be global unicast (`2000::/3`), and Teredo is
/// refused because its endpoint cannot be checked.
#[must_use]
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => is_public_v4(a),
        IpAddr::V6(a) => is_public_v6(a),
    }
}

fn is_public_v4(a: Ipv4Addr) -> bool {
    let [b0, b1, b2, _] = a.octets();
    !(b0 == 0
        || b0 == 10
        || b0 == 127
        || (b0 == 100 && (64..128).contains(&b1))
        || (b0 == 169 && b1 == 254)
        || (b0 == 172 && (16..32).contains(&b1))
        || (b0 == 192 && b1 == 0 && b2 == 0)
        || (b0 == 192 && b1 == 0 && b2 == 2)
        || (b0 == 192 && b1 == 88 && b2 == 99)
        || (b0 == 192 && b1 == 168)
        || (b0 == 198 && (b1 == 18 || b1 == 19))
        || (b0 == 198 && b1 == 51 && b2 == 100)
        || (b0 == 203 && b1 == 0 && b2 == 113)
        || b0 >= 224)
}

fn is_public_v6(a: Ipv6Addr) -> bool {
    let s = a.segments();
    let embedded = |hi: u16, lo: u16| {
        Ipv4Addr::new(
            (hi >> 8) as u8,
            (hi & 0xff) as u8,
            (lo >> 8) as u8,
            (lo & 0xff) as u8,
        )
    };
    // IPv4-mapped ::ffff:a.b.c.d and IPv4-compatible ::a.b.c.d.
    if s[..5] == [0; 5] && (s[5] == 0xffff || s[5] == 0) {
        return s[5] == 0xffff && is_public_v4(embedded(s[6], s[7]));
    }
    // NAT64 64:ff9b::/96.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return is_public_v4(embedded(s[6], s[7]));
    }
    // Global unicast only.
    if s[0] & 0xe000 != 0x2000 {
        return false;
    }
    // 6to4 2002::/16 carries an IPv4 address.
    if s[0] == 0x2002 {
        return is_public_v4(embedded(s[1], s[2]));
    }
    // Teredo 2001::/32, ORCHID and other IETF ranges 2001:0000::/23,
    // documentation 2001:db8::/32 and 3fff::/20.
    !((s[0] == 0x2001 && s[1] < 0x0200)
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        || (s[0] & 0xfff0) == 0x3ff0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn sites(hosts: &[&str]) -> SchemaSites {
        SchemaSites::new(&SchemaSitesConfig {
            hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
            ..SchemaSitesConfig::default()
        })
        .unwrap()
    }

    #[test]
    fn empty_list_allows_nothing() {
        let s = SchemaSites::none();
        assert!(s.is_empty());
        assert!(s.check("https://tei-c.org/a.rng").is_err());
    }

    #[test]
    fn listed_https_hosts_only() {
        let s = sites(&["tei-c.org", "*.example.org", "schemas.test:8443"]);
        let u = s.check("https://TEI-C.org/release/tei_all.rng#x").unwrap();
        assert_eq!(u.host, "tei-c.org");
        assert_eq!(u.port, 443);
        assert_eq!(u.path, "/release/tei_all.rng");
        assert_eq!(u.url, "https://tei-c.org/release/tei_all.rng");
        assert_eq!(s.check("https://tei-c.org").unwrap().path, "/");
        assert_eq!(s.check("https://tei-c.org?a=1").unwrap().path, "/?a=1");
        assert!(s.check("https://www.example.org/s.xsd").is_ok());
        assert!(s.check("https://schemas.test:8443/s.xsd").is_ok());
        for bad in [
            "http://tei-c.org/a.rng",
            "ftp://tei-c.org/a.rng",
            "file:///etc/passwd",
            "https://www.tei-c.org/a.rng",
            "https://example.org/s.xsd",
            "https://tei-c.org.evil.test/a.rng",
            "https://user:pw@tei-c.org/a.rng",
            "https://evil.test@tei-c.org/a.rng",
            "https://schemas.test/s.xsd",
            "https://tei-c.org:0/a",
            "https://tei-c.org:99999/a",
            "https://tei-c.org/a b",
            "https://tei-c.org\\@evil.test/",
            "https://tëi-c.org/a",
            "tei-c.org/a.rng",
            "/db/a.xsd",
        ] {
            assert!(s.check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plain_http_only_when_agreed() {
        let s = sites(&["tei-c.org"]);
        let e = s.check("http://tei-c.org/a.rng").unwrap_err().to_string();
        assert!(e.contains("agrees"), "{e}");
        let u = s.check_with("http://TEI-C.org/a.rng#x", true).unwrap();
        assert_eq!((u.port, u.secure), (80, false));
        assert_eq!(u.url, "http://tei-c.org/a.rng");
        assert_eq!(
            s.check_with("http://tei-c.org:8080/a", true).unwrap().url,
            "http://tei-c.org:8080/a"
        );
        assert!(s.check_with("https://tei-c.org/a", true).unwrap().secure);
        // Agreeing allows plain http on listed sites, nothing else.
        for bad in [
            "http://example.org/a",
            "ftp://tei-c.org/a",
            "http://u@tei-c.org/a",
        ] {
            assert!(s.check_with(bad, true).is_err(), "{bad}");
        }
        assert!(is_plain_http("HTTP://x/y"));
        assert!(!is_plain_http("https://x/y"));
    }

    #[test]
    fn unlisted_message_names_the_pattern() {
        let s = sites(&["tei-c.org"]);
        let e = s.check("https://www.tei-c.org/a").unwrap_err().to_string();
        assert!(e.contains("\"www.tei-c.org\""), "{e}");
        assert!(e.contains("--allow-schema-host"), "{e}");
    }

    #[test]
    fn ip_literals() {
        let s = sites(&["[2001:4860::1]", "8.8.8.8"]);
        let u = s.check("https://[2001:4860::1]/x").unwrap();
        assert_eq!(u.host, "2001:4860::1");
        assert_eq!(u.url, "https://[2001:4860::1]/x");
        assert!(s.check("https://8.8.8.8/x").is_ok());
    }

    #[test]
    fn public_addresses() {
        let p = |s: &str| is_public(s.parse().unwrap());
        for public in [
            "8.8.8.8",
            "1.1.1.1",
            "151.101.1.1",
            "2606:4700::1111",
            "2001:4860:4860::8888",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ] {
            assert!(p(public), "{public}");
        }
        for internal in [
            "0.0.0.0",
            "127.0.0.1",
            "127.8.9.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "239.1.1.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "2002:a00:1::",
            "2001::1",
            "2001:db8::1",
            "100::1",
            "3fff::1",
        ] {
            assert!(!p(internal), "{internal}");
        }
        assert!(p("172.32.0.1"));
        assert!(p("100.128.0.1"));
    }

    #[test]
    fn internal_addresses_refused_unless_allowed() {
        let s = sites(&["localhost"]);
        let u = s.check("https://localhost/x").unwrap();
        let lo: IpAddr = "127.0.0.1".parse().unwrap();
        assert!(s.check_address(&u, lo).is_err());
        assert!(
            s.allowing_internal_addresses()
                .check_address(&u, lo)
                .is_ok()
        );
    }

    #[test]
    fn added_patterns_extend_the_fixed_ones() {
        let s = sites(&["tei-c.org"]);
        assert!(s.check("https://www.example.org/a").is_err());
        let more = s.with_added(&["*.example.org".to_owned()]).unwrap();
        assert!(more.check("https://www.example.org/a").is_ok());
        assert!(more.check("https://tei-c.org/a").is_ok());
        assert_eq!(more.fixed(), ["tei-c.org"]);
        assert_eq!(more.added(), ["*.example.org"]);
        let fewer = more.with_added(&[]).unwrap();
        assert!(fewer.check("https://www.example.org/a").is_err());
        assert!(s.with_added(&["a*b".to_owned()]).is_err());
        assert_eq!(SchemaSites::pattern(" TEI-C.org ").unwrap(), "tei-c.org");
        assert!(SchemaSites::pattern("*").is_err());
    }

    #[test]
    fn limits_must_be_positive() {
        let c = SchemaSitesConfig {
            max_file_bytes: 0,
            ..SchemaSitesConfig::default()
        };
        assert!(SchemaSites::new(&c).is_err());
    }
}
