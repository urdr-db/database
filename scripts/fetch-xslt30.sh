#!/usr/bin/env bash
# Downloads the W3C XSLT 3.0 test suite (w3c/xslt30-test) at the pinned
# commit into testdata/xslt30/.
#
# Only catalog.xml and tests/ are checked out (about 300 MB); the
# implementation reports and admin files are left out. The commit lives in
# crates/urdr-qt3-runner/xslt30-commit.txt. Set URDR_XSLT30_DIR to
# download somewhere else. The suite is never committed.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(tr -d '[:space:]' < "$root/crates/urdr-qt3-runner/xslt30-commit.txt")"
dest="${URDR_XSLT30_DIR:-$root/testdata/xslt30}"
marker="$dest/.urdr-commit"

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$commit" ]; then
  echo "XSLT 3.0 suite already at $commit in $dest"
  exit 0
fi

echo "Fetching XSLT 3.0 suite at $commit into $dest"
rm -rf "$dest"
mkdir -p "$dest"
git -c init.defaultBranch=main -C "$dest" init -q
git -C "$dest" sparse-checkout set --no-cone /catalog.xml /tests/
# core.autocrlf=false keeps stylesheets byte-identical on Windows.
# Missing blobs come from the promisor remote, which must be a named
# remote: newer git (as on the Windows runners) does not fetch them from
# a URL given only to `git fetch` (see fetch-rngtests.sh).
git -C "$dest" remote add origin https://github.com/w3c/xslt30-test.git
git -C "$dest" config remote.origin.promisor true
git -C "$dest" config remote.origin.partialclonefilter blob:none
git -C "$dest" -c core.autocrlf=false fetch -q --depth 1 --filter=blob:none origin "$commit"
git -C "$dest" -c core.autocrlf=false -c advice.detachedHead=false checkout -q FETCH_HEAD
rm -rf "$dest/.git"
echo "$commit" > "$marker"
echo "Done."
