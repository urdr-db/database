#!/usr/bin/env sh
# Regenerates the golden SVRL reports of TEI's Schematron rules in
# crates/urdr-xml-validate/tests/golden/tei-schematron/ with a reference
# processor: SchXslt 1.10.1 on Saxon-HE 12 (SA-12, docs/testing/tei.md).
#
# Urdr does not use Java; this is run by hand only when TEI's schema
# (pinned by scripts/fetch-tei.sh) changes.
#
# Usage: SAXON_CP=<absolute paths of the Saxon-HE, xmlresolver and SchXslt jars> \
#          scripts/tei-schematron-golden.sh
set -eu

: "${SAXON_CP:?set SAXON_CP to the Saxon-HE, xmlresolver and SchXslt jars}"
root=$(cd "$(dirname "$0")/.." && pwd)
golden="$root/crates/urdr-xml-validate/tests/golden/tei-schematron"
rng="${URDR_TEI_DIR:-$root/testdata/tei}/tei_all.rng"
schxslt=$(printf '%s' "$SAXON_CP" | tr ':' '\n' | grep schxslt | head -n 1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

saxon() { java -cp "$SAXON_CP" net.sf.saxon.Transform "$@"; }

# The Schematron embedded in the grammar, as one schema.
saxon -s:"$rng" -xsl:"$golden/extract-schematron.xsl" -o:"$work/tei.sch"
# Compiled to XSLT by SchXslt.
saxon -s:"$work/tei.sch" -xsl:"jar:file:$schxslt!/xslt/2.0/pipeline-for-svrl.xsl" -o:"$work/tei.xsl"
for doc in "$root/testdata/fixtures/Sermo_de_die_iudicii.xml" "$golden/broken.xml"; do
    name=$(basename "$doc" .xml)
    saxon -s:"$doc" -xsl:"$work/tei.xsl" -o:"$work/$name.svrl"
    # The documents attribute holds a local path; leave it out.
    sed -E 's/ documents="[^"]*"//' "$work/$name.svrl" > "$golden/$name.svrl"
done
