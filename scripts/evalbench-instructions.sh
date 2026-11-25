#!/usr/bin/env bash
# Counts the CPU instructions the query evaluator runs per item, for each
# case of urdr-evalbench (docs/testing/benchmarks.md).
#
#   scripts/evalbench-instructions.sh [work-dir] [case ...]
#
# Unlike a time, the count is the same on every run, so a change of a few
# percent to the evaluator can be seen. Each case runs once under
# valgrind's callgrind, which counts only inside the measured part
# (`evalbench_measured`), about 50 times slower than a plain run. It is
# run by hand, before and after a change; nothing runs it automatically.
#
# SCALE (0.2 by default) is urdr-evalbench's --scale: the count per item
# does not depend on it, and a small one keeps the run short. Needs
# valgrind. Prints a Markdown table.
set -euo pipefail

work=${1:-target/evalbench}
shift || true
scale=${SCALE:-0.2}

command -v valgrind >/dev/null || {
    echo "evalbench-instructions: valgrind is not installed" >&2
    exit 1
}
cargo build --release -p urdr-bench --bin urdr-evalbench >&2
bin=${CARGO_TARGET_DIR:-target}/release/urdr-evalbench

if [ $# -eq 0 ]; then
    set -- $("$bin" --list)
fi
# Generates the document outside valgrind, where it takes a moment.
"$bin" "$work" --scale "$scale" --case walk --once >/dev/null

echo "| Case | Items | Instructions per item |"
echo "| --- | ---: | ---: |"
log=$(mktemp)
trap 'rm -f "$log"' EXIT
for case in "$@"; do
    line=$(valgrind --tool=callgrind --callgrind-out-file=/dev/null \
        --toggle-collect='*evalbench_measured*' \
        "$bin" "$work" --scale "$scale" --case "$case" --once 2>"$log") || {
        cat "$log" >&2
        exit 1
    }
    items=${line##* }
    collected=$(sed -n 's/^==[0-9]*== Collected : \([0-9]*\).*/\1/p' "$log")
    if [ -z "$collected" ] || [ -z "$items" ]; then
        cat "$log" >&2
        echo "evalbench-instructions: no count for $case" >&2
        exit 1
    fi
    echo "| \`$case\` | $items | $((collected / items)) |"
done
