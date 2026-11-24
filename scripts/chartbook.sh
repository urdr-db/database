#!/usr/bin/env bash
# Sends CI results to a chart notebook's live data API, so benchmark and
# QT3 trends show up as live charts. The bench-results branch and the CI
# artifacts stay the record; the charts are only a view.
#
#   scripts/chartbook.sh bench <results.json>       # from urdr-bench-collect
#   scripts/chartbook.sh dictionary <dictionary.json>  # from urdr-dictbench --out
#   scripts/chartbook.sh qt3 <report-dir> [<holdout-dir>]
#   scripts/chartbook.sh qt3-reference <report-dir>...  # from urdr-compare-qt3
#   scripts/chartbook.sh compare <compare.json>        # from urdr-compare --out
#   scripts/chartbook.sh xsd <report-dir>              # URDR_XSDTESTS_REPORT of the xsdtests harness
#   scripts/chartbook.sh coverage <coverage.json>      # from scripts/coverage-summary.py
#
# Environment:
#   CHARTBOOK_URL    base address, ending before /{identifier}
#   CHARTBOOK_TOKEN  the notebook's token (lvd_...). Without it nothing is sent.
#   CHARTBOOK_X      x value for every point (default: commit time, UTC)
#
# This script never fails: a missing token, a network error or a refused
# request prints a warning and exits 0, so a chart problem never breaks CI.
set -uo pipefail

warn() { echo "::warning::chartbook: $*"; }

if ! command -v jq >/dev/null || ! command -v curl >/dev/null; then
  warn "jq or curl missing; not sending"
  exit 0
fi
if [ -z "${CHARTBOOK_TOKEN:-}" ] || [ -z "${CHARTBOOK_URL:-}" ]; then
  echo "chartbook: CHARTBOOK_TOKEN or CHARTBOOK_URL not set; not sending"
  exit 0
fi

x="${CHARTBOOK_X:-$(TZ=UTC git log -1 --date=iso-strict-local --format=%cd 2>/dev/null)}"
if [ -z "$x" ]; then
  x="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
fi
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# send <identifier> <body-file>: POST with up to 4 attempts. 429, 503,
# other 5xx and network errors are retried, honouring Retry-After (capped
# at 60 s); anything else is reported and skipped. After a send that never
# reached the service, the remaining sends are skipped.
unreachable=0
send() {
  local id="$1" body="$2" attempt code wait
  if [ "$unreachable" = 1 ]; then
    return 0
  fi
  for attempt in 1 2 3 4; do
    code="$(curl -sS -o "$tmp/response" -D "$tmp/headers" -w '%{http_code}' \
      --max-time 30 -X POST \
      -H "Authorization: Bearer $CHARTBOOK_TOKEN" \
      -H "Content-Type: application/json" \
      --data-binary "@$body" "$CHARTBOOK_URL/$id")" || code=000
    case "$code" in
      2??)
        echo "chartbook: sent $id (HTTP $code)"
        return 0
        ;;
      000 | 429 | 5??)
        wait="$(grep -i '^retry-after:' "$tmp/headers" 2>/dev/null | head -1 | tr -dc '0-9')"
        wait="${wait:-$((attempt * 5))}"
        [ "$wait" -gt 60 ] && wait=60
        [ "$attempt" -lt 4 ] && sleep "$wait"
        ;;
      *)
        warn "$id refused with HTTP $code: $(head -c 300 "$tmp/response" 2>/dev/null)"
        return 0
        ;;
    esac
  done
  warn "$id not sent after 4 attempts (last HTTP $code)"
  if [ "$code" = 000 ]; then
    # The service cannot be reached; don't spend minutes on the rest.
    unreachable=1
  fi
}

