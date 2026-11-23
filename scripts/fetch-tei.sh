#!/usr/bin/env bash
# Downloads TEI P5's tei_all schema, in RELAX NG XML syntax (.rng) and
# compact syntax (.rnc), from the TEI Consortium's archive of releases at
# the pinned version into testdata/tei/ (SA-00, SA-11; docs/testing/tei.md).
#
# The version and the SHA-256 of each file live in
# crates/urdr-xml-validate/tei-version.txt and tei-sha256.txt. A file whose
# hash differs is rejected and its actual hash printed. Set URDR_TEI_DIR to
# download somewhere else. The schemas are never committed; TEI material is
# available under CC BY 3.0 and the BSD 2-Clause licence.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="$(tr -d '[:space:]' < "$root/crates/urdr-xml-validate/tei-version.txt")"
sums="$root/crates/urdr-xml-validate/tei-sha256.txt"
dest="${URDR_TEI_DIR:-$root/testdata/tei}"
marker="$dest/.urdr-version"
url="https://www.tei-c.org/Vault/P5/${version}/xml/tei/custom/schema/relaxng"

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$version" ]; then
  echo "TEI schemas already at $version in $dest"
  exit 0
fi

sha() {
  if command -v sha256sum > /dev/null; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

echo "Fetching TEI P5 $version tei_all into $dest"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
status=0
for f in tei_all.rng tei_all.rnc; do
  curl -sSfL --retry 3 -o "$tmp/$f" "$url/$f"
  expected="$(awk -v f="$f" '$2 == f { print $1 }' "$sums")"
  actual="$(sha "$tmp/$f")"
  if [ "$expected" != "$actual" ]; then
    echo "SHA-256 of $f is $actual, expected $expected" >&2
    status=1
  fi
done
if [ "$status" != 0 ]; then
  exit 1
fi
rm -rf "$dest"
mkdir -p "$dest"
cp "$tmp"/tei_all.rng "$tmp"/tei_all.rnc "$dest/"
echo "$version" > "$marker"
echo "Done."
