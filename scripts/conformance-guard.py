#!/usr/bin/env python3
"""Fails a pull request that breaks conformance tests passing on main.

The QT3 and XSLT 3.0 reports only measure a pass rate. This guard turns
them into a check (decision `conformance-guard`): every run on `main`
records which test cases passed, and a pull request fails if any of those
cases no longer passes. The list lives in a CI artifact of the latest
`main` run, never in the repository, so it needs no commits and causes no
merge conflicts. The W3C catalogs are never edited.

Usage:

  conformance-guard.py record <report> [<holdout>] <out>
      Writes the passing cases of <report> (a directory of runner reports,
      searched recursively) to the file <out>. With <holdout>, adds the
      holdout's pass count per spec; its cases are never named.

  conformance-guard.py compare <baseline> <report> [<holdout>]
      Compares the reports with a file written by `record`. Exits 1 when a
      case that passed in the baseline now fails or errors. Cases the run
      skipped because its time budget ran out, and a lower holdout count,
      only warn. When the suite commit differs from the baseline's, the
      test names may differ too, so it warns and exits 0.

Writes a Markdown summary to $GITHUB_STEP_SUMMARY when that is set, and
`::error::` / `::warning::` lines for GitHub annotations. Only standard
library modules, so it runs on a bare runner.
"""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

BUDGET_REASON = "the time budget of the run was spent"
# How many broken cases the summary names before it stops listing.
LIST_LIMIT = 200


class Run:
    """Outcomes of one run, read from its report directory."""

    def __init__(self) -> None:
        self.commits: set[str] = set()
        self.passing: set[str] = set()
        self.unrun: set[str] = set()
        self.reasons: dict[str, str] = {}


def case_id(report: Path, path: Path, test_set: str, name: str) -> str:
    """`<subdirectory>/<test set>/<case>`, e.g. `XQ31/fn-abs/fn-abs-1`."""
    sub = path.parent.relative_to(report).as_posix()
    prefix = "" if sub == "." else sub + "/"
    return f"{prefix}{test_set}/{name}"


def read_run(report: Path) -> Run:
    run = Run()
    files = sorted(p for p in report.rglob("*.json") if p.name != "index.json")
    if not files:
        sys.exit(f"conformance-guard: no test set reports under {report}")
    for path in files:
        data = json.loads(path.read_text(encoding="utf-8"))
        run.commits.add(data["run"]["qt3_commit"])
        cases = data.get("cases")
        if cases is None:
            sys.exit(f"conformance-guard: {path} has counts only; pass a full report")
        for case in cases:
            cid = case_id(report, path, data["test_set"], case["name"])
            outcome = case["outcome"]
            if outcome == "pass":
                run.passing.add(cid)
            else:
                reason = case.get("reason", "")
                run.reasons[cid] = f"{outcome}: {reason}" if reason else outcome
                if reason == BUDGET_REASON:
                    run.unrun.add(cid)
    return run


def holdout_passes(holdout: Path | None) -> dict[str, int]:
    """Pass count per spec (subdirectory) of a counts-only holdout report."""
    counts: dict[str, int] = {}
    if holdout is None or not holdout.is_dir():
        return counts
    for index in sorted(holdout.rglob("index.json")):
        data = json.loads(index.read_text(encoding="utf-8"))
        key = index.parent.relative_to(holdout).as_posix()
        counts[key] = data["totals"]["pass"]
    return counts


def record(report: Path, holdout: Path | None, out: Path) -> None:
    run = read_run(report)
    lines = [f"# commit {c}" for c in sorted(run.commits)]
    lines += [f"# holdout {k} {v}" for k, v in sorted(holdout_passes(holdout).items())]
    lines += sorted(run.passing)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"Recorded {len(run.passing)} passing cases in {out}")


def read_baseline(path: Path) -> tuple[set[str], dict[str, int], set[str]]:
    commits: set[str] = set()
    holdout: dict[str, int] = {}
    passing: set[str] = set()
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("# commit "):
            commits.add(line.removeprefix("# commit "))
        elif line.startswith("# holdout "):
            key, value = line.removeprefix("# holdout ").rsplit(" ", 1)
            holdout[key] = int(value)
        elif line and not line.startswith("#"):
            passing.add(line)
    return commits, holdout, passing


def summary(text: str) -> None:
    target = os.environ.get("GITHUB_STEP_SUMMARY")
    if target:
        with open(target, "a", encoding="utf-8") as f:
            f.write(text + "\n")


def compare(baseline: Path, report: Path, holdout: Path | None) -> int:
    base_commits, base_holdout, base_passing = read_baseline(baseline)
    run = read_run(report)
    title = "### Conformance guard"
    if base_commits != run.commits:
        msg = (
            "The test suite commit differs from the baseline's "
            f"({', '.join(sorted(base_commits))} → {', '.join(sorted(run.commits))}); "
            "test names may have changed, so nothing was compared."
        )
        print(f"::warning::{msg}")
        summary(f"{title}\n\n{msg}\n")
        return 0

    # Cases the baseline passed that this run did not. A case missing from
    # this run altogether (for example a visible-set baseline against a
    # different selection) counts only if the run reported on it.
    reported = run.passing | set(run.reasons)
    lost = sorted(c for c in base_passing - run.passing if c in reported)
    unrun = [c for c in lost if c in run.unrun]
    broken = [c for c in lost if c not in run.unrun]
    gained = len(run.passing - base_passing)

    lines = [
        title,
        "",
        f"Baseline: {len(base_passing)} passing cases from the latest `main` run. "
        f"This run: {len(run.passing)} passing, {gained} newly passing.",
        "",
    ]
    status = 0
    if broken:
        status = 1
        print(f"::error::{len(broken)} conformance test case(s) that pass on main now fail")
        lines.append(f"**{len(broken)} case(s) that pass on `main` now fail:**")
        lines.append("")
        lines.append("| Case | Now |")
        lines.append("|---|---|")
        for cid in broken[:LIST_LIMIT]:
            reason = run.reasons.get(cid, "").replace("|", "\\|").replace("\n", " ")
            lines.append(f"| `{cid}` | {reason[:200]} |")
        if len(broken) > LIST_LIMIT:
            lines.append(f"| … and {len(broken) - LIST_LIMIT} more | |")
        lines.append("")
        for cid in broken:
            print(f"  {cid}: {run.reasons.get(cid, '')}")
    else:
        lines.append("No case that passes on `main` fails here.")
        lines.append("")
    if unrun:
        msg = (
            f"{len(unrun)} case(s) that pass on main did not run because the time "
            "budget ran out; the run may have become slower."
        )
        print(f"::warning::{msg}")
        lines.append(msg)
        lines.append("")

    now_holdout = holdout_passes(holdout)
    for key, before in sorted(base_holdout.items()):
        after = now_holdout.get(key)
        if after is not None and after < before:
            msg = f"Holdout {key or 'set'}: {after} passing, {before - after} fewer than on main."
            print(f"::warning::{msg}")
            lines.append(msg)
    summary("\n".join(lines))
    return status


def main(argv: list[str]) -> int:
    if len(argv) >= 2 and argv[0] == "record" and len(argv) in (3, 4):
        holdout = Path(argv[2]) if len(argv) == 4 else None
        record(Path(argv[1]), holdout, Path(argv[-1]))
        return 0
    if len(argv) >= 2 and argv[0] == "compare" and len(argv) in (3, 4):
        holdout = Path(argv[3]) if len(argv) == 4 else None
        return compare(Path(argv[1]), Path(argv[2]), holdout)
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
