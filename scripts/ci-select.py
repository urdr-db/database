#!/usr/bin/env python3
"""Decides which ci.yml jobs a change needs (decision `ci-labels`).

Prints `key=true|false` lines for GitHub Actions outputs:

  rust        something besides documentation, the TypeScript client, Urðr
              Studio and the Docker files changed: the Rust build, lint,
              test, MSRV and cross-check jobs
  qt3         a crate the QT3 runner uses changed: the QT3 report
  xslt30      a crate the XSLT 3.0 runner uses changed: the XSLT 3.0
              report (the runner is a binary of the same crate, so for
              now this follows qt3)
  typescript  the TypeScript client, Studio, the user guide Studio shows, the
              protocol spec, the server or a crate it depends on changed:
              the client's unit and live tests and the slice 1 scenarios
  studio      build Urðr Studio and run its browser (end-to-end) tests
              inside the TypeScript job: on a push to main only when
              something Studio is built from or talks to changed
              (STUDIO_PATHS, STUDIO_CRATES); on a pull request only with
              the `ci: typescript` or `ci: everything` label, never for an
              ordinary push (decision `studio-e2e-scope`)
  deny        a Cargo manifest, Cargo.lock or deny.toml changed: cargo deny
  test        the test job has crates left to test (see "Skipping what
              already passed" below)
  test_args   `-p <crate>` arguments for cargo nextest, or `--workspace`
  doc_args    the same for `cargo test --doc`, library crates only
  units       JSON: every unit's input hash, for the record step

Usage: scripts/ci-select.py <event> <base> <head> [ledger file ...]
       scripts/ci-select.py passed <test_args> <parts> <junit.xml ...> > passed.json
       scripts/ci-select.py record <units.json> <results.json> <ledger
                            file ...> > new-ledger

Skipping what already passed (decision `ci-skip-passed`). A "unit" is one
thing CI checks: the tests of one crate (`test:<crate>`), the QT3 report,
the XSLT 3.0 report, the TypeScript client tests and Studio's browser tests.
Each unit's input hash covers every file it can read: its crates and the
workspace crates they depend on (normal, dev and build dependencies), plus
the files outside `crates/` that any build or test reads (GLOBAL). The
ledger files hold `unit hash` lines of units that passed, saved by earlier
runs of this pull request and of `main`. On a pull request a unit whose hash
is in a ledger is skipped: the same inputs already passed. Pushes to `main`
and the `ci: everything` label skip nothing.

<event> is the GitHub event name. Pushes (to main) and any change to shared
build files run everything. Labels on the pull request, as a JSON list in
the LABELS environment variable, force a job on: `ci: qt3`, `ci: xslt30`,
`ci: typescript` (which also runs the Studio browser tests), `ci: deny`, or
`ci: everything` for all of them, the Rust
jobs included.

A file that no rule below names counts as Rust, so a new kind of file runs
the Rust jobs until a rule says otherwise.

Crate dependencies come from `cargo metadata`, so a new crate or dependency
needs no change here. Only standard library modules, so it runs on a bare
runner.
"""

import hashlib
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
# Files no Rust build or test of the workspace reads: the TypeScript client,
# Studio, the desktop app (its own Cargo workspace, checked by desktop.yml),
# the slice 1 scenarios (Node scripts) and the Docker files.
NOT_RUST = re.compile(
    r"^(clients/typescript/|clients/studio/|clients/desktop/|tests/slice1/|Dockerfile(\.studio)?$|\.dockerignore$|docker-compose\.yml$)"
)
# Files every build reads: a change to one of them runs every job.
SHARED = re.compile(
    r"^(Cargo\.toml|Cargo\.lock|rust-toolchain(\.toml)?|\.cargo/|\.config/|\.github/|scripts/)"
)
# The desktop app's manifests are checked by desktop.yml.
DENY = re.compile(r"^(?!clients/desktop/)(.*/)?Cargo\.(toml|lock)$|^deny\.toml$")
# Studio builds the user guide (docs/guide) into its Guides page, so a guide
# change runs the TypeScript job even though it is Markdown.
TYPESCRIPT_PATHS = re.compile(r"^(clients/typescript/|clients/studio/|spec/protocol/|tests/slice1/|docs/guide/)")