bench() {
  local results="$1"
  if ! jq -e '.results | length > 0' "$results" >/dev/null 2>&1; then
    warn "no benchmark results in $results"
    return 0
  fi
  # One run per benchmark id (for example parse/quick-xml/0.01), labelled
  # "quick-xml, XMark 0.01". Throughput is MB/s (10^6 bytes) over the mean.
  jq --arg x "$x" -c '
    def r3: . * 1000 | round / 1000;
    .results[]
    | select(.id | startswith("parse/"))
    | (.id | split("/")) as $p
    | {
        run: (.id | ltrimstr("parse/")),
        meta: { label: "\($p[1]), XMark \($p[2])" },
        mean_ms: (.mean_ns / 1e6 | r3),
        sd_ms: (.std_dev_ns / 1e6 | r3),
        mbps: (if .throughput.Bytes then .throughput.Bytes / (.mean_ns / 1e9) / 1e6 | r3 else null end)
      }' "$results" > "$tmp/rows" || { warn "cannot read $results"; return 0; }
  while IFS= read -r row; do
    jq -n --argjson r "$row" --arg x "$x" '{
      run: $r.run, meta: $r.meta,
      points: [{ x: $x, values: { "MB/s": $r.mbps } }],
      chart: { title: "XML parse throughput (higher is better)", yLabel: "MB/s" }
    }' > "$tmp/body"
    if jq -e '.points[0].values["MB/s"] != null' "$tmp/body" >/dev/null; then
      send parse-throughput "$tmp/body"
    fi
    jq -n --argjson r "$row" --arg x "$x" '{
      run: $r.run, meta: $r.meta,
      points: [{ x: $x, values: { ms: {
        value: $r.mean_ms,
        lo: ([$r.mean_ms - $r.sd_ms, 0] | max | . * 1000 | round / 1000),
        hi: ($r.mean_ms + $r.sd_ms | . * 1000 | round / 1000)
      } } }],
      chart: { title: "XML parse time (mean, ± 1 standard deviation)", yLabel: "ms" }
    }' > "$tmp/body"
    send parse-time "$tmp/body"
  done < "$tmp/rows"
}

# chart <identifier> <title> <y-label> <run> <label> <value-name> <value>:
# one point on one line of one chart. Skipped when the value is null.
chart() {
  jq -n --arg x "$x" --arg run "$4" --arg label "$5" --arg name "$6" \
    --argjson v "$7" --arg title "$2" --arg y "$3" '{
      run: $run,
      meta: { label: $label },
      points: [{ x: $x, values: { ($name): $v } }],
      chart: { title: $title, yLabel: $y }
    }' > "$tmp/body" || { warn "cannot build $1 for $4"; return 0; }
  if [ "$7" != null ]; then
    send "$1" "$tmp/body"
  fi
}

dictionary() {
  local results="$1" size xml n i name target p99 part bytes
  if ! jq -e '.corpus_bytes > 0 and (.queries | length > 0)' "$results" >/dev/null 2>&1; then
    warn "no dictionary results in $results"
    return 0
  fi
  # One line per corpus size (100MB nightly, 1GB weekly), so the two never
  # mix on one line.
  size="$(jq -r '.size // "\(.corpus_bytes / 1e6 | round)MB"' "$results")"
  xml="$(jq '.corpus_bytes' "$results")"
  n="$(jq '.queries | length' "$results")"
  for ((i = 0; i < n; i++)); do
    name="$(jq -r ".queries[$i].name" "$results")"
    target="$(jq ".queries[$i].target_ms" "$results")"
    p99="$(jq ".queries[$i].p99_ms * 1000 | round / 1000" "$results")"
    chart dict-lookup-p99 "Dictionary lookups: p99 latency (lower is better)" ms \
      "$name, $size" "$name, $size" p99 "$p99"
    chart dict-lookup-vs-target "Dictionary lookups: p99 as % of the target (under 100 meets it)" "%" \
      "$name, $size" "$name, $size (target $target ms)" "% of target" \
      "$(jq -n "$p99 / $target * 100 | . * 10 | round / 10")"
  done
  chart dict-load-time "Dictionary bulk load, indexes included (target 3 min at 1 GB)" s \
    "$size" "$size" s "$(jq '.load_seconds * 10 | round / 10' "$results")"
  # Where the load time goes: the import (documents and every index, kept
  # up to date per document) and the compaction after it, one stacked bar.
  chart dict-load-parts "Where the load time goes" s \
    "import, $size" "import, $size" s "$(jq '.load_seconds * 10 | round / 10' "$results")"
  chart dict-load-parts "Where the load time goes" s \
    "compaction, $size" "compaction, $size" s "$(jq 'if .compact_seconds then .compact_seconds * 10 | round / 10 else null end' "$results")"
  chart dict-size-ratio "Database size on disk ÷ XML size (target 3×)" "× XML" \
    "$size" "$size" "× XML" "$(jq ".database_bytes / $xml * 100 | round / 100" "$results")"
  chart dict-log-ratio "Log written during the dictionary load ÷ XML size" "× XML" \
    "$size" "$size" "× XML" "$(jq "if .log_written_bytes then .log_written_bytes / $xml * 100 | round / 100 else null end" "$results")"
  chart dict-memory "Resident memory after the dictionary benchmark (target 2 GB at 1 GB)" MB \
    "$size" "$size" MB "$(jq '.resident_mb | round' "$results")"
  chart dict-peak-memory "Peak resident memory during the dictionary benchmark (target 2 GB at 1 GB)" MB \
    "$size" "$size" MB "$(jq 'if .peak_resident_mb then .peak_resident_mb | round else null end' "$results")"
  n="$(jq '.parts // [] | length' "$results")"
  for ((i = 0; i < n; i++)); do
    part="$(jq -r ".parts[$i].name" "$results")"
    bytes="$(jq ".parts[$i].bytes" "$results")"
    chart dict-size-parts "Where the disk space goes, per byte of XML" "× XML" \
      "$part, $size" "$part, $size" "× XML" "$(jq -n "$bytes / $xml * 100 | round / 100")"
  done
}

