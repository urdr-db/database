#!/usr/bin/env bash
# Downloads the XQuery Update Test Suite (the LeoWoerteler/XQUTS mirror of
# the W3C suite) at the pinned commit into testdata/xquts/.
#
# Only the catalog, queries, expected results and source documents are
# checked out (about 10 MB). The commit lives in
# crates/urdr-qt3-runner/xquts-commit.txt. Set URDR_XQUTS_DIR to download
# somewhere else. The suite is never committed.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(tr -d '[:space:]' < "$root/crates/urdr-qt3-runner/xquts-commit.txt")"
dest="${URDR_XQUTS_DIR:-$root/testdata/xquts}"
marker="$dest/.urdr-commit"

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$commit" ]; then
  echo "XQUTS already at $commit in $dest"
  exit 0
fi

echo "Fetching XQUTS at $commit into $dest"
rm -rf "$dest"
mkdir -p "$dest"
git -c init.defaultBranch=main -C "$dest" init -q
# Patterns go on standard input: Git for Windows' shell would turn
# arguments starting with / into Windows paths.
git -C "$dest" sparse-checkout set --no-cone --stdin <<'PATTERNS'
/XQUTSCatalog.xml
/Queries/XQuery/
/ExpectedTestResults/
/TestSources/
PATTERNS
# core.autocrlf=false keeps queries and results byte-identical on Windows.
git -C "$dest" remote add origin https://github.com/LeoWoerteler/XQUTS.git
git -C "$dest" -c core.autocrlf=false fetch -q --depth 1 --filter=blob:none origin "$commit"
bash "$root/scripts/fetch-blobs.sh" "$dest" XQUTSCatalog.xml Queries/XQuery ExpectedTestResults TestSources
git -C "$dest" -c core.autocrlf=false -c advice.detachedHead=false checkout -q FETCH_HEAD
rm -rf "$dest/.git"
echo "$commit" > "$marker"
echo "Done."
