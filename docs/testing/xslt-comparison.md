# XSLT speed against Saxon-HE (`urdr-xslt-run`, `compare.py`)

This comparison runs the same stylesheets on the same documents with Urðr's XSLT engine (`urdr-xslt`) and with Saxon-HE 12.5, times both, and checks that they write the same output. It shows where Urðr is slower and by how much. It is a tool you run by hand; CI does not run it, because it downloads Java and about 400 MB of TEI releases.

## Two kinds of Saxon time

Saxon runs on the Java virtual machine. Started fresh, it spends about a second starting Java and compiling the stylesheet before any work, and its code runs slowly until Java's just-in-time compiler has optimised the hot parts. After a few runs in the same process it is several times faster. The tool reports both:

- **Saxon cold**: one run in a fresh JVM, timed from start to finish, as a command line, an editor extension or a one-off request would use it.
- **Saxon warm**: the fastest of `--repeat` runs in one JVM (Saxon's `-repeat`), counting only execution. This is Saxon at its best, as a long-running server would use it.

**Urðr** is a fresh `urdr-xslt-run` process each time, from start to finish (compiling, planning, parsing the source, transforming, serializing), the fastest of `--repeat` runs. `urdr-xslt-run` runs the transformation on a thread with the 16 MB stack the server gives queries. On Linux it allocates with mimalloc, as the server does (decision [`memory-allocator`](../decisions/memory-allocator.md)), so a time measured here is the time the transformation takes in the server; with the system allocator `tei2html` takes about 6% longer.

With `--again N` the tool also measures **the same transformation again**, as a server that is asked for it many times runs it. Each side runs N times in one process: Saxon with `-repeat:N`, Urðr with `urdr-xslt-run --repeat N`, which keeps the compiled stylesheet and its plan between the runs as the server does (decision [`stylesheet-cache`](../decisions/stylesheet-cache.md)). Each run still reads the stylesheet's texts, to see that they are unchanged, parses the source, transforms and serializes. The number reported is the fastest run after the first. For Saxon it differs from "warm" only in the number of runs: ten runs give Java's compiler more time than three.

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

`--only odd2odd,group` runs some workloads, and `--again 10` adds the ten runs in one process on each side. Each line printed has Saxon's cold and warm times, Urðr's best time with its phases, and whether the outputs match. The outputs are in `out/saxon` and `out/urdr` under the root; a `.diff` file is left for each that differs.

To time one transformation, use `urdr-xslt-run` alone:

```sh
target/release/urdr-xslt-run --root DIR --xsl S.xsl --source D.xml --out R.xml name=value
```

It prints the time of each phase as JSON on standard error. With `--repeat N` it runs N times in the one process and prints a line for each run; from the second run on, `compile_ms` is the time to read the stylesheet's texts and find them unchanged, and `prepare_ms` the time to look the plan up. `fn:doc` and `fn:unparsed-text` read only files under `--root`.

A transformation takes the machine's cores, at most four, as the server gives one (decision [`query-cores`](../decisions/query-cores.md)). `--cores N` says another number, `--cores 0` is one thread with no loop divided, and `compare.py --cores N` passes that on. Each JSON line names the number as `cores`, so a measurement says which one it is. The output is the same for every N; with 0 only the names `fn:generate-id` gives nodes made inside a loop differ, which the comparison of outputs ignores. Saxon-HE evaluates a transformation on one thread.

## Comparing outputs

Two outputs match when they are byte for byte the same, or when they are the same after canonicalization: one line per tag, whitespace-only text (indentation) left out, and date-times replaced, since each run writes its own time. Serializers may indent differently, and write an empty tag as `<br/>` or `<br />`, so neither is counted as a difference. The values of `generate-id()` (Saxon's `d123e45`, Urðr's `d1n45`) and the processor's name, which TEI to HTML writes into a comment, are each processor's own and are masked too.

## Findings, November 2026

Measured on a 4-core cloud machine. Lower is better. "First run" is the first measurement, on `main` after the `xsl:key` index (#597). The other columns are one run of 28 November 2026, on `main` with the default of four threads for a transformation (#796), with `--repeat 5` and no `--cores`: what a user of this machine gets who sets nothing. Saxon was measured again with Urðr, since the machine is not the same from day to day, or from hour to hour: its timings drift by a tenth to a fifth within a day, on both sides, so a difference of a tenth between two columns says little. "One thread" is the same column as it was measured on 27 November, on `main` with #762, before the evaluator could divide a loop.

| Workload | Saxon cold | Saxon warm | Urðr first run | Urðr now | Now / cold | Now / warm | One thread, 27 November |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `odd2odd` | 3.1 s | 0.30 s | 744 s | 0.73 s | 0.23 | 2.5 | 0.84 s |
| `odd2relax` | 2.5 s | 0.28 s | 951 s | 0.48 s | 0.20 | 1.7 | 0.63 s |
| `tei2html` | 5.7 s | 2.1 s | 272 s | 2.05 s | 0.36 | 0.98 | 5.1 s |
| `identity` | 1.9 s | 0.41 s | 7.5 s | 0.64 s | 0.33 | 1.6 | 0.71 s |
| `group` | 2.1 s | 0.31 s | over 15 min | 0.80 s | 0.38 | 2.6 | 1.25 s |
| `sort` | 2.4 s | 0.80 s | 3.7 s | 1.17 s | 0.49 | 1.5 | 1.35 s |
| `keys` | 1.7 s | 0.23 s | 4.0 s | 0.26 s | 0.15 | 1.1 | 0.35 s |
| `number` | 1.7 s | 0.34 s | over 15 min | 0.34 s | 0.20 | 0.99 | 0.62 s |
| `templates` | 1.4 s | 0.19 s | 2.4 s | 0.22 s | 0.15 | 1.1 | 0.32 s |
| `stream` | 1.5 s | 0.12 s | 0.6 s | 0.18 s | 0.12 | 1.5 | 0.26 s |

Every output matches Saxon's, apart from `odd2odd`, where the root's `xml:base` is the source's absolute URI in Urðr and empty in Saxon. A first run of Urðr takes half of cold Saxon's time or less on every workload, and a third of it for TEI to HTML, which took seven eighths the day before. Not all of the step from the last column is the threads: `identity`, `sort` and `stream` stay on one thread and are faster too, by what changed on `main` between the two days and by the machine, which was unsteady on the 27th.

### The same transformation again

The table above is the first run of a process. A server runs the same stylesheet many times, and there Saxon is at its best: BaseX and eXist-db both hand XSLT to Saxon inside a Java process that stays up. Measured in the same run of 28 November 2026 (`main` with #796, four threads by default), 25 runs in one process on each side (`--again 25`), the fastest run after the first; the median run was 10 to 26% above the fastest for Urðr and 15 to 50% for Saxon. "Before" is Urðr's fastest of 25 runs on 27 November, on `main` with #762 and on one thread:

| Workload | Saxon again | Urðr again | Urðr / Saxon | Urðr: parse, transform, serialize | Before |
| --- | --- | --- | --- | --- | --- |
| `odd2odd` | 0.28 s | 0.70 s | 2.5 | 0.00, 0.69, 0.01 s | 0.77 s |
| `odd2relax` | 0.15 s | 0.35 s | 2.2 | 0.01, 0.33, 0.00 s | 0.51 s |
| `tei2html` | 1.80 s | 1.62 s | 0.90 | 0.02, 1.56, 0.03 s | 4.3 s |
| `identity` | 0.40 s | 0.53 s | 1.3 | 0.15, 0.16, 0.22 s | 0.57 s |
| `group` | 0.35 s | 0.76 s | 2.2 | 0.13, 0.63, 0.00 s | 0.96 s |
| `sort` | 0.70 s | 1.16 s | 1.6 | 0.20, 0.89, 0.06 s | 1.48 s |
| `keys` | 0.12 s | 0.23 s | 1.8 | 0.14, 0.09, 0.00 s | 0.27 s |
| `number` | 0.29 s | 0.29 s | 1.0 | 0.05, 0.22, 0.01 s | 0.46 s |
| `templates` | 0.17 s | 0.19 s | 1.1 | 0.05, 0.07, 0.07 s | 0.24 s |
| `stream` | 0.09 s | 0.13 s | 1.4 | 0.13, 0.00, 0.00 s | 0.18 s |

Urðr is ahead of Saxon at its best on TEI to HTML, level on `number`, and takes 1.1 to 2.5 times as long on the other eight. On one thread it took 1.3 to 3.2 times as long on 27 November, 1.6 to 4.2 times the day before that, and two to six times as long before the changes since #740: the cheaper reading of the source, the shortcuts for keys and rule choice (#748, #749, #750) and the evaluator's prepared steps (function bodies in #755, then `try`, `typeswitch`, maps and document nodes in #758, the frames of nested calls in #760, and paths, predicates and global variables in #762, which took TEI to HTML from 6.0 s to 4.3 s). The kept stylesheet does its part: reading the texts again and finding the plan takes under a millisecond, where compiling and planning take 0.06 to 0.2 s for the TEI stylesheets. The threads then took TEI to HTML from 3.8 s to 1.6 s, and `odd2relax` and `number` down by a fifth to a third ([below](#on-several-cores)). What is left is the run itself. Saxon reads the 20 MB source, builds its tree and runs `stream` in 0.09 s, where Urðr needs 0.13 s to read it, and on the stylesheets with many expressions (`odd2odd`, `odd2relax`, `group`, TEI to HTML) Java's compiler turns Saxon's evaluation into machine code where Urðr interprets a plan step by step. Threads make up for that only where a stylesheet's loops have many turns that do not need each other, which `odd2odd` and `group` lack.

### On several cores

Since #770 the evaluator can run the turns of a loop on several threads (decision [`query-cores`](../decisions/query-cores.md)), and values count their holders per thread (decision [`values-per-thread`](../decisions/values-per-thread.md)). The server and `urdr-xslt-run` now give a transformation the machine's cores, at most four, unless told a number, and the tables above are measured that way. This is what each number of threads gives, measured on 28 November 2026 on `main` with #792, on the same machine with four cores, two hours before the tables above. Where a number differs from them it is the machine and not the code: `odd2odd` on four threads is 0.59 s here and 0.70 s above, and was 0.58 s again right after, the same on the builds before and after #796 when they ran in turn. Saxon-HE evaluates a transformation on one thread.

The same transformation again, the fastest run after the first. Saxon and "four threads" are 25 runs in one process each (`compare.py --again 25 --cores 4`); "one thread" and "two threads" are the fastest of four processes of eight runs, the settings taken in turn. "Processor" is the processor time of a process of eight runs on four threads against the same on one:

| Workload | Saxon again | Urðr, one thread | two threads | four threads | Four / Saxon | Processor, four / one |
| --- | --- | --- | --- | --- | --- | --- |
| `odd2odd` | 0.25 s | 0.57 s | 0.59 s | 0.59 s | 2.4 | 1.4 |
| `odd2relax` | 0.16 s | 0.45 s | 0.40 s | 0.32 s | 1.9 | 1.5 |
| `tei2html` | 1.87 s | 3.78 s | 2.46 s | 1.61 s | 0.86 | 1.4 |
| `identity` | 0.41 s | 0.58 s | 0.56 s | 0.55 s | 1.3 | 1.0 |
| `group` | 0.33 s | 0.78 s | 0.76 s | 0.71 s | 2.2 | 1.2 |
| `sort` | 0.79 s | 1.00 s | 1.07 s | 1.03 s | 1.3 | 1.1 |
| `keys` | 0.15 s | 0.19 s | 0.22 s | 0.20 s | 1.35 | 1.5 |
| `number` | 0.30 s | 0.39 s | 0.42 s | 0.31 s | 1.0 | 2.0 |
| `templates` | 0.16 s | 0.21 s | 0.20 s | 0.19 s | 1.1 | 1.6 |
| `stream` | 0.10 s | 0.15 s | 0.13 s | 0.16 s | 1.6 | 1.0 |

On four threads TEI to HTML takes 1.6 s where Saxon takes 1.9 s, the first workload on which Urðr is ahead of Saxon at its best; its first run in a fresh process takes 1.8 s against Saxon's 5.3 s. `number` is level with Saxon, `templates` within a seventh. The transformation itself, without reading the source and writing the result, takes 3.7 s, 2.4 s and 1.5 s on one, two and four threads for TEI to HTML, 0.33 s, 0.34 s and 0.25 s for `number`, and 0.10 s, 0.09 s and 0.06 s for `templates`. `odd2odd` and `group` gain little: most of their time is one loop of a few long turns, or work that the turns of a loop cannot share. `identity`, `sort` and `stream` are level on any number: reading and writing 20 MB is most of their time, a streamed transformation stays on one thread, and one sort is not divided. `keys` is the one workload that is slower with threads than without, by about a hundredth of a second.

The outputs are the same byte for byte on one, two and four threads on all ten workloads. A run without the option differs from them only in the names `generate-id()` gives nodes made inside a loop.

The threads are not free: four of them use up to twice the processor time of one for the same work (`number`), and 1.4 times for the TEI stylesheets. For one user that buys time. For a server with many requests at once it is what the count of threads all queries share has to keep in check.

### Inside the database

The tables above transform a file. A database transforms a document it has stored, and there the source is not parsed at all: Urðr reads the stored document, or takes it from the trees it keeps between requests (decision [`document-cache`](../decisions/document-cache.md), #753), and BaseX reads its own stored nodes and hands them to Saxon. Measured by hand on 28 November 2026 on `main` with #796, the server giving a transformation four threads as it does by default on this machine, not by `compare.py`: the stylesheets and the 20 MB documents stored in a database of a local Urðr server and asked for with `POST /v1/transform` over HTTPS, nine requests, the median after the first two; and the same documents in BaseX 13.1 with Saxon-HE 12.5 on its class path, `xslt:transform-text(db:get(...), $xsl, map{}, map{'cache': true()})` twelve times in one Java process, the median after the first four. "Before" is Urðr's median on 27 November, on `main` with #762 and on one thread. A difference of a tenth between two medians says little on this machine: the fastest request was 0.73 s against 0.72 s for `group` and 1.04 s against 1.17 s for `sort`.

| Workload | Urðr | BaseX with Saxon | Urðr / BaseX | Before |
| --- | --- | --- | --- | --- |
| `templates` | 0.19 s | 0.70 s | 0.27 | 0.33 s |
| `number` | 0.29 s | 0.92 s | 0.32 | 0.56 s |
| `identity` | 0.71 s | 0.95 s | 0.75 | 0.81 s |
| `keys` | 0.11 s | 0.68 s | 0.16 | 0.11 s |
| `group` | 0.81 s | 0.81 s | 1.0 | 1.00 s |
| `sort` | 1.28 s | 1.29 s | 0.99 | 1.58 s |
| `tei2html` | 1.86 s | 2.08 s | 0.90 | 5.0 s |

The outputs are the same after canonicalization; in TEI to HTML one comment differs, the stylesheets' version, which the run in BaseX writes as 0.0.0 and Urðr as 7.58.0. Urðr is ahead on the four workloads where reading and writing the document is most of the work; its `xsl:key` index over a stored document is built by reading the document's node list (#754). On TEI to HTML it is ahead by a tenth, where it took 2.4 times as long on one thread: the stylesheet's templates run on four threads. Grouping and sorting, which were a tenth and a fifth behind, are level; they stay on one thread, so what they gained is not the threads but what changed on `main` since #762, or the machine, which was unsteady on the 27th.

What made Urðr slow, and what was fixed:

- `key()` and `fn:id` read the whole document on every call. `xsl:key` tables (#597) and a per-tree ID table now answer from an index, and a key whose patterns name their elements or attributes builds its table from those nodes only (for a key on one attribute of the 20 MB dictionary, 0.28 s instead of 0.83 s).
- With `xsl:strip-space` or `xsl:preserve-space`, every element of a source document was tested against every rule to decide whether its whitespace text is kept. The answer is now remembered for each element name: 1.4% of the TEI to HTML run.
- `$s[$i - 1]`, `$s[$t[$j]]`, `$s[last()]`, `subsequence($s, ...)` and `count($s)` read a bound sequence from its start each time, so `xsl:for-each-group group-adjacent` took time in the square of its input. They now go to the position directly, for global variables too, whose values are no longer copied on each reference.
- `map:merge` with `combine` copied each key's values whenever it added one, which made `group-by` quadratic in the size of its largest group.
- `xsl:for-each-group` found its groups with generated XQuery: an array and a nested loop for the keys of each item, `fn:distinct-values`, a map entry for every key of every item, and each member of a group read by its position. Two built-in functions, `urdr:group-by` and `urdr:group-adjacent`, now find the groups in one pass, and the keys are computed with the population as the focus: the `group` workload runs 13.5 thousand million instructions instead of 24.5, and its transformation takes about 1.8 s instead of 4.2 s. What is left is reading the source (5 thousand million) and the stylesheet's own key expressions.
- The built-in rule of `on-no-match="shallow-copy"` applied templates to every node, about 30 thousand instructions for each element copied. An element in which no rule of the mode can match is now copied whole: the `identity` workload, whose mode has no rules, runs 10.5 thousand million instructions instead of 26.0, and its transformation takes about 0.6 s instead of 3.7 s. A mode with a rule for other nodes than named elements (`text()`, `@*`, `*`), and the elements that do hold a matched element, are still copied node by node.
- `xsl:number` read every node before the numbered one (`level="any"`) or every sibling before it (`"single"`, `"multiple"`) on each call. Each tree, and each parent, now indexes the nodes it counts once. With the default `count` the index is made per element name, when a node of that name is first numbered, instead of for every node of the tree: on the `number` workload it took 1.6 s of 4.7 s, and now takes about 0.2 s. Writing the numbers was generated XQuery that read the format and built a picture for each number, about 40 µs for each `xsl:number`; one built-in function, `urdr:format-numbers`, now does it. `level="single"` and `"multiple"` also tested every ancestor of the node against the `count` and `from` patterns for each number; without `from` the counted nodes are now found from the node upwards, and `"multiple"` keeps the numbers of each ancestor, which takes the transform of the `number` workload from about 2.0 s to 1.25 s.
- Every `xsl:value-of` and `xsl:attribute` made its string with generated XQuery that looked for text nodes among its items and merged them in a windowed loop, about 12 µs for `<xsl:attribute name="class">x</xsl:attribute>`. One built-in function, `urdr:simple-content`, now does it, and content of text only is joined without building its text nodes: TEI to HTML went from about 13 s to 11.5 s. A name of `xsl:element` or `xsl:attribute` worked out at run time is made in one step when it has no prefix.
- In a stylesheet with an `xsl:result-document` anywhere, every element constructor bound its content and filtered it twice, item by item, to let the result documents inside rise to the top: about 40% of the run on a stylesheet of small templates. Elements whose content cannot hold a result document are now built as they are, and the others test their content once for being nodes only. All three TEI workloads have `xsl:result-document`; `odd2relax` went from about 2.0 s to 1.6 s.
- A pattern such as `(constraintSpec|constraintDecl)[p]//sqf:fixes` was tested by selecting every match in the document, for every node tested. It is now tested per alternative, through the node's ancestors.
- Template rules were tried one by one for every node. A mode with many rules naming elements now picks them by the element's name. In such a mode a text node still went through every rule that names no element, in three function calls and nine tests before the built-in rule copied it; it now tries only the rules that can match a text node. The `templates` workload, where two nodes in three are text, went from about 1.56 s to 1.04 s of transform time.
- `preceding` and `preceding-sibling` read the document from its start on every step. They now step backwards one node at a time.
- A node a template made was built as a tree of its own and copied into its parent, once for each template and each element on the way up, and the whole result once more into the result tree. A constructor now builds its content in place: through conditions and loops, the calls of the functions templates are compiled to, `xsl:copy` and the document nodes of variables, up to the document node of the result (#689, #692, #696, #699, #700, #705). With the evaluator's own stages ([benchmarks](benchmarks.md)), the identity transformation went from about 7.4 s to 4.2 s and `templates` from 2.1 s to 0.84 s.
- The markers of `xsl:result-document` kept a stylesheet that has one out of all that: the content of each element was still computed first, to take the markers out. The engine now lets a marker rise out of an element as it builds it (#711): TEI to HTML went from 11.5 s to 9.45 s of transform time.
- Writing the result took a third of the `identity` run: every text node and attribute value was copied and then written character by character, every element asked the tree for its in-scope namespaces (a walk to the root), and its name and what indentation and HTML need to know about it were worked out whether or not they were used. Values are now written in runs from the tree's own strings, and an element that declares no namespaces and is named like its parent takes the parent's scope: 1.3 thousand million instructions instead of 3.5 for the 20 MB result, and the same output.
- Reading a source document took 5 of the 8.3 thousand million instructions of `identity`. The parser read through a buffered reader behind two layers of indirection and copied every tag and text into a buffer and then into an owned event, checked each character of text one at a time, and kept a copy of every start tag's name; the tree builder copied a name's three parts to look it up and gave away its text buffer with every text node, and the whitespace-stripping loop copied all text once more. A document held in memory is now read where it lies (`Parser::from_bytes`), and each of those copies and checks is gone or cheaper: reading the source takes 3.4 thousand million instructions and the `identity` run 6.5.
- In the content of a variable every call of a template made a new tunnel map, to say that the templates run in temporary output state: a `map:remove`, a `map:merge` and a map constructor for each call, 122 thousand times each in TEI to HTML, although the map nearly always said so already. Such a map is now passed on as it is (1.8% of the run). An error asked the stylesheet's text for its line by counting the line ends from the start of the module, also when `xsl:try` or a pattern then caught the error, 1,700 times in that run; each module's lines are now found once (0.7%).
- The parser gave the tree builder each text and tag as an owned event: a copy of every text, two copies of every element name, and a queue in between. It now hands them over where it has them (`Parser::read`, `Handler`), the reader of source documents strips whitespace on the way, and both keep the names they met last at hand instead of hashing every name: reading the 20 MB dictionary takes 2.65 thousand million instructions instead of 3.5. The table of a tree's nodes doubled as it filled, which left 94 MB of it touched and unused; it now makes room once for the rest of the document, and the source tree takes 180 MB instead of 276. On this machine the time the system spends handing out memory is between a tenth and a half of a run on a 20 MB source, from one run to the next.
- Each text was checked three times (for characters XML does not allow, for `]]>`, for a line end to normalize) and each tag was split into its name and attributes one character at a time, with a list for the attributes. Text that needs none of that is now found in one pass over its bytes, a tag that is only a name is taken as it is, and a name is checked against a table of bytes; asking an element for its namespaces in scope no longer makes strings for the `xml` prefix. Reading the 20 MB dictionary takes 2.34 thousand million instructions instead of 2.65, and the `identity` run 4.75.
- Every text node and attribute of a source tree owned its value: an allocation each, 1.1 million of them for the dictionary, and a node of 64 bytes. The values now lie in blocks of 64 KiB that the tree holds and a node is 48 bytes: the dictionary's tree takes 128 MB instead of 180, reading it 2.19 thousand million instructions instead of 2.34, and the `identity` run 4.52.
- A lookup in an `xsl:key` index tested every node it found once more: the pattern, the `use` expression and a comparison with each value asked for, because the index files values more coarsely than they compare. A string, an untyped value and a URI are filed exactly as they compare, so a lookup for one of those now takes what the index holds. In `odd2odd` one key finds some fifty elements on each of 531 lookups: the run takes 7.09 thousand million instructions instead of 8.60, and its transformation 1.31 s instead of 1.71 s when it is run again.
- Building an `xsl:key` index reads the tree for the nodes its patterns can match, and reading the tree was slow: the evaluator went from node to node, with a call for each link, each kind and each name. A parsed tree keeps its nodes in document order, so it now finds the next element of a name itself ([evaluation](../query/evaluation.md#evaluation-p1-03-decision-27)), which every `//name` of a stylesheet or a query gains from. A key whose patterns name up to eight element names builds its index from one such step for each name, where it tested every element of the tree against the names. `odd2odd` builds some twenty indexes, some of them for each of the documents it reads: together they took 138 ms of a run and take 64 ms, and the run 6.53 thousand million instructions instead of 6.93 (1.21 s instead of 1.29 s when it is run again), with the same output.
- A mode with many rules naming elements picked them by the element's name through a map from names to functions: for every node a test of its kind, its name made into a value, a lookup in the map, a test of what the map gave and a call of a function item with five arguments. The generated code is now a `typeswitch` with a case for each name that calls the name's function directly, and the engine finds the case of an element by its name instead of trying the cases in order ([evaluation](../query/evaluation.md#evaluation-p1-03-decision-27)), as it does for a typeswitch written in XQuery. The `templates` workload takes 2.56 thousand million instructions instead of 2.93 and its transformation 0.32 s instead of 0.38 s when it is run again; TEI to HTML 6.5 s instead of 6.8 s, `odd2odd` 6.34 thousand million instructions instead of 6.53. The outputs are the same.
- Compiling and preparing the TEI to HTML stylesheet, about a quarter of a second of a first run, took 1.27 thousand million instructions, a third of them parsing. The parser read a token again every time it looked at it, about nine times for each on the way through the operators' levels; it now keeps the two tokens it read last in operand mode and in operator mode, which every query gains from. And the generator wrote pieces of the query as text and parsed each where it was used: 773 parses of 181 different texts for TEI to HTML, 622 of 43 for `odd2odd`, 847 of 90 for `odd2relax`. A text is now parsed once for a stylesheet. Together: 1.01 thousand million instructions, with the same output; what is left is spread over reading the modules, generating, analysis and lowering.
- Writing the result took 0.22 s of the 0.53 s of `identity`, more than reading the source, though it ran fewer instructions. Half of it was one comparison: each element compared its prefix and namespace with its parent's, both empty in a document without namespaces, and on a processor with AVX-512 glibc's `memcmp` takes about 100 ns for two empty strings where it takes 2 ns for three equal bytes (it reads through a mask at the address Rust gives an empty string, which is not mapped). A sampling of the running process showed it; instruction counts cannot, since it is a handful of instructions. The writer now compares lengths first. It also no longer makes a list of each element's children or a copy of each HTML name in lower case, and finds the characters to escape through a table, four bytes at a time. The 20 MB dictionary is written in 77 ms instead of 260 ms, and as indented XML in 126 ms instead of 285 ms; the 20 MB of HTML from the TEI corpus in 34 ms instead of 93 ms. When run again, `identity` takes 0.33 s instead of 0.53 s and `templates` 0.15 s instead of 0.18 s, both now less than Saxon's times in the table [above](#the-same-transformation-again), and `sort` 1.07 s instead of 1.20 s. The outputs are the same byte for byte.
- Reading a source checks first that all of it is UTF-8. That check took a tenth of reading the 20 MB dictionary; `simdutf8`, which checks several bytes at a step, takes it to a few milliseconds. Reading the dictionary takes 115 ms instead of 127 ms in `stream`, and 122 ms instead of 143 ms in `identity`. Input that is not UTF-8 gets the same error at the same place: on a no, the standard library's check runs as before.
- A sampling of `group` by time showed a sixth of the run inside the allocator, taking fresh memory: `xsl:for-each-group` made one array for each item to hold its grouping keys, and the built-in function then a list for each array. A key that is plainly one atomic value for every item (`lower-case(...)`, `string(...)`, `count(...)`) is now handed over as it is, and the function reads the keys of one item at a time. The same sampling showed `substring($s, 1, 1)` turning its two whole numbers into doubles by writing out their digits and reading them back; an integer of 64 bits is now converted directly. `group` takes 0.56 s instead of 0.74 s on one thread and 0.51 s instead of 0.65 s on four, when run again; the other nine workloads are level and every output is the same.

Still open: with the default of four threads Urðr takes half of cold Saxon's time or less on all ten workloads. Against Saxon at its best, when both run the same transformation again, it is ahead on TEI to HTML and level on `number`; Saxon is ahead on the other eight, by a tenth to four tenths on `templates`, `identity` and `stream` and by 1.6 to 2.5 times on `sort`, `keys`, `group`, `odd2relax` and `odd2odd` ([above](#the-same-transformation-again)). Inside the database Urðr is ahead of BaseX with Saxon on five workloads and level on grouping and sorting ([above](#inside-the-database)). The threads cost processor time, up to twice that of one thread ([above](#on-several-cores)), and on one thread warm Saxon is ahead everywhere, by 1.3 to 2.8 times. What remains is not a quadratic path. On the 20 MB inputs it is reading the source, a fifth of a second of every run and most of `keys` and `stream`, and the stylesheet's own expressions: the key expressions of `group` and the comparisons of `sort` are evaluated step by step for each entry of the dictionary. On TEI to HTML it is the cost of each step in the evaluator and the allocations it makes: 20.6 million operators and 466 thousand template calls in a run (counted before #755), with no single slow place among them.
