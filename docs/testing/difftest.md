# Answer check against BaseX and eXist-db (`urdr-difftest`)

`urdr-difftest` runs the same queries on the same documents in Urdr and in two established XML databases, BaseX and eXist-db, and reports every query where Urdr's answer differs. It implements work package P1-32.

The idea is the same as checking your homework against two classmates: when both of them got the same answer and you did not, you are probably the one who is wrong. When they disagree with each other, the report says so and does not blame Urdr.

It checks answers, not speed. It is run by hand, not in CI, because it needs Java and Docker.

## Running it

```sh
scripts/difftest-refs.sh   # downloads BaseX 13.0, starts eXist-db 6.4.1 in Docker
cargo run --release -p urdr-difftest -- \
  --basex target/difftest/refs/basex-13.0.jar --exist http://localhost:8080
docker stop urdr-difftest-exist
```

Either reference can be left out (`--basex` only, or `--exist` only). Other options:

| Option | Default | Meaning |
| --- | --- | --- |
| `--generated <n>` | 2 | Generated files per corpus, next to each fixture |
| `--only <text>` | all | Run only queries whose name contains the text |
| `--json <file>` | none | Also write every result as JSON |
| `--exist-user`, `--exist-password` | `admin`, empty | eXist-db login (the Docker image's defaults) |
| `--work <dir>` | `target/difftest` | Where Urdr's database and BaseX's files go |
| `--timeout-ms <ms>` | 30000 | Time limit per query in Urdr |

The exit status is 0 when nothing points at an Urdr bug, 1 when something does, and 2 when a processor could not run.

## What it does

1. **Documents.** The dictionary fixture (`haller1_0001-0017.xml`) and the TEI fixture (`Sermo_de_die_iudicii.xml`), each with `--generated` files from the P1-30 generators.
2. **Queries.** `crates/urdr-difftest/queries/dict.xq` runs on every dictionary document and `queries/tei.xq` on every TEI document, each with the document as the context item. In those files, each query starts with a line `(:: name ::)`.
3. **Urdr** runs in process through `urdr-engine`, with a fresh database.
4. **BaseX** runs once as `java -cp basex.jar org.basex.BaseX` with `drivers/basex.xq`, which evaluates every query with `xquery:eval` and prints the results as JSON.
5. **eXist-db** gets the documents through its REST API in `/db/urdr-difftest` (replaced on each run). `drivers/exist.xq` then evaluates every query with `util:eval-with-context`.
6. **Comparison.** Atomic values compare by string value. Nodes compare after canonicalization, which removes differences that do not change the node: attribute order, `<a/>` against `<a></a>`, repeated namespace declarations, and escaping. Errors compare as "an error" without the code, because eXist-db reports Java exception names instead of W3C codes.

## Reading the report

Each query run on each document gets one verdict:

| Verdict | Meaning |
| --- | --- |
| agree | Urdr matches every reference |
| Urdr differs | The references agree and Urdr gives a different answer. This is probably an Urdr bug |
| not in Urdr yet | The references agree and Urdr reports `urdr:NIMP0001` |
| Urdr fails | The references agree on a result and Urdr fails with another error |
| references disagree | BaseX and eXist-db give different answers, so there is no single expected one |

The report lists the totals, then one line per query, then details (Urdr's and each reference's answer, and the first difference) for every query that differs, fails or splits the references.

On 19 Nov 2026, with the function library (P1-05) not merged yet, all 23 path-only queries agree on all six documents. Queries that call functions report "not in Urdr yet". One query, `entry-number-text`, splits the references: eXist-db 6.4.1 returns nothing where BaseX returns `"2."`.

## Writing queries

- Return atomic values or elements. Lone attribute nodes serialize differently from processor to processor.
- Generated documents contain made-up words. Look values up by position, or by values read from the same document, not by fixed words.
- TEI queries need the namespace (`declare default element namespace "http://www.tei-c.org/ns/1.0";` or `*:name`).
- Keep the path-only queries at the end of each file. Urdr can already run them, so they show progress while functions are missing.
