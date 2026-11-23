# TEI schemas (`urdr-xml-validate`)

TEI P5's `tei_all` is the schema most TEI editions name in their `xml-model` processing instructions. It measures the RELAX NG validator on a real, large schema (`docs/work-packages/schema.md`, package SA-11): about 600 elements, written in both RELAX NG syntaxes.

## Getting the schemas

```sh
scripts/fetch-tei.sh     # or scripts/fetch-testdata.sh, which fetches every suite
```

This downloads `tei_all.rng` (XML syntax) and `tei_all.rnc` (compact syntax) of the TEI P5 release named in `crates/urdr-xml-validate/tei-version.txt` from the TEI Consortium's archive of releases (`https://www.tei-c.org/Vault/P5/<version>/`) into `testdata/tei/` (ignored by git), and checks each file against the SHA-256 in `crates/urdr-xml-validate/tei-sha256.txt`. A file whose hash differs is rejected and its actual hash printed. Set `URDR_TEI_DIR` to keep the schemas elsewhere; the test reads the same variable. TEI material is available under CC BY 3.0 and the BSD 2-Clause licence.

The schemas come from outside GitHub. So that an outage of tei-c.org does not stop every pull request, `fetch-testdata.sh` goes on without them, and the test prints `SKIPPED: TEI schemas not found …` and passes, in CI too.

## The test

`crates/urdr-xml-validate/tests/tei.rs` loads both schemas and validates `testdata/fixtures/Sermo_de_die_iudicii.xml`, which names `tei_all` in its `xml-model` processing instructions:

- both syntaxes must give the same verdict and the same errors, for the fixture and for a broken document;
- the fixture must be valid;
- once the schema is loaded, validating the fixture must take under 100 ms (the fastest of five runs).

```sh
cargo test -p urdr-xml-validate --test tei -- --nocapture
```

In a release build, `tei_all.rng` of TEI P5 4.12.0 loads in about 0.25 seconds and validates the fixture in under 1 ms.

## TEI's Schematron rules

`tei_all.rng` also carries TEI's Schematron rules. Two more tests in `tei.rs` run them with the query engine's XPath (package SA-12):

- the fixture passes them, and a broken document gets the three messages it should;
- for the fixture and for `tests/golden/tei-schematron/broken.xml`, Urdr's SVRL lists the same active patterns, fired rules and messages, in the same order, as the golden reports in `tests/golden/tei-schematron/`. Namespace declarations, formatting and metadata may differ.

The golden reports come from a reference processor, SchXslt 1.10.1 on Saxon-HE 12.5, and are committed. Urdr, its tests and CI do not need Java. When the pinned TEI release changes, regenerate them by hand:

```sh
SAXON_CP=/abs/Saxon-HE-12.5.jar:/abs/xmlresolver-5.2.2.jar:/abs/xmlresolver-5.2.2-data.jar:/abs/schxslt-1.10.1.jar \
  scripts/tei-schematron-golden.sh
```

The script pulls the embedded rules out of the grammar with `tests/golden/tei-schematron/extract-schematron.xsl`, the same elements `schematron::load_embedded` reads, has SchXslt compile them, runs the result on both documents, and drops the `documents` attribute, which holds a local path.