qt3() {
  local dir index spec selection
  for dir in "$@"; do
    [ -d "$dir" ] || continue
    for index in "$dir"/*/index.json; do
      [ -f "$index" ] || continue
      spec="$(jq -r '.run.spec' "$index")"
      selection="$(jq -r '.run.selection' "$index")"
      jq --arg x "$x" --arg run "$spec $selection" '
        .totals as $t
        | ($t.pass + $t.fail + $t.error) as $applicable
        | {
            run: $run,
            meta: { label: $run },
            points: [{ x: $x, values: { "pass rate": (if $applicable == 0 then 0 else 100 * $t.pass / $applicable * 100 | round / 100 end) } }],
            chart: { title: "QT3 pass rate over applicable tests", yLabel: "%" }
          }' "$index" > "$tmp/body" && send qt3-pass-rate "$tmp/body"
      jq --arg x "$x" --arg run "$spec $selection" '{
            run: $run,
            meta: { label: $run },
            points: [{ x: $x, values: { passed: .totals.pass } }],
            chart: { title: "QT3 tests passed", yLabel: "tests" }
          }' "$index" > "$tmp/body" && send qt3-passed "$tmp/body"
      # Pass rate per area of the suite, one line per spec and area. Not
      # for the holdout: only its overall totals leave CI.
      [ "$selection" = holdout ] && continue
      jq --arg x "$x" --arg spec "$spec" --arg sel "$selection" -c '
        def area: split("-")[0] as $p
          | if $p == "prod" then "Language"
            elif ($p == "fn" or $p == "math" or $p == "map" or $p == "array" or $p == "xs") then "Functions"
            elif $p == "op" then "Operators"
            elif $p == "method" then "Serialization"
            else "Applications" end;
        .test_sets
        | group_by(.test_set | area)[]
        | (.[0].test_set | area) as $a
        | (map(.counts.pass) | add) as $pass
        | (map(.counts.pass + .counts.fail + .counts.error) | add) as $applicable
        # An area with no applicable tests under this spec (the method-*
        # sets are XQuery-only, so XP31 has no Serialization tests) sends
        # no point; a rate of 0 would read as every test failing.
        | select($applicable > 0)
        | {
            run: "\($spec) \($sel) \($a)",
            meta: { label: "\($spec) \($a)" },
            points: [{ x: $x, values: { "pass rate": (100 * $pass / $applicable * 100 | round / 100) } }],
            chart: { title: "QT3 pass rate by area", yLabel: "%" }
          }' "$index" > "$tmp/areas" || { warn "cannot read $index"; continue; }
      while IFS= read -r row; do
        printf '%s\n' "$row" > "$tmp/body"
        send qt3-area-pass-rate "$tmp/body"
      done < "$tmp/areas"
      engine_areas "$index"
    done
  done
}

# QT3 lines that put engines side by side (decision qt3-references): the
# overall pass rate on qt3-engines-pass-rate and one chart per area of the
# suite (qt3-area-language, qt3-area-functions, ...), each with one line per
# engine and spec, such as "BaseX XQ31". Urdr's lines come from the CI QT3
# job, BaseX's and eXist-db's from the weekly reference run. An area with
# no applicable tests sends no point.
engine_areas() {
  local index="$1" engine spec
  engine="$(jq -r '.run.processor | if . == "urdr" then "Urdr" else . end' "$index")"
  spec="$(jq -r '.run.spec' "$index")"
  jq --arg x "$x" --arg run "$engine $spec" '
        .totals as $t
        | ($t.pass + $t.fail + $t.error) as $applicable
        | select($applicable > 0)
        | {
            run: $run,
            meta: { label: $run },
            points: [{ x: $x, values: { "pass rate": (100 * $t.pass / $applicable * 100 | round / 100) } }],
            chart: { title: "QT3 pass rate over applicable tests, by engine", yLabel: "%" }
          }' "$index" > "$tmp/body" && send qt3-engines-pass-rate "$tmp/body"
  jq --arg x "$x" --arg run "$engine $spec" -c '
        def area: split("-")[0] as $p
          | if $p == "prod" then "Language"
            elif ($p == "fn" or $p == "math" or $p == "map" or $p == "array" or $p == "xs") then "Functions"
            elif $p == "op" then "Operators"
            elif $p == "method" then "Serialization"
            else "Applications" end;
        .test_sets
        | group_by(.test_set | area)[]
        | (.[0].test_set | area) as $a
        | (map(.counts.pass) | add) as $pass
        | (map(.counts.pass + .counts.fail + .counts.error) | add) as $applicable
        | select($applicable > 0)
        | {
            id: "qt3-area-\($a | ascii_downcase)",
            body: {
              run: $run,
              meta: { label: $run },
              points: [{ x: $x, values: { "pass rate": (100 * $pass / $applicable * 100 | round / 100) } }],
              chart: { title: "QT3 pass rate: \($a), Urdr next to BaseX and eXist-db", yLabel: "%" }
            }
          }' "$index" > "$tmp/engine-areas" || { warn "cannot read $index"; return 0; }
  while IFS= read -r row; do
    jq -c '.body' <<<"$row" > "$tmp/body"
    send "$(jq -r '.id' <<<"$row")" "$tmp/body"
  done < "$tmp/engine-areas"
}

qt3_reference() {
  local dir index
  for dir in "$@"; do
    [ -d "$dir" ] || continue
    for index in "$dir"/*/index.json "$dir"/index.json; do
      [ -f "$index" ] || continue
      # Like Urdr's area lines, only the visible set (or the whole suite).
      [ "$(jq -r '.run.selection' "$index")" = holdout ] && continue
      engine_areas "$index"
    done
  done
}