# What Studio is built from, and the CI files that run its tests.
STUDIO_PATHS = re.compile(
    r"^(clients/typescript/|clients/studio/|spec/protocol/|docs/guide/"
    r"|\.github/actions/typescript/|\.github/workflows/studio-e2e\.yml$)"
)
# The crates Studio talks to directly: the protocol and the servers that
# speak it, and the validator Studio embeds. A change only inside the engine,
# the XQuery or XSLT processors or storage does not run the browser tests;
# releases always do.
STUDIO_CRATES = {"urdr-http-api", "urdr-protocol", "urdr-server", "urdr-validate-wasm"}

JOBS = ("rust", "qt3", "xslt30", "typescript", "studio", "deny")

# Files outside the crates that every unit's hash covers: what the build and
# the CI test steps read. Cargo.lock and the root Cargo.toml are not here;
# each unit covers the locked versions of the external crates it builds
# (lock_hashes) and the root manifest without its member list
# (root_manifest), so adding a crate or a dependency elsewhere changes
# nothing for the others. Everything else outside crates/ (documentation,
# other scripts and workflows, the clients, the Docker files) is read by no
# Rust build or test.
GLOBAL = re.compile(
    r"^(rust-toolchain(\.toml)?$|\.cargo/|\.config/|testdata/|spec/"
    r"|\.github/workflows/ci\.yml$|\.github/actions/"
    r"|scripts/fetch-[^/]*$|scripts/conformance-[^/]*$"
    r"|docs/http-api\.openapi\.json$)"
    # Inside crates/: the commits of the fetched test suites, which tests of
    # several crates read from testdata/ without depending on the crate that
    # pins them.
    r"|^crates/[^/]+/[^/]*-commit\.txt$"
)
# Files outside a crate that its own tests read.
CRATE_EXTRA = {
    # Checks its function catalog against the TypeScript client's list.
    "urdr-xq-functions": re.compile(r"^clients/typescript/src/functions\.ts$"),
}
# What the TypeScript job reads besides the server and its crates.
TYPESCRIPT_INPUTS = re.compile(r"^(clients/typescript/|clients/studio/|spec/protocol/|tests/slice1/|docs/guide/)")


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
    """(crate directory -> name, name -> workspace dependencies (normal and
    build), name -> workspace dev-dependencies, library crates)."""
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
    dev = {}
    libs = set()
    for p in meta["packages"]:
        rel = Path(p["manifest_path"]).parent.relative_to(root).as_posix()
        dirs[rel] = p["name"]
        deps[p["name"]] = {d["name"] for d in p["dependencies"] if d["name"] in names and d["kind"] != "dev"}
        dev[p["name"]] = {d["name"] for d in p["dependencies"] if d["name"] in names and d["kind"] == "dev"}
        if any(k in ("lib", "proc-macro") for t in p["targets"] for k in t["kind"]):
            libs.add(p["name"])
    return dirs, deps, dev, libs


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


def tracked_blobs():
    """(path, blob id) of every file in the checked-out tree."""
    out = subprocess.run(
        ["git", "ls-files", "-s"], check=True, capture_output=True, text=True
    ).stdout
    blobs = []
    for line in out.splitlines():
        meta, path = line.split("\t", 1)
        blobs.append((path, meta.split()[1]))
    return blobs


def digest(lines):
    h = hashlib.sha256()
    for line in sorted(lines):
        h.update(line.encode())
        h.update(b"\n")
    return h.hexdigest()[:20]


def test_closure(name, deps, dev):
    """What a crate's tests compile: the crate, its dev-dependencies, and
    their normal and build dependencies (a dependency's own dev-dependencies
    are not built)."""
    seen = set()
    for root in {name} | dev.get(name, set()):
        seen |= closure(root, deps)
    return seen


def root_manifest():
    """The root Cargo.toml without the workspace member list."""
    import tomllib

    try:
        data = tomllib.loads(Path("Cargo.toml").read_text())
    except (OSError, ValueError):
        return "unreadable"
    data.get("workspace", {}).pop("members", None)
    return json.dumps(data, sort_keys=True)


