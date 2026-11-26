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

Two outputs match when they are byte for byte the same, or when they are the same after canonicalization: one line per tag, whitespace-only text (indentation) left out, and date-times replaced, since each run writes its own time. Serializers may indent differently, and write an empty tag as `<br/>` or `<br />`, so neither is counted as a difference. The values of `generate-id()` (Saxon's `d123e45`, Urðr's `d1n45`) and the processor's name, which TEI to HTML writes into a comment, are each processor's own and are masked too.

## Findings, November 2026

Measured on a 4-core cloud machine. Lower is better. "First run" is the first measurement, on `main` after the `xsl:key` index (#597); "now" is after #601, #606 and #611.

| Workload | Saxon cold | Saxon warm | Urðr first run | Urðr now | Now / cold |
| --- | --- | --- | --- | --- | --- |
| `odd2odd` | 2.1 s | 0.37 s | 744 s | 5.4 s | 2.6 |
| `odd2relax` | 2.1 s | 0.28 s | 951 s | 3.5 s | 1.7 |
| `tei2html` | 4.6 s | 1.9 s | 272 s | 22.7 s | 4.9 |
| `identity` | 2.0 s | 0.41 s | 7.5 s | 7.4 s | 3.7 |
| `group` | 1.8 s | 0.35 s | over 15 min | 4.0 s | 2.2 |
| `sort` | 2.4 s | 0.93 s | 3.7 s | 3.5 s | 1.5 |
| `keys` | 1.5 s | 0.21 s | 4.0 s | 1.4 s | 0.88 |
| `number` | 1.5 s | 0.37 s | over 15 min | 7.6 s | 5.1 |
| `templates` | 1.4 s | 0.18 s | 2.4 s | 2.1 s | 1.5 |
| `stream` | 1.4 s | 0.19 s | 0.6 s | 0.54 s | 0.38 |

Every output matches Saxon's, apart from `odd2odd`, where the root's `xml:base` is the source's absolute URI in Urðr and empty in Saxon.

What made Urðr slow, and what was fixed:

- `key()` and `fn:id` read the whole document on every call. `xsl:key` tables (#597) and a per-tree ID table now answer from an index, and a key whose patterns name their elements builds its table from those elements only.
- `$s[$i - 1]`, `$s[$t[$j]]`, `$s[last()]`, `subsequence($s, ...)` and `count($s)` read a bound sequence from its start each time, so `xsl:for-each-group group-adjacent` took time in the square of its input. They now go to the position directly, for global variables too, whose values are no longer copied on each reference.
- `map:merge` with `combine` copied each key's values whenever it added one, which made `group-by` quadratic in the size of its largest group.
- `xsl:number` read every node before the numbered one (`level="any"`) or every sibling before it (`"single"`, `"multiple"`) on each call. Each tree, and each parent, now indexes the nodes it counts once. With the default `count` the index is made per element name, when a node of that name is first numbered, instead of for every node of the tree: on the `number` workload it took 1.6 s of 4.7 s, and now takes about 0.2 s. Writing the numbers was generated XQuery that read the format and built a picture for each number, about 40 µs for each `xsl:number`; one built-in function, `urdr:format-numbers`, now does it. `level="single"` and `"multiple"` also tested every ancestor of the node against the `count` and `from` patterns for each number; without `from` the counted nodes are now found from the node upwards, and `"multiple"` keeps the numbers of each ancestor, which takes the transform of the `number` workload from about 2.0 s to 1.25 s.
- Every `xsl:value-of` and `xsl:attribute` made its string with generated XQuery that looked for text nodes among its items and merged them in a windowed loop, about 12 µs for `<xsl:attribute name="class">x</xsl:attribute>`. One built-in function, `urdr:simple-content`, now does it, and content of text only is joined without building its text nodes: TEI to HTML went from about 13 s to 11.5 s. A name of `xsl:element` or `xsl:attribute` worked out at run time is made in one step when it has no prefix.
- In a stylesheet with an `xsl:result-document` anywhere, every element constructor bound its content and filtered it twice, item by item, to let the result documents inside rise to the top: about 40% of the run on a stylesheet of small templates. Elements whose content cannot hold a result document are now built as they are, and the others test their content once for being nodes only. All three TEI workloads have `xsl:result-document`; `odd2relax` went from about 2.0 s to 1.6 s.
- A pattern such as `(constraintSpec|constraintDecl)[p]//sqf:fixes` was tested by selecting every match in the document, for every node tested. It is now tested per alternative, through the node's ancestors.
- Template rules were tried one by one for every node. A mode with many rules naming elements now picks them by the element's name. In such a mode a text node still went through every rule that names no element, in three function calls and nine tests before the built-in rule copied it; it now tries only the rules that can match a text node. The `templates` workload, where two nodes in three are text, went from about 1.56 s to 1.04 s of transform time.
- `preceding` and `preceding-sibling` read the document from its start on every step. They now step backwards one node at a time.

Still open: what remains is the cost of each step in the evaluator (a user function call, a FLWOR clause, a constructed node copied into its parent at each level), not a quadratic path. TEI to HTML, plain copying and numbering spend their time there, and are 4 to 5 times slower than cold Saxon. Urðr beats cold Saxon on keys and streaming, and warm Saxon nowhere yet.