# XSD test suite totals (totals.json from the xsdtests harness): pass rate
# and passed count, one line each for schema tests and instance tests.
xsd() {
  local totals="$1/totals.json" kind label
  if ! jq -e 'type == "object" and length > 0' "$totals" >/dev/null 2>&1; then
    warn "no XSD totals in $totals"
    return 0
  fi
  for kind in schema instance; do
    jq -e --arg k "$kind" 'has($k)' "$totals" >/dev/null || continue
    label="$kind tests"
    chart xsd-pass-rate "XSD test suite pass rate over applicable tests" "%" \
      "$label" "$label" "pass rate" \
      "$(jq --arg k "$kind" '.[$k] | (.passed + .failed + .not_supported) as $a
        | if $a == 0 then null else 100 * .passed / $a * 100 | round / 100 end' "$totals")"
    chart xsd-passed "XSD tests passed" tests \
      "$label" "$label" passed "$(jq --arg k "$kind" '.[$k].passed' "$totals")"
  done
}

# One line per database on each chart: load time, size ratio and the p99
# of each lookup. A database that cannot answer a lookup sends no point.
# MySQL, a different kind of database, is labelled as a relational
# reference (decision mysql-baseline).
compare() {
  local results="$1" size n i name label m j id title p99 load ratio
  if ! jq -e '.corpus_bytes > 0 and (.servers | length > 0)' "$results" >/dev/null 2>&1; then
    warn "no comparison results in $results"
    return 0
  fi
  size="$(jq -r '.size // "\(.corpus_bytes / 1e6 | round)MB"' "$results")"
  n="$(jq '.servers | length' "$results")"
  for ((i = 0; i < n; i++)); do
    name="$(jq -r ".servers[$i].name" "$results")"
    label="$(jq -r ".servers[$i] | if .kind == \"relational\" then \"\(.name) (relational reference)\" else .name end" "$results")"
    load="$(jq ".servers[$i].load_seconds * 10 | round / 10" "$results")"
    chart compare-load-time "Bulk load next to BaseX and eXist-db, $size (lower is better)" s \
      "$name" "$label" s "$load"
    ratio="$(jq ".servers[$i].size_ratio | if . == null then null else . * 100 | round / 100 end" "$results")"
    chart compare-size-ratio "Size on disk ÷ XML size next to BaseX and eXist-db, $size (target 3×)" "× XML" \
      "$name" "$label" "× XML" "$ratio"
    m="$(jq ".servers[$i].queries | length" "$results")"
    for ((j = 0; j < m; j++)); do
      id="$(jq -r ".servers[$i].queries[$j].id" "$results")"
      title="$(jq -r ".servers[$i].queries[$j].name" "$results")"
      p99="$(jq ".servers[$i].queries[$j] | if .supported and .p99_ms != null then .p99_ms * 1000 | round / 1000 else null end" "$results")"
      chart "compare-$id-p99" "p99 latency, $title, $size (lower is better)" ms \
        "$name" "$label" p99 "$p99"
    done
  done
}

