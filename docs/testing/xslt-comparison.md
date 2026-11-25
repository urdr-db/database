# XSLT speed against Saxon-HE (`urdr-xslt-run`, `compare.py`)

This comparison runs the same stylesheets on the same documents with Urðr's XSLT engine (`urdr-xslt`) and with Saxon-HE 12.5, times both, and checks that they write the same output. It shows where Urðr is slower and by how much. It is a tool you run by hand; CI does not run it, because it downloads Java and about 400 MB of TEI releases.

## Two kinds of Saxon time

Saxon runs on the Java virtual machine. Started fresh, it spends about a second starting Java and compiling the stylesheet before any work, and its code runs slowly until Java's just-in-time compiler has optimised the hot parts. After a few runs in the same process it is several times faster. The tool reports both:

- **Saxon cold**: one run in a fresh JVM, timed from start to finish, as a command line, an editor extension or a one-off request would use it.
- **Saxon warm**: the fastest of `--repeat` runs in one JVM (Saxon's `-repeat`), counting only execution. This is Saxon at its best, as a long-running server would use it.

**Urðr** is a fresh `urdr-xslt-run` process each time, from start to finish (compiling, planning, parsing the source, transforming, serializing), the fastest of `--repeat` runs. `urdr-xslt-run` runs the transformation on a thread with the 16 MB stack the server gives queries.

## The workloads

| Name | Stylesheet | Source | What it exercises |
| --- | --- | --- | --- |
| `odd2odd` | TEI Stylesheets `odds/odd2odd.xsl` | TEI Lite ODD, with `p5subset.xml` | Compiling an ODD: `xsl:key`, `fn:id`, large lookups |
| `odd2relax` | TEI Stylesheets `odds/odd2relax.xsl` | Saxon's `odd2odd` output | ODD to RELAX NG |
| `tei2html` | TEI Stylesheets `html/html.xsl` | TEI Lite guidelines (2.6 MB) | Real-world TEI to HTML |
| `identity` | `xsl/identity.xsl` | 20 MB dictionary | Building, copying and writing a tree |
| `group` | `xsl/group.xsl` | 20 MB dictionary | `xsl:for-each-group` by key and by adjacency |
| `sort` | `xsl/sort.xsl` | 20 MB dictionary | `xsl:sort` on strings and numbers |
| `keys` | `xsl/keys.xsl` | 20 MB dictionary | Resolving cross-references with `xsl:key` |
| `number` | `xsl/number.xsl` | 20 MB TEI corpus | `xsl:number` with `level="any"` and `level="multiple"` |
| `templates` | `xsl/templates.xsl` | 20 MB TEI corpus | Many template rules and modes, HTML output |
| `stream` | `xsl/stream.xsl` | 20 MB dictionary | A streamable mode (Saxon-HE does not stream, so it builds the tree) |

The 20 MB documents are the dictionary and TEI corpora of `urdr-datagen` ([benchmarks](benchmarks.md#dictionary-and-tei-corpora)), each joined into one document. The TEI files come from the TEI P5 4.9.0 release and TEI Stylesheets 7.58.0.

## Running it

```sh
crates/urdr-compare/xslt/setup.sh /tmp/xslt-bench        # downloads and generates once
python3 crates/urdr-compare/xslt/compare.py \
  --saxon-cp /tmp/xslt-bench/Saxon-HE-12.5.jar:/tmp/xslt-bench/xmlresolver-5.2.2.jar \
  --urdr target/release/urdr-xslt-run --root /tmp/xslt-bench \
  --repeat 3 --timeout 900 --markdown /tmp/xslt-bench/out/table.md
```

`--only odd2odd,group` runs some workloads. Each line printed has Saxon's cold and warm times, Urðr's best time with its phases, and whether the outputs match. The outputs are in `out/saxon` and `out/urdr` under the root; a `.diff` file is left for each that differs.

To time one transformation, use `urdr-xslt-run` alone:

```sh
target/release/urdr-xslt-run --root DIR --xsl S.xsl --source D.xml --out R.xml name=value
```

It prints the time of each phase as JSON on standard error. `fn:doc` and `fn:unparsed-text` read only files under `--root`.

## Comparing outputs

Two outputs match when they are byte for byte the same, or when they are the same after canonicalization: one line per tag, whitespace-only text (indentation) left out, and date-times replaced, since each run writes its own time. Serializers may indent differently, so that is not counted as a difference.

## Findings, November 2026

Measured on a 4-core cloud machine, after the `xsl:key` index (#597) and the fixes of the pull request that added this tool. Lower is better.

| Workload | Saxon cold | Saxon warm | Urðr before | Urðr after |
| --- | --- | --- | --- | --- |
| `odd2odd` | 2.4 s | 0.36 s | 744 s | 9.8 s |
| `odd2relax` | 2.3 s | 0.27 s | 951 s | 6.1 s |
| `group` | 3.4 s | 0.45 s | over 15 min | 3.6 s |
| `number` | 1.8 s | 0.34 s | over 15 min | 49 s |
| `stream` | 1.5 s | 0.19 s | 0.6 s | 0.6 s |

What made Urðr slow, and what was fixed:

- `key()` and `fn:id` read the whole document on every call. `xsl:key` tables (#597) and a per-tree ID table now answer from an index.
- `$s[$i - 1]`, `$s[$t[$j]]`, `subsequence($s, ...)` and `count($s)` read a bound sequence from its start each time, so `xsl:for-each-group group-adjacent` took time in the square of its input. They now go to the position directly.
- `map:merge` with `combine` copied each key's values whenever it added one, which made `group-by` quadratic in the size of its largest group.
- `xsl:number level="any"` read every node before the numbered one on each call. The nodes it counts are now listed once per tree and searched.
- A pattern such as `(constraintSpec|constraintDecl)[p]//sqf:fixes` was tested by selecting every match in the document, for every node tested. It is now tested per alternative, through the node's ancestors.

Still open: `level="multiple"` counts preceding siblings on each call; a positional predicate on a filtered union in a pattern still searches the whole document; TEI to HTML, plain copying, sorting and keys are 1.5 to 50 times slower than cold Saxon and need profiling.