def lock_hashes(names):
    """crate name -> hash of the external packages Cargo.lock resolves for
    it, directly or not (all dependency kinds)."""
    import tomllib

    try:
        packages = tomllib.loads(Path("Cargo.lock").read_text()).get("package", [])
    except (OSError, ValueError):
        return {name: "no-lock" for name in names}
    by_name = {}
    for p in packages:
        by_name.setdefault(p["name"], []).append(p)

    def resolve(spec):
        # "name", "name version" or "name version (source)".
        parts = spec.split()
        found = by_name.get(parts[0], [])
        if len(parts) > 1:
            found = [p for p in found if p["version"] == parts[1]] or found
        return found

    result = {}
    for name in names:
        seen = {}
        stack = [p for p in by_name.get(name, []) if "source" not in p]
        while stack:
            p = stack.pop()
            for spec in p.get("dependencies", []):
                for dep in resolve(spec):
                    key = (dep["name"], dep["version"], dep.get("source", ""))
                    if key not in seen:
                        seen[key] = dep.get("checksum", "")
                        stack.append(dep)
        result[name] = digest(f"{n} {v} {s} {c}" for (n, v, s), c in seen.items() if s)
    return result


def unit_hashes(blobs, dirs, deps, dev):
    """unit name -> hash of every file the unit can read."""
    per_crate = {name: [] for name in dirs.values()}
    global_lines = [f"Cargo.toml {root_manifest()}"]
    typescript_lines = []
    for path, blob in blobs:
        line = f"{path} {blob}"
        crate = crate_of(path, dirs)
        if crate:
            per_crate[crate].append(line)
        for name, extra in CRATE_EXTRA.items():
            if extra.search(path):
                per_crate[name].append(line)
        if GLOBAL.search(path):
            global_lines.append(line)
        if TYPESCRIPT_INPUTS.search(path):
            typescript_lines.append(line)
    locked = lock_hashes(per_crate)
    crate_hash = {name: digest(lines + [f"lock {locked[name]}"]) for name, lines in per_crate.items()}
    global_hash = digest(global_lines)

    def of(crates, *extra):
        return digest([global_hash, *extra, *(f"{c} {crate_hash[c]}" for c in crates)])

    units = {f"test:{name}": of(test_closure(name, deps, dev)) for name in crate_hash}
    units["qt3"] = of(closure("urdr-qt3-runner", deps), "qt3")
    units["xslt30"] = of(closure("urdr-qt3-runner", deps), "xslt30")
    server = closure("urdr-server", deps)
    units["typescript"] = of(server, "typescript", digest(typescript_lines))
    units["studio"] = of(server, "studio", digest(typescript_lines))
    return units


def read_ledgers(paths):
    """Set of (unit, hash) pairs that passed, from ledger files."""
    passed = set()
    for path in paths:
        try:
            text = Path(path).read_text()
        except OSError:
            continue
        for line in text.splitlines():
            parts = line.split()
            if len(parts) == 2:
                passed.add((parts[0], parts[1]))
    return passed


def skip_passed(result, units, passed, dirs, libs):
    """Drops from `result` what already passed with the same inputs; adds
    the test job's outputs."""
    done = {unit for unit, h in units.items() if (unit, h) in passed}
    for job in ("qt3", "xslt30"):
        if job in done:
            result[job] = False
    if "typescript" in done and (not result["studio"] or "studio" in done):
        result["typescript"] = False
        result["studio"] = False
    crates = sorted(n for n in dirs.values() if f"test:{n}" not in done)
    result["test"] = result["rust"] and bool(crates)
    result["test_args"] = " ".join(f"-p {c}" for c in crates)
    result["doc_args"] = " ".join(f"-p {c}" for c in crates if c in libs)
    return result


def studio_changed(files, dirs):
    """Whether something Studio is built from or talks to changed."""
    if files is None:
        return True
    return any(STUDIO_PATHS.search(f) or crate_of(f, dirs) in STUDIO_CRATES for f in files)


def select(event, files, labels, dirs, deps):
    # Studio's browser tests take about 10 minutes and run inside the
    # TypeScript job (decision `studio-e2e-scope`): on main only after a
    # change Studio can see, on pull requests only when a label asks.
    if event != "pull_request":
        result = {job: True for job in JOBS}
        result["studio"] = studio_changed(files, dirs)
        return result
    result = select_pull_request(files, labels, dirs, deps)
    asked = "ci: typescript" in labels or "ci: everything" in labels
    result["studio"] = asked and result["typescript"]
    return result


