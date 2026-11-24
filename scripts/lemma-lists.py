#!/usr/bin/env python3
"""Builds the Czech and Latin lemma lists of full-text search (FT-07).

Reads Universal Dependencies treebanks under CC BY-SA 4.0 (decision
`lemma-lists`) and writes, per language, every lemma with the word forms
the treebanks give it, one `lemma<TAB>form form …` line per lemma, in
lower case, sorted, and a test list
of `form<TAB>lemma<TAB>count` from the treebanks' held-out test parts,
one file per treebank, which the lemmatizer is measured on.

    scripts/lemma-lists.py DIR

DIR holds the `.conllu` files, fetched with `scripts/fetch-lemma-data.sh DIR`.
Output goes to `crates/urdr-fulltext-core/data/lemma/`.
"""
import os
from collections import Counter
import sys
import unicodedata

TRAIN = {
    "cs": ["cs_cac-ud-train", "cs_cac-ud-dev", "cs_cltt-ud-train", "cs_cltt-ud-dev",
           "cs_poetry-ud-test"],
    "la": ["la_llct-ud-train", "la_llct-ud-dev", "la_circse-ud-train", "la_circse-ud-dev"],
}
TEST = {
    "cs": ["cs_cac-ud-test", "cs_pud-ud-test"],
    "la": ["la_llct-ud-test", "la_circse-ud-test"],
}
# Parts of speech whose words have no lemma worth searching.
SKIP = {"PUNCT", "NUM", "SYM", "X"}


def words(path):
    for line in open(path, encoding="utf-8"):
        if not line.strip() or line.startswith("#"):
            continue
        c = line.rstrip("\n").split("\t")
        if "-" in c[0] or "." in c[0] or c[3] in SKIP:
            continue
        form = unicodedata.normalize("NFC", c[1]).lower()
        lemma = unicodedata.normalize("NFC", c[2]).lower()
        if not form.isalpha() or not lemma.isalpha():
            continue
        yield form, lemma


def main():
    src = sys.argv[1]
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out = os.path.join(root, "crates/urdr-fulltext-core/data/lemma")
    os.makedirs(out, exist_ok=True)
    for lang in TRAIN:
        pairs = set()
        for name in TRAIN[lang]:
            pairs.update(words(os.path.join(src, name + ".conllu")))
        forms = {}
        for form, lemma in pairs:
            forms.setdefault(lemma, set()).add(form)
        with open(os.path.join(out, lang + ".tsv"), "w", encoding="utf-8", newline="\n") as f:
            for lemma in sorted(forms):
                f.write(lemma + "\t" + " ".join(sorted(forms[lemma])) + "\n")
        # The tokens of each test part, with how often each pair occurs:
        # common words count as often as running text has them.
        for name in TEST[lang]:
            test = Counter(words(os.path.join(src, name + ".conllu")))
            short = name.split("-")[0].replace("_", "-")
            with open(os.path.join(out, short + "-test.tsv"), "w", encoding="utf-8", newline="\n") as f:
                for (form, lemma), n in sorted(test.items()):
                    f.write(f"{form}\t{lemma}\t{n}\n")
            print(" ", short, sum(test.values()), "test tokens,", len(test), "test pairs")
        print(lang, len(pairs), "pairs")


if __name__ == "__main__":
    main()
