#!/usr/bin/env bash
# Downloads the Urðr Studio release named in studio.lock, checks its
# SHA-256 and unpacks it into dist/studio, for the Docker image's
# with-studio target (decision `studio-repository`).
#
#   scripts/fetch-studio.sh && docker build -t urdr .
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version=//p' "$root/studio.lock")
sha=$(sed -n 's/^sha256=//p' "$root/studio.lock")
[ -n "$version" ] && [ -n "$sha" ] || { echo "studio.lock needs version= and sha256=" >&2; exit 1; }
url="https://github.com/urdr-db/studio/releases/download/v$version/urdr-studio-$version.zip"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --retry 3 --max-time 300 -o "$tmp/studio.zip" "$url"
echo "$sha  $tmp/studio.zip" | sha256sum -c --quiet - || { echo "urdr-studio-$version.zip does not match the sha256 in studio.lock" >&2; exit 1; }
rm -rf "$root/dist/studio"
mkdir -p "$root/dist"
unzip -q "$tmp/studio.zip" -d "$tmp/out"
mv "$tmp/out/urdr-studio-$version" "$root/dist/studio"
[ -f "$root/dist/studio/index.html" ] || { echo "the zip has no urdr-studio-$version/index.html" >&2; exit 1; }
echo "Urðr Studio $version in dist/studio"
