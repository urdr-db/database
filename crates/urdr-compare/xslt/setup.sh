#!/usr/bin/env bash
# Prepares a work folder for compare.py: Saxon-HE, the TEI release and
# Stylesheets, the generated 20 MB documents and the workload stylesheets.
#
#   crates/urdr-compare/xslt/setup.sh WORK
#
# Needs curl, unzip, python3 and a Rust toolchain. See
# docs/testing/xslt-comparison.md.
set -euo pipefail
work=${1:?usage: setup.sh WORK}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
mkdir -p "$work" && work=$(cd "$work" && pwd)
cd "$work"

SAXON=12.5 RESOLVER=5.2.2 TEI=4.9.0 STYLESHEETS=7.58.0
fetch() { [ -f "$2" ] || curl -sSfL -o "$2" "$1"; }
fetch "https://repo1.maven.org/maven2/net/sf/saxon/Saxon-HE/$SAXON/Saxon-HE-$SAXON.jar" "Saxon-HE-$SAXON.jar"
fetch "https://repo1.maven.org/maven2/org/xmlresolver/xmlresolver/$RESOLVER/xmlresolver-$RESOLVER.jar" "xmlresolver-$RESOLVER.jar"
if [ ! -d tei-xsl ]; then
  fetch "https://github.com/TEIC/Stylesheets/releases/download/v$STYLESHEETS/tei-xsl-$STYLESHEETS.zip" stylesheets.zip
  unzip -q stylesheets.zip -d tei-xsl && rm stylesheets.zip
fi
if [ ! -d p5 ]; then
  fetch "https://github.com/TEIC/TEI/releases/download/P5_Release_$TEI/tei-$TEI.zip" p5.zip
  unzip -q p5.zip 'xml/tei/odd/p5subset.xml' 'xml/tei/Exemplars/*' -d p5 && rm p5.zip
fi

rm -rf xsl && cp -r "$here/xsl" xsl
if [ ! -f data/dict-20mb.xml ] || [ ! -f data/tei-corpus-20mb.xml ]; then
  (cd "$repo" && cargo build --release -q -p urdr-bench --bin urdr-datagen)
  "$repo/target/release/urdr-datagen" dict 20MB corpus-dict
  "$repo/target/release/urdr-datagen" tei 20MB corpus-tei
  mkdir -p data
  python3 - <<'PY'
import glob
# One dictionary: the entries of every generated file under one root.
with open('data/dict-20mb.xml', 'w', encoding='utf-8') as out:
    out.write('<?xml version="1.0" encoding="UTF-8"?>\n<dictionary>\n')
    for f in sorted(glob.glob('corpus-dict/*.xml')):
        s = open(f, encoding='utf-8').read()
        out.write(s[s.index('<body>') + 6:s.rindex('</body>')])
    out.write('</dictionary>\n')
# One TEI corpus: every generated TEI document under teiCorpus.
with open('data/tei-corpus-20mb.xml', 'w', encoding='utf-8') as out:
    out.write('<?xml version="1.0" encoding="UTF-8"?>\n<teiCorpus xmlns="http://www.tei-c.org/ns/1.0">\n')
    for f in sorted(glob.glob('corpus-tei/*.xml')):
        s = open(f, encoding='utf-8').read()
        out.write(s[s.index('<TEI '):] + '\n')
    out.write('</teiCorpus>\n')
PY
  rm -rf corpus-dict corpus-tei
fi
(cd "$repo" && cargo build --release -q -p urdr-compare --bin urdr-xslt-run)
echo "ready: python3 $here/compare.py --saxon-cp $work/Saxon-HE-$SAXON.jar:$work/xmlresolver-$RESOLVER.jar --urdr $repo/target/release/urdr-xslt-run --root $work"
