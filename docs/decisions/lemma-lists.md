# Lemma word lists from open treebanks, indexed on request

Taken on 24 Nov 2026 by Martin, for work package FT-07.

**Word lists.** The Rust lemmatizer of decision 21 ships with word lists
built from the Universal Dependencies treebanks Czech-CAC and Latin-LLCT
(medieval Latin charters), both CC BY-SA 4.0. They are kept as separate
data files with their credits, and learned ending rules give a lemma for
words not on a list. Only data under a license like this can ship with
the MPL-2.0 server; the lists are smaller than academic ones, so rare
words depend on the ending rules.

Other lists considered: MorfFlex and LemLat (best coverage, but
non-commercial licenses, so Urdr could not ship them), no lists at all
(each project brings its own; nothing works out of the box) and
Wiktionary tables (CC BY-SA, but not reachable from the build
environment).

**Indexing.** Lemmas are opt-in per full-text index: an index definition
turns them on, and every other index keeps its size. Searching without an
index can always use lemmas. Lemma keys are stored as extra terms in the
same postings. Turning lemmas on for all Czech and Latin text was
rejected because indexes would grow by roughly 30 to 60% and the 1 GB
dictionary gate would need retuning; headwords only (as decision 22
planned for Phase 2) was rejected because editions need lemmas in running
text.
