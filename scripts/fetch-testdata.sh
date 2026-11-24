#!/usr/bin/env bash
# Downloads the W3C QT3 test suite at the pinned commit into testdata/qt3/,
# the XML conformance suite into testdata/xmlconf/ (fetch-xmlconf.sh),
# the XSD test suite into testdata/xsdtests/ (fetch-xsdtests.sh), the
# RELAX NG test suites into testdata/rngtests/ (fetch-rngtests.sh), the
# Schematron conformance suite into testdata/schematron/
# (fetch-schematron-tests.sh), TEI's
# tei_all schemas into testdata/tei/ (fetch-tei.sh), the
# XSLT 3.0 test suite into testdata/xslt30/ (fetch-xslt30.sh), the
# XQuery Update Test Suite into testdata/xquts/ (fetch-xquts.sh) and the
# Full Text Test Suite into testdata/xqftts/ (fetch-xqftts.sh).
#
# The commit lives in crates/urdr-qt3-runner/qt3-commit.txt. Set
# URDR_QT3_DIR to download somewhere else. The suite is never committed.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# The XML conformance suite (P0-12), the XSD and RELAX NG test suites and
# the TEI schemas (SA-00), the XSLT 3.0 test suite (X-00), XQUTS (U-00) and
# XQFTTS (FT-06) come along with QT3.
bash "$root/scripts/fetch-xmlconf.sh"
bash "$root/scripts/fetch-xsdtests.sh"
bash "$root/scripts/fetch-rngtests.sh"
bash "$root/scripts/fetch-schematron-tests.sh"
# TEI's schemas come from tei-c.org, outside GitHub: if the site is down,
# CI goes on and the TEI test skips (docs/testing/tei.md).
bash "$root/scripts/fetch-tei.sh" || echo "WARNING: TEI schemas not fetched; the TEI test will skip" >&2
bash "$root/scripts/fetch-xslt30.sh"
bash "$root/scripts/fetch-xquts.sh"
bash "$root/scripts/fetch-xqftts.sh"
commit="$(tr -d '[:space:]' < "$root/crates/urdr-qt3-runner/qt3-commit.txt")"
dest="${URDR_QT3_DIR:-$root/testdata/qt3}"
marker="$dest/.urdr-commit"

if [ -f "$marker" ] && [ "$(tr -d '[:space:]' < "$marker")" = "$commit" ]; then
  echo "QT3 suite already at $commit in $dest"
  exit 0
fi

echo "Fetching QT3 suite at $commit into $dest"
rm -rf "$dest"
mkdir -p "$dest"
# core.autocrlf=false keeps query files byte-identical on Windows.
git -c init.defaultBranch=main -C "$dest" init -q
git -C "$dest" -c core.autocrlf=false fetch -q --depth 1 https://github.com/w3c/qt3tests.git "$commit"
git -C "$dest" -c core.autocrlf=false -c advice.detachedHead=false checkout -q FETCH_HEAD
rm -rf "$dest/.git"
echo "$commit" > "$marker"
echo "Done."
