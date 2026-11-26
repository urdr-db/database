#!/usr/bin/env bash
# Counts the CPU instructions the query evaluator runs per item, for each
# case of urdr-evalbench (docs/testing/benchmarks.md).
#
#   scripts/evalbench-instructions.sh [work-dir] [case ...]
#
# Unlike a time, the count is the same on every run, so a change of a few
# percent to the evaluator can be seen. Each case runs twice under
# valgrind's callgrind: once with only the warm-up run (--untimed 0) and
# once with one more run (--untimed 1). The difference is the measured
# run. Nothing here depends on the profiler finding a function by name:
# valgrind cannot read the symbols of some builds of the program, and
# then counts nothing inside a named function. It is about 50 times
# slower than a plain run. It is run by hand, before and after a change;
# nothing runs it automatically.
#
# SCALE (0.2 by default) is urdr-evalbench's --scale: the count per item
# does not depend on it, and a small one keeps the run short. OLD=1 runs
# the query cases with --old, the way function bodies ran before they
# were prepared. Needs valgrind. Prints a Markdown table.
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
"$bin" "$work" --scale "$scale" --case walk --untimed 0 >/dev/null

log=$(mktemp)
trap 'rm -f "$log"' EXIT

# Prints "<items> <instructions>" for one case run with --untimed $2.
count() {
    local line collected
    line=$(valgrind --tool=callgrind --callgrind-out-file=/dev/null \
        "$bin" "$work" --scale "$scale" --case "$1" --untimed "$2" ${OLD:+--old} 2>"$log") || {
        cat "$log" >&2
        exit 1
    }
    collected=$(sed -n 's/^==[0-9]*== Collected : \([0-9]*\).*/\1/p' "$log")
    if [ -z "$collected" ] || [ -z "${line##* }" ]; then
        cat "$log" >&2
        echo "evalbench-instructions: no count for $1" >&2
        exit 1
    fi
    echo "${line##* } $collected"
}

echo "| Case | Items | Instructions per item |"
echo "| --- | ---: | ---: |"
for case in "$@"; do
    first=$(count "$case" 0)
    second=$(count "$case" 1)
    read -r items warm <<<"$first"
    read -r items both <<<"$second"
    if [ "$both" -le "$warm" ]; then
        echo "evalbench-instructions: no count for $case ($warm, then $both)" >&2
        exit 1
    fi
    echo "| \`$case\` | $items | $(((both - warm) / items)) |"
done
