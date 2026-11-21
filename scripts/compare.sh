#!/usr/bin/env bash
# Starts Urdr, BaseX and eXist-db side by side, with MySQL as a relational
# reference, and runs urdr-compare on them: load time, size on disk and
# lookup latency on the same generated dictionary. See
# docs/testing/comparison.md.
#
#   scripts/compare.sh <size> <work-dir> [--out results.json] [--samples N]
#
# Needs Java 17 or later (BaseX), Docker (eXist-db, MySQL), curl, and a release
# build of urdr and urdr-compare:
#
#   cargo build --release -p urdr-server --bin urdr -p urdr-compare --bin urdr-compare
#
# Every server gets a fresh data folder under <work-dir>/servers, which is
# removed first. The generated corpus is kept in <work-dir> and reused.
# Each Java server is capped at about 1.5 GB of heap, so the three fit on a
# shared CI runner together; MySQL gets a 2 GB container with a 1 GB
# buffer pool. The servers are stopped at the end.
set -euo pipefail

if [ $# -lt 2 ]; then
  echo "usage: scripts/compare.sh <size> <work-dir> [urdr-compare options]" >&2
  exit 2
fi
size="$1"
work="$(mkdir -p "$2" && cd "$2" && pwd)"
shift 2

BASEX_VERSION=13.0
EXIST_VERSION=6.4.1
EXIST_CONTAINER=urdr-compare-exist
MYSQL_VERSION=8.4
MYSQL_CONTAINER=urdr-compare-mysql
MYSQL_PORT=3306
URDR_PORT=7878
BASEX_PORT=1984
EXIST_PORT=8080
root="$(cd "$(dirname "$0")/.." && pwd)"
urdr="$root/target/release/urdr"
compare="$root/target/release/urdr-compare"
servers="$work/servers"
jar="$work/basex-$BASEX_VERSION.jar"

for bin in "$urdr" "$compare"; do
  if [ ! -x "$bin" ]; then
    echo "missing $bin; run: cargo build --release -p urdr-server --bin urdr -p urdr-compare --bin urdr-compare" >&2
    exit 2
  fi
done

pids=()
cleanup() {
  for pid in "${pids[@]}"; do
    kill "$pid" 2>/dev/null || true
  done
  # A stopped eXist-db means it died during the run: say how, with the
  # end of its log, before the container is removed.
  if [ "$(docker inspect -f '{{.State.Running}}' "$EXIST_CONTAINER" 2>/dev/null)" = false ]; then
    docker inspect -f 'eXist-db stopped: exit code {{.State.ExitCode}}, killed for memory: {{.State.OOMKilled}}' \
      "$EXIST_CONTAINER" >&2 || true
    docker logs --tail 40 "$EXIST_CONTAINER" >&2 2>&1 || true
  fi
  docker rm -f "$EXIST_CONTAINER" >/dev/null 2>&1 || true
  docker stop "$MYSQL_CONTAINER" >/dev/null 2>&1 || true
}
trap cleanup EXIT

# One random password for all three servers, never written to a log.
password="$(head -c 18 /dev/urandom | base64 | tr -d '/+=')"
export URDR_PASSWORD="$password" BASEX_PASSWORD="$password" EXIST_PASSWORD="$password" \
  MYSQL_PASSWORD="$password"

rm -rf "$servers"
mkdir -p "$servers/basex" "$servers/exist"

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

# Urdr.
URDR_ADMIN_PASSWORD="$password" "$urdr" init --data-dir "$servers/urdr" --self-signed >/dev/null
"$urdr" serve --data-dir "$servers/urdr" >"$work/urdr.log" 2>&1 &
pids+=($!)

# BaseX: the admin password is set offline, then the server starts.
java -Xmx1536m -Dorg.basex.DBPATH="$servers/basex" -cp "$jar" org.basex.BaseX \
  -c "ALTER PASSWORD admin $password" >/dev/null 2>&1
java -Xmx1536m -Dorg.basex.DBPATH="$servers/basex" -cp "$jar" org.basex.BaseXServer \
  -p"$BASEX_PORT" >"$work/basex.log" 2>&1 &
pids+=($!)

# eXist-db in Docker, with its data folder on the host so its size can be
# measured. Its heap is 1.5 GB, as BaseX's; the container gets 3 GB, as
# the JVM needs memory beyond its heap (Lucene, metaspace, threads) and with
# 2 GB it died mid-run in CI. Not removed on exit, so cleanup can
# report how it died.
chmod 777 "$servers/exist"
docker rm -f "$EXIST_CONTAINER" >/dev/null 2>&1 || true
docker run -d --name "$EXIST_CONTAINER" --memory 3g -e _JAVA_OPTIONS=-Xmx1536m \
  -p "$EXIST_PORT:8080" -v "$servers/exist:/exist/data" "existdb/existdb:$EXIST_VERSION" >/dev/null

# MySQL in Docker, as a relational reference (decision mysql-baseline):
# 2 GB of memory with a 1 GB buffer pool, LOAD DATA LOCAL allowed, and no
# binary log, which only replication needs. The redo log stays on, so its
# writes are durable like the others'.
docker rm -f "$MYSQL_CONTAINER" >/dev/null 2>&1 || true
docker run -d --rm --name "$MYSQL_CONTAINER" --memory 2g -p "$MYSQL_PORT:3306" \
  -e MYSQL_ROOT_PASSWORD="$password" -e MYSQL_ROOT_HOST=% \
  "mysql:$MYSQL_VERSION" --innodb-buffer-pool-size=1G --local-infile=1 \
  --disable-log-bin >/dev/null

echo "waiting for the servers..."
ready=0
for _ in $(seq 1 90); do
  if curl --noproxy '*' -fs -o /dev/null -u admin: "http://localhost:$EXIST_PORT/exist/rest/db" &&
    (exec 3<>"/dev/tcp/127.0.0.1/$BASEX_PORT") 2>/dev/null &&
    (exec 3<>"/dev/tcp/127.0.0.1/$URDR_PORT") 2>/dev/null &&
    docker exec "$MYSQL_CONTAINER" mysql -uroot -p"$password" -h127.0.0.1 -e 'SELECT 1' >/dev/null 2>&1; then
    ready=1
    break
  fi
  sleep 2
done
if [ "$ready" != 1 ]; then
  echo "the servers did not start within 3 minutes" >&2
  tail -5 "$work/urdr.log" "$work/basex.log" >&2 || true
  exit 2
fi

# eXist-db's admin starts with an empty password.
curl --noproxy '*' -fsS -o /dev/null -u admin: -G "http://localhost:$EXIST_PORT/exist/rest/db" \
  --data-urlencode "_query=sm:passwd('admin', '$password')"

status=0
"$compare" "$size" "$work" \
  --urdr "localhost:$URDR_PORT" --urdr-ca "$servers/urdr/tls/server.crt" --urdr-data "$servers/urdr" \
  --basex "localhost:$BASEX_PORT" --basex-data "$servers/basex" \
  --exist "http://localhost:$EXIST_PORT" --exist-data "$servers/exist" \
  --mysql "127.0.0.1:$MYSQL_PORT" \
  "$@" || status=$?
exit "$status"
