#!/bin/sh
# Fetches the Universal Dependencies treebanks the lemma lists of
# full-text search are built from (FT-07, decision `lemma-lists`), all
# under CC BY-SA 4.0, into DIR. Then run `scripts/lemma-lists.py DIR`.
set -eu
dir=${1:?usage: fetch-lemma-data.sh DIR}
mkdir -p "$dir"
fetch() {
  curl -sSfL -o "$dir/$2.conllu" \
    "https://raw.githubusercontent.com/UniversalDependencies/UD_$1/master/$2.conllu"
}
for part in train dev test; do
  fetch Czech-CAC "cs_cac-ud-$part"
  fetch Czech-CLTT "cs_cltt-ud-$part"
  fetch Latin-LLCT "la_llct-ud-$part"
  fetch Latin-CIRCSE "la_circse-ud-$part"
done
fetch Czech-PUD cs_pud-ud-test
fetch Czech-Poetry cs_poetry-ud-test
