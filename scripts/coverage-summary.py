#!/usr/bin/env python3
"""Sums up nightly test coverage (decision `coverage-tracking`).

Usage:

  coverage-summary.py <llvm-cov.json> [<lcov.info>] <out.json>

<llvm-cov.json> is `cargo llvm-cov --json --summary-only` output for the
workspace. <lcov.info> is the TypeScript client's coverage from Node's
`lcov` test reporter; its generated protobuf code is left out. Writes
<out.json>:

  {"rust": {"lines": N, "covered": N},
   "crates": {"urdr-xdm": {"lines": N, "covered": N}, ...},
   "typescript-client": {"lines": N, "covered": N}}

and, when $GITHUB_STEP_SUMMARY is set, a table per crate with the least
covered first. `scripts/chartbook.sh coverage <out.json>` charts it.
Only standard library modules, so it runs on a bare runner.
"""

from __future__ import annotations

import json
import os
import sys
from collections import defaultdict
from pathlib import Path


def rust(path: Path) -> tuple[dict[str, int], dict[str, dict[str, int]]]:
    data = json.loads(path.read_text(encoding="utf-8"))["data"][0]
    crates: dict[str, dict[str, int]] = defaultdict(lambda: {"lines": 0, "covered": 0})
    for f in data["files"]:
        name = f["filename"].replace("\\", "/")
        if "/crates/" not in name:
            continue
        crate = name.split("/crates/", 1)[1].split("/", 1)[0]
        lines = f["summary"]["lines"]
        crates[crate]["lines"] += lines["count"]
        crates[crate]["covered"] += lines["covered"]
    totals = data["totals"]["lines"]
    return {"lines": totals["count"], "covered": totals["covered"]}, dict(sorted(crates.items()))


def lcov(path: Path) -> dict[str, int]:
    total = {"lines": 0, "covered": 0}
    source = ""
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("SF:"):
            source = line[3:].replace("\\", "/")
        elif "/src/" in source and "/gen/" not in source:
            if line.startswith("LF:"):
                total["lines"] += int(line[3:])
            elif line.startswith("LH:"):
                total["covered"] += int(line[3:])
    return total


def pct(c: dict[str, int]) -> float:
    return round(100 * c["covered"] / c["lines"], 1) if c["lines"] else 0.0


def main(argv: list[str]) -> int:
    if len(argv) not in (2, 3):
        print(__doc__, file=sys.stderr)
        return 2
    total, crates = rust(Path(argv[0]))
    out: dict[str, object] = {"rust": total, "crates": crates}
    if len(argv) == 3:
        out["typescript-client"] = lcov(Path(argv[1]))
    Path(argv[-1]).write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8")

    rows = [
        "### Test coverage",
        "",
        f"Rust workspace: **{pct(total)}%** of {total['lines']} lines.",
    ]
    if "typescript-client" in out:
        ts = out["typescript-client"]
        rows.append(f"TypeScript client: **{pct(ts)}%** of {ts['lines']} lines.")  # type: ignore[arg-type]
    rows += ["", "| Crate | Lines | Not run | Coverage |", "|---|---|---|---|"]
    for name, c in sorted(crates.items(), key=lambda kv: pct(kv[1])):
        rows.append(f"| `{name}` | {c['lines']} | {c['lines'] - c['covered']} | {pct(c)}% |")
    text = "\n".join(rows)
    print(text)
    target = os.environ.get("GITHUB_STEP_SUMMARY")
    if target:
        with open(target, "a", encoding="utf-8") as f:
            f.write(text + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
