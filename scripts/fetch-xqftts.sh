#!/usr/bin/env bash
# Downloads the XQuery and XPath Full Text Test Suite (the
# LeoWoerteler/XQFTTS mirror of the W3C suite) at the pinned commit into
# testdata/xqftts/.
#
# Only the latest staging area's catalog, queries, expected results and
# source documents are checked out (about 9 MB), and moved to the top of
# the destination. The commit lives in
# crates/urdr-qt3-runner/xqftts-commit.txt. Set URDR_XQFTTS_DIR to
# download somewhere else. The suite is never committed.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(tr -d '[:space:]' < "$root/crates/urdr-qt3-runner/xqftts-commit.txt")"
dest="${URDR_XQFTTS_DIR:-$root/testdata/xqftts}"
marker="$dest/.urdr-commit"

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$commit" ]; then
  echo "XQFTTS already at $commit in $dest"
  exit 0
fi

echo "Fetching XQFTTS at $commit into $dest"
rm -rf "$dest"
tmp="$dest.tmp"
rm -rf "$tmp"
mkdir -p "$tmp"
git -c init.defaultBranch=main -C "$tmp" init -q
# Patterns go on standard input: Git for Windows' shell would turn
# arguments starting with / into Windows paths.
git -C "$tmp" sparse-checkout set --no-cone --stdin <<'PATTERNS'
/TestSuiteStagingArea/XQFTTSCatalog.xml
/TestSuiteStagingArea/Queries/XQuery/
/TestSuiteStagingArea/ExpectedTestResults/
/TestSuiteStagingArea/TestSources/
PATTERNS
# core.autocrlf=false keeps queries and results byte-identical on Windows.
git -C "$tmp" remote add origin https://github.com/LeoWoerteler/XQFTTS.git
git -C "$tmp" -c core.autocrlf=false fetch -q --depth 1 --filter=blob:none origin "$commit"
bash "$root/scripts/fetch-blobs.sh" "$tmp" TestSuiteStagingArea/XQFTTSCatalog.xml \
  TestSuiteStagingArea/Queries/XQuery TestSuiteStagingArea/ExpectedTestResults \
  TestSuiteStagingArea/TestSources
git -C "$tmp" -c core.autocrlf=false -c advice.detachedHead=false checkout -q FETCH_HEAD
mv "$tmp/TestSuiteStagingArea" "$dest"
rm -rf "$tmp"
echo "$commit" > "$marker"
echo "Done."
