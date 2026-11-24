#!/usr/bin/env bash
# Downloads the Schematron conformance test suite (Schematron/
# schematron-conformance, MIT licence, the suite SchXslt runs) at the
# pinned commit into testdata/schematron/ (SA-12,
# docs/testing/schematron.md): 50 test cases, one file each, under core/
# and svrl/.
#
# The commit lives in
# crates/urdr-xml-validate/schematron-conformance-commit.txt. Set
# URDR_SCHEMATRON_TESTS_DIR to download somewhere else. The suite is never
# committed.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(tr -d '[:space:]' < "$root/crates/urdr-xml-validate/schematron-conformance-commit.txt")"
dest="${URDR_SCHEMATRON_TESTS_DIR:-$root/testdata/schematron}"
marker="$dest/.urdr-commit"
dir=src/main/resources/tests

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$commit" ]; then
  echo "Schematron conformance suite already at $commit in $dest"
  exit 0
fi

echo "Fetching the Schematron conformance suite at $commit into $dest"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
git -c init.defaultBranch=main -C "$tmp" init -q
# A partial clone: only the blobs of the files checked out are downloaded.
# Missing blobs come from the promisor remote, which must be a named
# remote: newer git (as on the Windows runners) does not fetch them from
# a URL given only to `git fetch` (see fetch-rngtests.sh).
git -C "$tmp" remote add origin https://github.com/Schematron/schematron-conformance.git
git -C "$tmp" config remote.origin.promisor true
git -C "$tmp" config remote.origin.partialclonefilter blob:none
git -C "$tmp" -c core.autocrlf=false fetch -q --depth 1 --filter=blob:none origin "$commit"
git -C "$tmp" -c core.autocrlf=false -c gc.auto=0 checkout -q FETCH_HEAD -- "$dir"
rm -rf "$dest"
mkdir -p "$dest"
cp -R "$tmp/$dir/." "$dest/"
echo "$commit" > "$marker"
echo "Done."
