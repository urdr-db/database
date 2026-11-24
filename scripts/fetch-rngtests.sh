#!/usr/bin/env bash
# Downloads the RELAX NG test suites of James Clark's Jing and Trang
# (relaxng/jing-trang, BSD licence) at the pinned commit into
# testdata/rngtests/ (SA-00, docs/testing/rngtests.md):
#
# - spectest.xml, the RELAX NG specification tests (385 cases);
# - compacttest.xml, the compact syntax tests (90 cases).
#
# Only these files are fetched, not the whole repository. The commit lives
# in crates/urdr-xml-validate/jing-trang-commit.txt. Set URDR_RNGTESTS_DIR
# to download somewhere else. The suites are never committed.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(tr -d '[:space:]' < "$root/crates/urdr-xml-validate/jing-trang-commit.txt")"
dest="${URDR_RNGTESTS_DIR:-$root/testdata/rngtests}"
marker="$dest/.urdr-commit"
files=(
  mod/rng-validate/test/spectest.xml
  mod/rng-schema/test/compacttest.xml
)

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$commit" ]; then
  echo "RELAX NG test suites already at $commit in $dest"
  exit 0
fi

echo "Fetching RELAX NG test suites at $commit into $dest"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
git -c init.defaultBranch=main -C "$tmp" init -q
# A partial clone: only the blobs of the files checked out are downloaded.
# The checkout fetches them from the promisor remote, which must be a named
# remote: newer git (2.5x, as on the Windows runners) no longer fetches
# missing blobs from a URL given only to `git fetch`.
git -C "$tmp" remote add origin https://github.com/relaxng/jing-trang.git
git -C "$tmp" config remote.origin.promisor true
git -C "$tmp" config remote.origin.partialclonefilter blob:none
git -C "$tmp" -c core.autocrlf=false fetch -q --depth 1 --filter=blob:none origin "$commit"
git -C "$tmp" -c core.autocrlf=false -c gc.auto=0 checkout -q FETCH_HEAD -- "${files[@]}"
rm -rf "$dest"
mkdir -p "$dest"
for f in "${files[@]}"; do
  cp "$tmp/$f" "$dest/"
done
echo "$commit" > "$marker"
echo "Done."