# Test coverage (decision coverage-tracking): one chart with the Rust
# workspace and the TypeScript client, and one with a line per crate.
coverage() {
  local summary="$1" crate
  if ! jq -e '.rust.lines > 0' "$summary" >/dev/null 2>&1; then
    warn "no coverage summary in $summary"
    return 0
  fi
  pct() { jq "$1 | if . == null or .lines == 0 then null else 1000 * .covered / .lines | round / 10 end" "$summary"; }
  chart coverage-lines "Share of lines that run in tests" % \
    rust "Rust workspace" coverage "$(pct .rust)"
  chart coverage-lines "Share of lines that run in tests" % \
    typescript-client "TypeScript client" coverage "$(pct '.["typescript-client"]')"
  for crate in $(jq -r '.crates | keys[]' "$summary"); do
    chart coverage-crate-lines "Share of lines that run in tests, per crate" % \
      "$crate" "$crate" coverage "$(pct ".crates[\"$crate\"]")"
  done
}

case "${1:-}" in
  bench) [ $# -eq 2 ] && bench "$2" || warn "usage: chartbook.sh bench <results.json>" ;;
  dictionary) [ $# -eq 2 ] && dictionary "$2" || warn "usage: chartbook.sh dictionary <dictionary.json>" ;;
  qt3) shift; [ $# -ge 1 ] && qt3 "$@" || warn "usage: chartbook.sh qt3 <report-dir> [<holdout-dir>]" ;;
  qt3-reference) shift; [ $# -ge 1 ] && qt3_reference "$@" || warn "usage: chartbook.sh qt3-reference <report-dir>..." ;;
  compare) [ $# -eq 2 ] && compare "$2" || warn "usage: chartbook.sh compare <compare.json>" ;;
  xsd) [ $# -eq 2 ] && xsd "$2" || warn "usage: chartbook.sh xsd <report-dir>" ;;
  coverage) [ $# -eq 2 ] && coverage "$2" || warn "usage: chartbook.sh coverage <coverage.json>" ;;
  *) warn "usage: chartbook.sh bench|dictionary|qt3|qt3-reference|compare|xsd|coverage ..." ;;
esac
exit 0
