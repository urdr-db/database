#!/usr/bin/env python3
"""Scans Docker images for known weaknesses with Trivy (decision `image-scan`).

    python3 scripts/scan-image.py urdr:release urdr:release-headless

Trivy compares what an image holds (the Debian packages of its base and
the crates `cargo auditable` lists inside `urdr`) with public lists of
known weaknesses, and looks for passwords and keys left in files. The
release stops (exit status 1) when it finds

- a weakness rated high or critical for which a fixed version exists;
- a password or key;
- no crates at all: then the scan was blind, not clean.

Everything else is printed as a warning. A weakness that does not affect
Urðr can be accepted in `.trivyignore.yaml`, with a reason and a date on
which it counts again.

Trivy's own releases were hijacked in March 2026 to steal secrets from
build systems (GHSA-69fq-xp46-6x23), so its image is named by digest and
gets nothing but the image to scan: no secrets, no Docker socket, no
checkout. Before moving the digest, look for newer advisories at
https://github.com/aquasecurity/trivy/security/advisories.

Needs Docker and the network, for Trivy's list of weaknesses. Behind a
proxy, `URDR_SCAN_DOCKER_ARGS` holds further arguments for `docker run`.
"""

import json
import os
import pathlib
import shlex
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
# aquasec/trivy:0.77.0
TRIVY = "aquasec/trivy@sha256:6c905f47039ccead7e05e9c452b9a880e02d5a410d7eb6b70fa71fd9f7f54a36"
SEVERITIES = ["CRITICAL", "HIGH", "MEDIUM", "LOW", "UNKNOWN"]
STOPPING = {"CRITICAL", "HIGH"}
TIMEOUT = 600


def scan(image: str, work: pathlib.Path) -> dict:
    """Trivy's report on `image`."""
    tar, report = work / "image.tar", work / "report.json"
    subprocess.run(["docker", "save", image, "-o", tar], check=True, timeout=TIMEOUT)
    command = ["docker", "run", "--rm", "--user", f"{os.getuid()}:{os.getgid()}"]
    command += shlex.split(os.environ.get("URDR_SCAN_DOCKER_ARGS", ""))
    command += ["-v", f"{work}:/work", TRIVY, "image", "--input", "/work/image.tar"]
    command += ["--cache-dir", "/work/cache", "--ignorefile", "/work/.trivyignore.yaml"]
    command += ["--scanners", "vuln,secret", "--list-all-pkgs", "--skip-version-check"]
    command += ["--quiet", "--format", "json", "--output", "/work/report.json"]
    subprocess.run(command, check=True, timeout=TIMEOUT)
    return json.loads(report.read_text())


def judge(report: dict) -> tuple[list[str], list[str], int]:
    """What stops the release, what only warns, and the number of crates seen."""
    stops, warnings, crates = [], [], 0
    for result in report.get("Results") or []:
        if result.get("Type") == "rustbinary":
            crates += len(result.get("Packages") or [])
        for secret in result.get("Secrets") or []:
            stops.append(f"{secret['Title']} in {result['Target']}")
        found = result.get("Vulnerabilities") or []
        for v in sorted(found, key=lambda v: SEVERITIES.index(v["Severity"])):
            fixed = v.get("FixedVersion")
            line = f"{v['Severity'].lower()}: {v['VulnerabilityID']} in {v['PkgName']} {v['InstalledVersion']}"
            line += f", fixed in {fixed}" if fixed else ", no fix yet"
            stop = v["Severity"] in STOPPING and fixed
            (stops if stop else warnings).append(line)
    if crates == 0:
        stops.append("Trivy saw no crates inside `urdr`: was it built with `cargo auditable`?")
    return stops, warnings, crates


def main(images: list[str]) -> int:
    if not images:
        sys.exit(__doc__)
    stopped = False
    summary = []
    on_github = os.environ.get("GITHUB_ACTIONS") == "true"
    with tempfile.TemporaryDirectory(prefix="scan-image-") as tmp:
        work = pathlib.Path(tmp)
        (work / "cache").mkdir()
        shutil.copy(ROOT / ".trivyignore.yaml", work)
        for image in images:
            try:
                report = scan(image, work)
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as e:
                sys.exit(f"{image} was not scanned, so nothing is known about it: {e.cmd[:2]} failed; see above")
            stops, warnings, crates = judge(report)
            stopped = stopped or bool(stops)
            summary.append(f"**{image}**: {crates} crates seen, {len(stops)} to fix, {len(warnings)} warnings")
            for level, lines in (("error", stops), ("warning", warnings)):
                for line in lines:
                    print(f"::{level}::{image}: {line}" if on_github else f"{level}: {image}: {line}")
                    summary.append(f"- {level}: {line}")
            summary.append("")
    text = "\n".join(summary)
    print(text)
    if path := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(path, "a", encoding="utf-8") as out:
            out.write(f"### Image scan\n\n{text}\n")
    return 1 if stopped else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
