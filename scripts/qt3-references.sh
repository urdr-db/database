#!/usr/bin/env bash
# Runs the W3C QT3 suite on BaseX and eXist-db through Urdr's QT3 runner,
# for reference lines next to Urdr's pass rates (decision qt3-references,
# docs/testing/comparison.md).
#
#   scripts/qt3-references.sh <work-dir> <out-dir> [urdr-compare-qt3 options]
#
# Needs the suite (scripts/fetch-testdata.sh), Java 17 or later (BaseX),
# Docker (eXist-db), curl, and a release build of urdr-compare-qt3:
#
#   cargo build --release -p urdr-compare --bin urdr-compare-qt3
#
# Writes one report per engine and spec to <out-dir>/<engine>-<spec>
# (basex-XQ31, exist-XP31, ...), with `gaps.json` beside each. Extra
# options (for example --select visible) go to every run. Every server gets
# a fresh data folder under <work-dir>/qt3-servers; the suite is mounted
# into eXist-db's container at the same path, so `file:` URIs reach it.
set -euo pipefail

if [ $# -lt 2 ]; then
  echo "usage: scripts/qt3-references.sh <work-dir> <out-dir> [urdr-compare-qt3 options]" >&2
  exit 2
fi
work="$(mkdir -p "$1" && cd "$1" && pwd)"
out="$(mkdir -p "$2" && cd "$2" && pwd)"
shift 2

BASEX_VERSION=13.0
EXIST_VERSION=6.4.1
EXIST_CONTAINER=urdr-qt3-exist
BASEX_PORT=1984
EXIST_PORT=8080
root="$(cd "$(dirname "$0")/.." && pwd)"
runner="$root/target/release/urdr-compare-qt3"
suite="$(cd "${URDR_QT3_DIR:-$root/testdata/qt3}" && pwd -P)"
servers="$work/qt3-servers"
jar="$work/basex-$BASEX_VERSION.jar"

if [ ! -x "$runner" ]; then
  echo "missing $runner; run: cargo build --release -p urdr-compare --bin urdr-compare-qt3" >&2
  exit 2
fi
if [ ! -f "$suite/catalog.xml" ]; then
  echo "no QT3 suite at $suite; run scripts/fetch-testdata.sh" >&2
  exit 2
fi

pids=()
cleanup() {
  for pid in "${pids[@]}"; do
    kill "$pid" 2>/dev/null || true
  done
  docker rm -f "$EXIST_CONTAINER" >/dev/null 2>&1 || true
}
trap cleanup EXIT

password="$(head -c 18 /dev/urandom | base64 | tr -d '/+=')"
export BASEX_PASSWORD="$password" EXIST_PASSWORD="$password"

rm -rf "$servers"
mkdir -p "$servers/basex"

# BaseX from Maven Central, checked against its published SHA-1.
if [ ! -f "$jar" ]; then
  url="https://repo1.maven.org/maven2/org/basex/basex/$BASEX_VERSION/basex-$BASEX_VERSION.jar"
  curl -fsSL -o "$jar.tmp" "$url"
  expected="$(curl -fsSL "$url.sha1" | cut -c1-40)"
  actual="$(sha1sum "$jar.tmp" | cut -c1-40)"
  if [ "$expected" != "$actual" ]; then
    echo "checksum mismatch for $url" >&2
    rm -f "$jar.tmp"
    exit 1
  fi
  mv "$jar.tmp" "$jar"
fi

java -Xmx1536m -Dorg.basex.DBPATH="$servers/basex" -cp "$jar" org.basex.BaseX \
  -c "ALTER PASSWORD admin $password" >/dev/null 2>&1
java -Xmx1536m -Dorg.basex.DBPATH="$servers/basex" -cp "$jar" org.basex.BaseXServer \
  -p"$BASEX_PORT" >"$work/qt3-basex.log" 2>&1 &
pids+=($!)

# A test that exhausts eXist-db's memory can take it down; Docker restarts
# it and the runner waits for it, then tries the test once more.
docker rm -f "$EXIST_CONTAINER" >/dev/null 2>&1 || true
docker run -d --restart on-failure --name "$EXIST_CONTAINER" --memory 2g -p "$EXIST_PORT:8080" \
  -v "$suite:$suite:ro" "existdb/existdb:$EXIST_VERSION" >/dev/null

echo "waiting for the servers..."
ready=0
for _ in $(seq 1 90); do
  if curl --noproxy '*' -fs -o /dev/null -u admin: "http://localhost:$EXIST_PORT/exist/rest/db" &&
    (exec 3<>"/dev/tcp/127.0.0.1/$BASEX_PORT") 2>/dev/null; then
    ready=1
    break
  fi
  sleep 2
done
if [ "$ready" != 1 ]; then
  echo "the servers did not start within 3 minutes" >&2
  tail -5 "$work/qt3-basex.log" >&2 || true
  exit 2
fi
curl --noproxy '*' -fsS -o /dev/null -u admin: -G "http://localhost:$EXIST_PORT/exist/rest/db" \
  --data-urlencode "_query=sm:passwd('admin', '$password')"

status=0
for spec in XQ31 XP31; do
  "$runner" --basex "localhost:$BASEX_PORT" --label "BaseX $BASEX_VERSION" --spec "$spec" \
    --suite "$suite" --out "$out/basex-$spec" "$@" || status=$?
  "$runner" --exist "http://localhost:$EXIST_PORT" --label "eXist-db $EXIST_VERSION" --spec "$spec" \
    --suite "$suite" --out "$out/exist-$spec" "$@" || status=$?
done
exit "$status"
