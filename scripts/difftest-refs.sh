#!/usr/bin/env bash
# Gets the reference processors for urdr-difftest ready:
#   - downloads the BaseX jar from Maven Central (needs Java to run);
#   - starts eXist-db in Docker on port 8080 and waits until it answers.
#
#   scripts/difftest-refs.sh          # then run the command it prints
#   docker stop urdr-difftest-exist   # when done
#
# See docs/testing/difftest.md.
set -euo pipefail

BASEX_VERSION=13.0
EXIST_VERSION=6.4.1
PORT=8080
dir=target/difftest/refs
jar="$dir/basex-$BASEX_VERSION.jar"

mkdir -p "$dir"
if [ ! -f "$jar" ]; then
  url="https://repo1.maven.org/maven2/org/basex/basex/$BASEX_VERSION/basex-$BASEX_VERSION.jar"
  curl -fsSL -o "$jar.tmp" "$url"
  expected=$(curl -fsSL "$url.sha1" | cut -c1-40)
  actual=$(sha1sum "$jar.tmp" | cut -c1-40)
  if [ "$expected" != "$actual" ]; then
    echo "checksum mismatch for $url" >&2
    rm -f "$jar.tmp"
    exit 1
  fi
  mv "$jar.tmp" "$jar"
fi

if ! docker ps --format '{{.Names}}' | grep -qx urdr-difftest-exist; then
  docker run -d --rm --name urdr-difftest-exist -p "$PORT:8080" "existdb/existdb:$EXIST_VERSION" >/dev/null
fi
echo "waiting for eXist-db on port $PORT..."
for _ in $(seq 1 60); do
  if curl --noproxy '*' -fs -o /dev/null -u admin: "http://localhost:$PORT/exist/rest/db"; then
    echo "ready. Run:"
    echo "  cargo run --release -p urdr-difftest -- --basex $jar --exist http://localhost:$PORT"
    exit 0
  fi
  sleep 2
done
echo "eXist-db did not answer within 2 minutes" >&2
exit 1
