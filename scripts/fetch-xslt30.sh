#!/usr/bin/env bash
# Downloads the W3C XSLT 3.0 test suite (w3c/xslt30-test) at the pinned
# commit into testdata/xslt30/.
#
# Only catalog.xml, tests/ and the two schemas of the catalog in admin/
# are checked out (about 300 MB); the implementation reports and the other
# admin files are left out. The tests of the catalog itself
# (tests/misc/catalog) validate it against admin/catalog-schema.xsd, which
# imports admin/xml.xsd. The commit lives in
# crates/urdr-qt3-runner/xslt30-commit.txt. Set URDR_XSLT30_DIR to
# download somewhere else. The suite is never committed.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(tr -d '[:space:]' < "$root/crates/urdr-qt3-runner/xslt30-commit.txt")"
dest="${URDR_XSLT30_DIR:-$root/testdata/xslt30}"
marker="$dest/.urdr-commit"

# Checks out the paths given as sparse-checkout patterns on standard
# input, and as arguments for fetch-blobs.sh, into the empty directory $1.
checkout() {
  local into=$1
  shift
  git -c init.defaultBranch=main -C "$into" init -q
  # Patterns go on standard input: Git for Windows' shell would turn
  # arguments starting with / into Windows paths.
  git -C "$into" sparse-checkout set --no-cone --stdin
  # core.autocrlf=false keeps stylesheets byte-identical on Windows.
  git -C "$into" remote add origin https://github.com/w3c/xslt30-test.git
  git -C "$into" -c core.autocrlf=false fetch -q --depth 1 --filter=blob:none origin "$commit"
  bash "$root/scripts/fetch-blobs.sh" "$into" "$@"
  git -C "$into" -c core.autocrlf=false -c advice.detachedHead=false checkout -q FETCH_HEAD
  rm -rf "$into/.git"
}

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$commit" ]; then
  if [ -f "$dest/admin/catalog-schema.xsd" ] && [ -f "$dest/admin/xml.xsd" ]; then
    echo "XSLT 3.0 suite already at $commit in $dest"
    exit 0
  fi
  # A download made before the schemas were part of it, such as one kept
  # in a cache: only they are fetched.
  echo "Adding the catalog schemas at $commit to $dest"
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  checkout "$tmp" admin/catalog-schema.xsd admin/xml.xsd <<'PATTERNS'
/admin/catalog-schema.xsd
/admin/xml.xsd
PATTERNS
  mkdir -p "$dest/admin"
  cp "$tmp/admin/catalog-schema.xsd" "$tmp/admin/xml.xsd" "$dest/admin/"
  echo "Done."
  exit 0
fi

echo "Fetching XSLT 3.0 suite at $commit into $dest"
rm -rf "$dest"
mkdir -p "$dest"
checkout "$dest" catalog.xml tests admin/catalog-schema.xsd admin/xml.xsd <<'PATTERNS'
/catalog.xml
/tests/
/admin/catalog-schema.xsd
/admin/xml.xsd
PATTERNS
echo "$commit" > "$marker"
echo "Done."
