# Security policy

This page says how to tell us about a security flaw in Urðr, what we do
with the report, and which versions get fixes. It follows decision
`security-policy`, which applies the vulnerability-handling rules of the
EU Cyber Resilience Act (Regulation (EU) 2024/2847, Annex I part II) to
Urðr as a quality bar. Urðr is free software published without a
commercial activity, so the Act most likely does not bind it; we meet
these rules anyway.

## What this covers

Everything built from this repository:

- the database server and command-line tool `urdr`, and its Rust crates;
- the TypeScript client `@urdr/client`;
- the Docker images on GHCR, including the Urðr Studio files they carry;
- the protocol specification, where a flaw in the design itself puts
  users at risk.

Urðr Studio (in the browser and as the desktop app) and the Urðr-XML
extension for VS Code live in their own repositories,
[urdr-db/studio](https://github.com/urdr-db/studio) and
[urdr-db/vs-code-extension](https://github.com/urdr-db/vs-code-extension).
Report flaws in them there, or here if you are not sure where a flaw
belongs.

## Which versions get fixes

Urðr is still at 0.x (decision `release-versioning`).

| Version | Security fixes |
| --- | --- |
| The latest 0.x minor release (now 0.5) | Yes, as a patch release of that line |
| Any earlier 0.x line | No: update to the latest release |
| Pre-releases (`-rc`, `-alpha`) | No |

A security fix ships as its own patch release, without new features,
whenever that can be done. Updates are free, and every release stays
downloadable from GitHub Releases and GHCR for at least 10 years.

When 1.0 comes, it will say how long each line gets security fixes.

## How to report a flaw

**Please do not open a public issue, pull request or discussion.**

Report it privately through GitHub: open the repository's
[Security tab](https://github.com/urdr-db/database/security) and
choose **Report a vulnerability**
([direct link](https://github.com/urdr-db/database/security/advisories/new)).
Only the maintainers see the report.

Helpful things to include:

- the version (`urdr --version`, or the image tag) and the operating system;
- what an attacker needs: no account, any logged-in user, a user with
  particular grants, access to the machine;
- the steps, a query or a request that shows the flaw, and what happens;
- what you think the impact is.

A rough report is welcome too. We would rather hear about a possible
flaw than miss a real one.

## What happens next

| Step | When |
| --- | --- |
| We confirm we received the report | within 7 days |
| We tell you whether we see it as a flaw, and how severe | within 14 days |
| A fix is released | as soon as we can, aiming for 90 days at most |
| The flaw is made public | when the fix is released, or after 90 days, whichever comes first |

We may agree with you to move the public date, for example when a fix
needs more time or when users need time to update first. We keep you
informed along the way and, unless you prefer otherwise, credit you in
the advisory.

### Flaws that are already being exploited

If we learn that a flaw is being used against real servers, we follow
the faster timeline the Cyber Resilience Act sets for manufacturers
(Article 14), as our own rule:

- within **24 hours**, a first public notice of the flaw, which versions
  it affects, and any way to protect a server before a fix exists;
- within **72 hours**, an update to that notice with what we know of the
  impact and the fix or workaround;
- within **14 days** of the fix being released, a final advisory with the
  cause and the fix.

## How we publish fixed flaws

Every fixed flaw that reached a release gets a
[GitHub Security Advisory](https://github.com/urdr-db/database/security/advisories)
that names the affected and fixed versions, describes the flaw and its
impact, gives its severity, and says how to fix or work around it. We
ask GitHub to assign a CVE number for High and Medium flaws. The release
notes of the fixing release list the advisories under a **Security**
heading.

Severity follows the scale of our security reviews:

- **High**: someone on the network or a logged-in user can crash the
  server, take over other accounts, or gain privileges they were not
  given.
- **Medium**: a realistic way to exhaust the server or weaken a safeguard,
  needing some effort or access.
- **Low**: hardening, or a flaw in code that nothing reaches yet.

Flaws that never reached a release are fixed in ordinary pull requests
and get no advisory.

## Testing in good faith

Test on a server you run yourself, not on someone else's. Do not read,
change or delete other people's data, and do not degrade a service
others rely on. If you follow this page, we will not take any action
against you for your research, and we will treat your report as a help.

## More about how Urðr is secured

- [Risk assessment](docs/security/risk-assessment.md): what Urðr
  protects, against whom, and which control answers each risk.
- [Cyber Resilience Act self-assessment](docs/security/cra-self-assessment.md):
  each rule of the Act mapped to its evidence here. Voluntary; Urðr
  carries no CE mark.
