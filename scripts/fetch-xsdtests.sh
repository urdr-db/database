#!/usr/bin/env bash
# Downloads the W3C XML Schema test suite (w3c/xsdtests) at the pinned
# commit into testdata/xsdtests/ (SA-00, docs/testing/xsdtests.md).
#
# The commit lives in crates/urdr-xml-validate/xsdtests-commit.txt. Set
# URDR_XSDTESTS_DIR to download somewhere else. The suite is never
# committed.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(tr -d '[:space:]' < "$root/crates/urdr-xml-validate/xsdtests-commit.txt")"
dest="${URDR_XSDTESTS_DIR:-$root/testdata/xsdtests}"
marker="$dest/.urdr-commit"

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$commit" ]; then
  echo "XSD test suite already at $commit in $dest"
  exit 0
fi

echo "Fetching XSD test suite at $commit into $dest"
rm -rf "$dest"
mkdir -p "$dest"
# core.autocrlf=false keeps the test documents byte-identical on Windows.
git -c init.defaultBranch=main -C "$dest" init -q
git -C "$dest" -c core.autocrlf=false fetch -q --depth 1 https://github.com/w3c/xsdtests.git "$commit"
git -C "$dest" -c core.autocrlf=false -c advice.detachedHead=false checkout -q FETCH_HEAD
rm -rf "$dest/.git"
echo "$commit" > "$marker"
echo "Done."
