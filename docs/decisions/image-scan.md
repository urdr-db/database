# Trivy scans the Docker images before a release

Taken on 25 Dec 2026 by Martin. (Draft: the list of crates inside the program is proposed and not yet decided.)

**Choice.** `release.yml` scans both Docker images with [Trivy](https://trivy.dev) after they are built and tested and before anything is published (`scripts/scan-image.py`). The binaries are built with `cargo auditable`, which keeps the list of crates inside the program, so that a scan sees them.

**Why.** An image holds more than our program: the base it is built on brings a small part of Debian. Dependabot and `cargo deny` watch our crates, but nothing watched the base. The first scan, on 25 December, found four Debian updates missing in it, because Debian 12's base had had no updates since August.

**What stops a release**

- A weakness rated high or critical for which a fixed version exists. Take the fix, then run the release again.
- A password or key left in a file.
- No crates found inside `urdr`. Trivy says "0 problems" about a program it cannot look into, which would be false comfort.
- Trivy failing, for example because its list of weaknesses cannot be downloaded.

Everything else is a warning on the run: lower ratings, and weaknesses without a fix, since waiting would not help there. Debian often gives an update no rating, so the warnings are worth reading.

**Accepting a weakness.** One that does not affect Urðr goes into `.trivyignore.yaml`, with the reason and a date on which it counts again.

**The scanner is a risk too.** In March 2026 attackers published a hijacked Trivy that stole secrets from build systems ([GHSA-69fq-xp46-6x23](https://github.com/aquasecurity/trivy/security/advisories/GHSA-69fq-xp46-6x23)). So its image is named by digest, not by a tag that can be moved, and it runs in a job of its own that holds no secrets and only reads a copy of the images. The digest is moved by hand, after a look at Trivy's advisories. `cargo-auditable` is pinned to one version and takes part in the build itself, like the compiler; it is maintained by the Rust Secure Code working group.

**What it costs.** About 4 KB in the program, one more job of a few minutes in a release, and the time to install `cargo-auditable`.

**What it does not cover.** Studio's own JavaScript libraries, which its repository checks. And weaknesses that become known after a release: the maintainer's daily security check scans the newest release again.

**Not chosen.**

- Only warning: a serious weakness would go out if nobody read the warning.
- Stopping at any weakness: Debian has known weaknesses without a fix at almost any time, so releases would wait for others.
- Scanning only the SBOM (decision `release-sboms`) instead of the program: people who scan the image themselves would still see only the base.
- Trivy's GitHub Action: its version tags were moved in the attack, and it brings a second program to trust.