def select_pull_request(files, labels, dirs, deps):
    every = {job: True for job in JOBS}
    if files is None:
        return every
    result = {job: False for job in JOBS}
    code = [f for f in files if not DOCS.search(f)]
    if any(SHARED.search(f) for f in code):
        return every
    crates = {c for c in (crate_of(f, dirs) for f in code) if c}
    result["rust"] = any(not NOT_RUST.search(f) for f in code)
    result["qt3"] = bool(crates & closure("urdr-qt3-runner", deps))
    result["xslt30"] = result["qt3"]
    result["typescript"] = bool(crates & closure("urdr-server", deps)) or any(
        TYPESCRIPT_PATHS.search(f) for f in files
    )
    result["deny"] = any(DENY.search(f) for f in code)
    if "ci: everything" in labels:
        return every
    for job in ("qt3", "xslt30", "typescript", "deny"):
        if f"ci: {job}" in labels:
            result[job] = True
    return result


def record(units, results, passed):
    """Ledger lines for the units that pass with this run's inputs: those an
    earlier run already recorded, and those this run passed.

    `results` maps "test" to the crates whose tests passed, and "qt3",
    "xslt30", "typescript", "studio" to true when that job ran and passed.
    """
    tested = set(results.get("test", []))
    lines = []
    for unit, h in sorted(units.items()):
        if (unit, h) in passed:
            ok = True
        elif unit.startswith("test:"):
            ok = unit[len("test:"):] in tested
        else:
            ok = bool(results.get(unit))
        if ok:
            lines.append(f"{unit} {h}")
    return lines


def junit_passed(test_args, parts, junits):
    """The crates in `test_args` (`-p a -p b`) none of whose tests failed in
    nextest's JUnit reports, one per test job (`parts` of them; decision
    `ci-test-parts`). A missing or unreadable report (that job's build
    download failed, it timed out or was cancelled) means none passed: its
    share of the tests did not run to the end."""
    import xml.etree.ElementTree as ET

    crates = test_args.split()[1::2]
    if len(junits) != parts:
        return []
    failed = set()
    for junit in junits:
        try:
            root = ET.parse(junit).getroot()
        except (OSError, ET.ParseError):
            return []
        for suite in root.iter("testsuite"):
            # nextest names each suite after its test binary: `crate`,
            # `crate::test-file` or `crate::bin/name`.
            crate = suite.get("name", "").split("::")[0]
            if int(suite.get("failures", "0")) or int(suite.get("errors", "0")):
                failed.add(crate)
    return [c for c in crates if c not in failed]


def main():
    if sys.argv[1] == "passed":
        print(json.dumps(junit_passed(sys.argv[2], int(sys.argv[3]), sys.argv[4:])))
        return
    if sys.argv[1] == "record":
        units = json.loads(Path(sys.argv[2]).read_text())
        results = json.loads(Path(sys.argv[3]).read_text())
        for line in record(units, results, read_ledgers(sys.argv[4:])):
            print(line)
        return
    event, base, head = sys.argv[1:4]
    labels = set(json.loads(os.environ.get("LABELS") or "[]"))
    files = changed_files(base, head)
    if files is None:
        print(f"Could not diff {base}..{head}; running everything", file=sys.stderr)
    dirs, deps, dev, libs = workspace()
    # Dev-dependencies count for the job selection as before: a change to a
    # crate's dev-dependency can break its tests.
    every_dep = {n: deps[n] | dev[n] for n in deps}
    result = select(event, files, labels, dirs, every_dep)
    units = unit_hashes(tracked_blobs(), dirs, deps, dev)
    # Pushes to main and `ci: everything` run every unit, so main's ledger
    # is always a full, fresh record.
    passed = set()
    if event == "pull_request" and "ci: everything" not in labels:
        passed = read_ledgers(sys.argv[4:])
    # A `ci: <job>` label forces that job even when it already passed.
    for job in ("qt3", "xslt30", "typescript"):
        if f"ci: {job}" in labels:
            passed = {(u, h) for u, h in passed if u != job and not (job == "typescript" and u == "studio")}
    result = skip_passed(result, units, passed, dirs, libs)
    for job, value in result.items():
        if isinstance(value, bool):
            value = "true" if value else "false"
        print(f"{job}={value}")
    print(f"units={json.dumps(units, separators=(',', ':'))}")


if __name__ == "__main__":
    main()
