#!/usr/bin/env python3
"""Decides which ci.yml jobs a change needs (decision `ci-labels`).

Prints `key=true|false` lines for GitHub Actions outputs:

  rust        something besides documentation, the TypeScript client, Urðr
              Studio and the Docker files changed: the Rust build, lint,
              test, MSRV and cross-check jobs
  qt3         a crate the QT3 runner uses changed: the QT3 report
  typescript  the TypeScript client, Studio, the user guide Studio shows, the
              protocol spec or a crate the client sees on the wire changed
  deny        a Cargo manifest, Cargo.lock or deny.toml changed: cargo deny

Usage: scripts/ci-select.py <event> <base> <head>

<event> is the GitHub event name. Pushes (to main) and any change to shared
build files run everything. Labels on the pull request, as a JSON list in
the LABELS environment variable, force a job on: `ci: qt3`, `ci: typescript`,
`ci: deny`, or `ci: everything` for all of them, the Rust jobs included.

A file that no rule below names counts as Rust, so a new kind of file runs
the Rust jobs until a rule says otherwise.

Crate dependencies come from `cargo metadata`, so a new crate or dependency
needs no change here. Only standard library modules, so it runs on a bare
runner.
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

# Documentation: Markdown anywhere, changelog.d/, licence files and images
# under docs/. Other files under docs/ are not documentation: a Rust test
# reads docs/http-api.openapi.json.
DOCS = re.compile(r"^changelog\.d/|\.md$|(^|/)LICENSE[^/]*$|^docs/.*\.(png|svg|jpe?g|gif|webp)$")
# Files no Rust build or test reads: the TypeScript client, Studio, the
# slice 1 scenarios (Node scripts) and the Docker files.
NOT_RUST = re.compile(
    r"^(clients/typescript/|clients/studio/|tests/slice1/|Dockerfile$|\.dockerignore$|docker-compose\.yml$)"
)
# Files every build reads: a change to one of them runs every job.
SHARED = re.compile(
    r"^(Cargo\.toml|Cargo\.lock|rust-toolchain(\.toml)?|\.cargo/|\.config/|\.github/|scripts/)"
)
DENY = re.compile(r"(^|/)Cargo\.(toml|lock)$|^deny\.toml$")
# Studio builds the user guide (docs/guide) into its Guides page, so a guide
# change runs the TypeScript job even though it is Markdown.
TYPESCRIPT_PATHS = re.compile(r"^(clients/typescript/|clients/studio/|spec/protocol/|tests/slice1/|docs/guide/)")
# Crates whose changes the TypeScript client and Studio see directly: the
# wire protocol, the server and HTTP API, sessions and login, and how
# results are written. A change deeper in the engine (a parser, an index)
# reaches the client only through these, and the push to main runs the
# TypeScript job anyway.
TYPESCRIPT_CRATES = {
    "urdr-protocol",
    "urdr-server",
    "urdr-http-api",
    "urdr-engine",
    "urdr-security",
    "urdr-xml-serialize",
}

JOBS = ("rust", "qt3", "typescript", "deny")


def changed_files(base, head):
    """Files changed between base and head, or None if git cannot tell."""
    try:
        out = subprocess.run(
            ["git", "diff", "--name-only", base, head],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    except (subprocess.CalledProcessError, OSError):
        return None
    return [line for line in out.splitlines() if line]


def workspace():
    """(crate directory -> name, name -> workspace dependencies)."""
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    root = Path(meta["workspace_root"])
    names = {p["name"] for p in meta["packages"]}
    dirs = {}
    deps = {}
    for p in meta["packages"]:
        rel = Path(p["manifest_path"]).parent.relative_to(root).as_posix()
        dirs[rel] = p["name"]
        deps[p["name"]] = {d["name"] for d in p["dependencies"] if d["name"] in names}
    return dirs, deps


def closure(name, deps):
    """The crate and every workspace crate it depends on, directly or not."""
    seen = {name}
    stack = [name]
    while stack:
        for dep in deps.get(stack.pop(), ()):
            if dep not in seen:
                seen.add(dep)
                stack.append(dep)
    return seen


def crate_of(path, dirs):
    best = None
    for d in dirs:
        if d and (path == d or path.startswith(d + "/")):
            if best is None or len(d) > len(best):
                best = d
    return dirs[best] if best else None


def select(event, files, labels, dirs, deps):
    every = {job: True for job in JOBS}
    if event != "pull_request" or files is None:
        return every
    result = {job: False for job in JOBS}
    code = [f for f in files if not DOCS.search(f)]
    if any(SHARED.search(f) for f in code):
        return every
    crates = {c for c in (crate_of(f, dirs) for f in code) if c}
    result["rust"] = any(not NOT_RUST.search(f) for f in code)
    result["qt3"] = bool(crates & closure("urdr-qt3-runner", deps))
    result["typescript"] = bool(crates & TYPESCRIPT_CRATES) or any(
        TYPESCRIPT_PATHS.search(f) for f in files
    )
    result["deny"] = any(DENY.search(f) for f in code)
    if "ci: everything" in labels:
        return every
    for job in ("qt3", "typescript", "deny"):
        if f"ci: {job}" in labels:
            result[job] = True
    return result


def main():
    event, base, head = sys.argv[1:4]
    labels = set(json.loads(os.environ.get("LABELS") or "[]"))
    files = changed_files(base, head)
    if files is None:
        print(f"Could not diff {base}..{head}; running everything", file=sys.stderr)
    dirs, deps = workspace()
    for job, run in select(event, files, labels, dirs, deps).items():
        print(f"{job}={'true' if run else 'false'}")


if __name__ == "__main__":
    main()
