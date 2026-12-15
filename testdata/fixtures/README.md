# Real-data fixtures

Small, real documents from the projects Urdr is built for. Tests and benchmarks use them to check that Urdr stores real XML exactly as given (invariant 21) and that documents in different namespaces live side by side (invariant 22).

The files are committed byte for byte as received. Do not reformat, re-indent or "fix" them: their quirks (processing instructions before the root, mixed content, `xsi:` attributes, no-namespace TEI-like elements) are what the tests are about.

| File | What it is | Source and license |
| --- | --- | --- |
| `haller1_0001-0017.xml` | Entries 1 to 17 of a Czech thesaurus (Haller), as served by najdislovo.cz. Root `TEI` in **no namespace**, `xml-stylesheet` PI, `xsi:noNamespaceSchemaLocation`, nested `lemma`/`usg`/`example` mixed content. | Included with the permission of the project maintainer as test data for Urdr, including publication in this public repository (confirmed December 2026). Not licensed for other reuse. |
| `Sermo_de_die_iudicii.xml` | TEI P5 edition of the Latin *Sermo de die iudicii* (Prague, National Library, I F 37, ff. 46v–48r), in the TEI namespace, with two `xml-model` PIs and `xml:lang` on Latin, Czech and English text. | Lucie Doležalová, Magda Králová, Michal Dragoun (eds.); encoded by Jan Šmejkal; XML edited by Karel Pacovský. Faculty of Arts, Prague, 2024. [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Unmodified. |

## Use

- Round-trip tests: store, read back, compare as canonical XML.
- Mixed-namespace tests: load both files into one database and query `TEI` in each namespace separately.
- Benchmarks: seed data for the dictionary and TEI workloads in `docs/benchmarks.md`. Larger data sets are generated from these shapes, not committed.
