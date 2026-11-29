# Security policy and advisories

Taken on 29 Nov 2026 by Martin, after checking Urðr against the EU Cyber
Resilience Act (Regulation (EU) 2024/2847).

Urðr is free software published without a commercial activity, so the Act
most likely does not apply to it. Urðr meets the Act's rules anyway, as a
quality bar for how it is built, and starts with the vulnerability-handling
rules of Annex I part II that cost the least:

- **`SECURITY.md`** is the coordinated disclosure policy: reports go through
  GitHub's private vulnerability reporting; we confirm receipt within 7
  days, assess within 14 and publish when the fix is out or after 90 days,
  whichever comes first. Exploited flaws follow the Act's 24-hour, 72-hour
  and 14-day timeline (Article 14) as our own rule.
- **Supported versions:** the latest 0.x minor line gets security fixes as
  patch releases without new features; earlier lines do not. 1.0 will state
  a support period (decision `release-versioning`).
- **Advisories:** every fixed flaw that reached a release gets a GitHub
  Security Advisory with affected and fixed versions, impact, severity and
  remedy, and a CVE for High and Medium flaws. Release notes list them
  under a **Security** heading (`docs/releasing.md`). Flaws fixed before
  they reached a release get none.

Flaws fixed before this decision are given advisories after the fact where
they reached a release: M5 (backup restore by a user manager, 0.1.x, fixed
in 0.2.0), H3 (schema import cycles crash the server, 0.2.0 to 0.3.1, fixed
in 0.4.0) and M7 (stored XHTML runs scripts on the Studio origin, 0.1.0 to
0.3.1, fixed in 0.4.0).

Other options considered: no fixed response times, which commits to
nothing but reads as unmaintained; and a 48-hour first answer, which one
maintainer cannot keep through weekends and holidays.
