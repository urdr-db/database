# Cyber Resilience Act self-assessment

- Product: the Urðr database server `urdr`, the TypeScript client
  `@urdr/client` and the Docker images, built from
  [urdr-db/database](https://github.com/urdr-db/database). Urðr Studio and
  the VS Code extension are released from their own repositories and
  assessed there.
- Assessed: `main` after 0.5.3, 6 Dec 2026.

## What this page is, and what it is not

The EU Cyber Resilience Act (Regulation (EU) 2024/2847, the "CRA") sets
security rules for software sold in the EU: the product must be secure by
design, and its maker must handle flaws for years after release. Urðr is
free software published without a commercial activity, so the Act most
likely does not apply to it (recitals 18 and 19). We follow its rules
anyway, as a measure of how Urðr is built (decision `security-policy`).

This page maps each rule to the evidence in this repository, so anyone,
including a company that wants to build on Urðr, can check how far it
holds. It is a voluntary self-assessment. It is **not** an EU declaration
of conformity, Urðr carries **no CE mark**, and nothing here is legal
advice.

Status: **met** means the evidence is in place; **partial** means part is
missing or planned; **not applicable** says why.

## Annex I part I: properties of the product

| # | Rule | Status | Evidence |
| --- | --- | --- | --- |
| 1 | Security fitting the risks | Met | [Risk assessment](risk-assessment.md); periodic security reviews |
| 2a | No known exploitable vulnerabilities at release | Partial | No open High or Medium finding in released code since 0.5.1; `cargo deny`, Dependabot alerts and, before a release, a Trivy scan of the Docker images (decision `image-scan`). The Low findings L4 and L5 are fixed in the release after 0.5.3 |
| 2b | Secure by default, with a way back to the original state | Met | Listens on `127.0.0.1`; TLS always on; random admin password; sandbox closed; metrics off; image non-root. Reset: [Starting over with a clean server](../guide/production.md#starting-over-with-a-clean-server) |
| 2c | Flaws fixed by updates, and users told about them | Partial | Security patch releases for the latest line and advisories ([`SECURITY.md`](../../SECURITY.md)). No in-product update notice; the server does not update itself, for the reasons in the risk assessment |
| 2d | Protection from unauthorised access | Met | SCRAM-SHA-256, tokens stored hashed, grants checked in the engine, login back-off ([authentication](authentication.md), [permissions](permissions.md)) |
| 2e | Confidentiality of data in transit and at rest | Met | TLS always on; stored files on encrypted storage by design (decision `data-at-rest`, [production guide](../guide/production.md#keeping-stored-data-private)) |
| 2f | Integrity of data and programs | Met | Write-ahead log and MVCC; page checks; crash simulation; grants on every write |
| 2g | Only the data needed | Met | No telemetry or update check; request log and metrics hold no query text, content or credentials |
| 2h | Availability, resilience against denial of service | Met | Connection, request, upload, memory and time limits ([security guide](../guide/security.md#query-limits)) |
| 2i | No harm to other systems | Met | Network access from queries needs a server opening and a grant; only public addresses |
| 2j | Small attack surface | Met | Sandbox closed, metrics off, WebSocket origin check, one port |
| 2k | Limit the impact of an attack | Met | Rust; `unsafe` only in three crates, checked by `cargo xtask check-layers`; content security policies |
| 2l | Log security-relevant activity, with a way to opt out | Met | Every login and request in the [request log](../guide/security.md#the-request-log) (`--log-keep 0` keeps none in memory, `--log-file` is opt-in); server events at a chosen `--log-level` ([monitoring](../guide/monitoring.md)) |
| 2m | Let users remove their data for good and take it elsewhere | Met | [Removing a server's data for good](../guide/production.md#removing-a-servers-data-for-good); `urdr export` and backups |

## Annex I part II: handling vulnerabilities

| # | Rule | Status | Evidence |
| --- | --- | --- | --- |
| 1 | Know the components; software bill of materials | Met | CycloneDX SBOMs on every release (decision `release-sboms`); lock files |
| 2 | Fix flaws without delay; security fixes apart from features | Met | Patch releases on the latest line ([`SECURITY.md`](../../SECURITY.md)) |
| 3 | Test security regularly | Met | Weekly security reviews, `cargo deny` in CI, fuzzing, crash simulation |
| 4 | Publish fixed flaws | Partial | GitHub Security Advisories per [`SECURITY.md`](../../SECURITY.md); advisories for the flaws fixed before the policy are being published |
| 5 | A coordinated disclosure policy | Met | [`SECURITY.md`](../../SECURITY.md) |
| 6 | A contact for reporting flaws | Partial | GitHub private vulnerability reporting, named in `SECURITY.md`; being turned on for this repository |
| 7 | Distribute updates securely | Partial | HTTPS downloads, `SHA256SUMS`, actions pinned to commits. Build attestations planned |
| 8 | Free security updates, with advisories | Met | Every release is free; advisories say how urgent an update is |

## Annex II: information for users

| Item | Where |
| --- | --- |
| Who makes it, and how to reach them | The Urðr maintainers, through the [urdr-db](https://github.com/urdr-db) organisation on GitHub |
| Where to report a flaw | [`SECURITY.md`](../../SECURITY.md) |
| What it is for, and the environment it expects | [Risk assessment](risk-assessment.md#intended-use-and-environment) |
| Risks of foreseeable misuse | [Risk assessment](risk-assessment.md#risks-we-accept-and-why) |
| Support period | [`SECURITY.md`](../../SECURITY.md#which-versions-get-fixes): the latest 0.x line; 1.0 will state a period in years |
| Secure installation and use | [Getting started](../guide/getting-started.md), [Running a server in production](../guide/production.md), [Users, security and limits](../guide/security.md) |
| Installing updates | [Upgrading Urdr](../guide/upgrading.md) |
| Removing data and retiring a server | [Production guide](../guide/production.md#removing-a-servers-data-for-good) |
| Software bill of materials | On each [release](https://github.com/urdr-db/database/releases); see [Checking what a release is built from](../guide/production.md#checking-what-a-release-is-built-from) |
| EU declaration of conformity | Not applicable: Urðr is outside the Act and makes no such declaration |

## Annex VII: technical documentation

| Item | Where |
| --- | --- |
| General description and intended use | [`README.md`](../../README.md), [Risk assessment](risk-assessment.md#intended-use-and-environment) |
| Design and architecture | [`ARCHITECTURE.md`](../../ARCHITECTURE.md), [decision records](../decisions/README.md) |
| How security is designed in | [Risk assessment](risk-assessment.md), [authentication](authentication.md), [permissions](permissions.md) |
| How vulnerabilities are handled | [`SECURITY.md`](../../SECURITY.md), decision `security-policy` |
| Production and release process | [`docs/releasing.md`](../releasing.md), [`docs/ci.md`](../ci.md) |
| Test reports | CI runs on every pull request; [`docs/testing/`](../testing/) |
| Software bill of materials | Release assets, decision `release-sboms` |
| Standards applied | None formally. The controls follow the CRA's Annex I directly; TLS, SCRAM (RFC 5802, RFC 7677) and CycloneDX are open standards |

## Product class

If the Act applied, Urðr would be a product of the **default class**: no
core function of the server, client or images appears in Annex III or IV
(identity management, browsers, password managers, operating systems and
the like). A default-class product may be assessed by its maker alone
(module A, internal control), which is the form this page follows.

## Still to do

- Publish advisories for the flaws fixed before the policy (M5, H3, M7, M8).
- Turn on private vulnerability reporting for this repository.
- Build attestations for binaries and images.
