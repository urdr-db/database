#!/usr/bin/env bash
# Sends CI results to a chart notebook's live data API, so benchmark and
# QT3 trends show up as live charts. The bench-results branch and the CI
# artifacts stay the record; the charts are only a view.
#
#   scripts/chartbook.sh bench <results.json>       # from urdr-bench-collect
#   scripts/chartbook.sh qt3 <report-dir> [<holdout-dir>]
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
        | {
            run: "\($spec) \($sel) \($a)",
            meta: { label: "\($spec) \($a)" },
            points: [{ x: $x, values: { "pass rate": (if $applicable == 0 then 0 else 100 * $pass / $applicable * 100 | round / 100 end) } }],
            chart: { title: "QT3 pass rate by area", yLabel: "%" }
          }' "$index" > "$tmp/areas" || { warn "cannot read $index"; continue; }
      while IFS= read -r row; do
        printf '%s\n' "$row" > "$tmp/body"
        send qt3-area-pass-rate "$tmp/body"
      done < "$tmp/areas"
    done
  done
}

case "${1:-}" in
  bench) [ $# -eq 2 ] && bench "$2" || warn "usage: chartbook.sh bench <results.json>" ;;
  qt3) shift; [ $# -ge 1 ] && qt3 "$@" || warn "usage: chartbook.sh qt3 <report-dir> [<holdout-dir>]" ;;
  *) warn "usage: chartbook.sh bench|qt3 ..." ;;
esac
exit 0
