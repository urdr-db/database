#!/usr/bin/env bash
# Downloads the W3C XML conformance test suite (xmlts20130923) into
# testdata/xmlconf/.
#
# w3.org blocks many automated clients, so the suite is taken from the npm
# package xml-conformance-suite, which ships it unchanged, pinned by
# version and SHA-256. Set URDR_XMLCONF_DIR to download somewhere else.
# The suite is never committed.
set -euo pipefail

version="1.2.0"
sha256="9b3d0a175832a9746bb0aa6fa6d0a1b763cb49552f83f624bde42adc94e54282"
url="https://registry.npmjs.org/xml-conformance-suite/-/xml-conformance-suite-${version}.tgz"

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
dest="${URDR_XMLCONF_DIR:-$root/testdata/xmlconf}"
marker="$dest/.urdr-version"

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$version" ]; then
  echo "XML conformance suite already at $version in $dest"
  exit 0
fi

echo "Fetching XML conformance suite $version into $dest"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -sSfL -o "$tmp/suite.tgz" "$url"
if command -v sha256sum > /dev/null; then
  actual="$(sha256sum "$tmp/suite.tgz" | cut -d' ' -f1)"
else
  actual="$(shasum -a 256 "$tmp/suite.tgz" | cut -d' ' -f1)"
fi
if [ "$actual" != "$sha256" ]; then
  echo "checksum mismatch: expected $sha256, got $actual" >&2
  exit 1
fi
rm -rf "$dest"
mkdir -p "$dest"
tar -xzf "$tmp/suite.tgz" -C "$dest" --strip-components=2 package/xmlconf
echo "$version" > "$marker"
echo "Done."
