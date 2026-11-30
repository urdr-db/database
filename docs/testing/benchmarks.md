# Benchmarks (`urdr-bench`)

`urdr-bench` holds the benchmark data generators and the criterion benchmarks. It implements work packages P0-06 (XMark) and P1-30 (dictionary and TEI data).

## XMark documents

`urdr_bench::xmark::generate(scale, seed, out)` writes an XMark-shaped auction document: items in six regions, categories, a category graph, people, open and closed auctions. Element counts per scale factor match the original `xmlgen`, and sizes are close to it (about 1.06 MB at 0.01, 10.4 MB at 0.1 and 104 MB at 1.0). The text and exact bytes differ from `xmlgen`, so results compare across Urdr versions, not with published XMark numbers. Output depends only on the scale factor and seed.

```sh
cargo run --release -p urdr-bench --bin urdr-xmark -- 0.1 xmark-0.1.xml
```

Benchmarks generate their documents on first use under `target/tmp/xmark/`.

## Dictionary and TEI corpora

`urdr_bench::dict::generate` and `urdr_bench::tei::generate` write the data sets for the dictionary and TEI workloads in `docs/benchmarks.md`, at any size from 1 MB to 1 GB. Both use a fixture from `testdata/fixtures/` as a template:

- **Markup comes from the fixture.** The dictionary copies the markup of the Haller fixture's 55 sub-entries (`form`, `lemma`, `usg`, `example`, `variant` and the rest, with their nesting and indentation). The TEI corpus copies the Sermo edition: its `teiHeader`, the Latin `div` with `pb` milestones and `quote`s inside paragraphs, and the parallel Czech `div`.
- **Every word is made up.** Words are built from Czech-, Latin- or English-like syllables, chosen by the `xml:lang` in effect, with about the same length and letter case as the word they replace. No fixture text ends up in generated data. Labels and punctuation (`usg`, `gramGrp`, `pc`, `source`) are copied, as they are a small closed set in the real data too.
- **Ratios match the fixtures.** Templates are drawn in rounds that use each one once, so element and text ratios stay close to the fixture's even at 1 MB. At 1 GB every checked ratio is within 0.1%.
- **Files are split like the real data.** The dictionary is written as files of 17 entries (`dict-000001.xml`, …), each with the fixture's prolog, with entries numbered across the corpus. The TEI corpus is one edition per file (`tei-000001.xml`, …).
- **Headwords are unique.** The first lemma of each sub-entry is a headword whose accent-free form is unique in the corpus and is stored in the `search` attributes, so an accent-insensitive lookup finds exactly one sub-entry, as on the real site. `pb` milestones are renumbered as folios (`12v`, `13r`, …).
- **Output depends only on the seed.** A smaller corpus is the start of a larger one with the same seed; only its last file may be cut short.

| Corpus | 1 GB | Generated in |
| --- | --- | --- |
| Dictionary | 5,827 files, 99,000 entries, 29.1 million elements (9.5 million `lemma`), 329 MB of text | about 7 s |
| TEI | 24,924 editions, 4.2 million elements, 869 MB of text | about 12 s |

```sh
cargo run --release -p urdr-bench --bin urdr-datagen -- dict 1GB target/data/dict-1g
cargo run --release -p urdr-bench --bin urdr-datagen -- tei 100MB target/data/tei-100m --seed 7
cargo run --release -p urdr-bench --bin urdr-datagen -- stats dict target/data/dict-1g
```

Sizes use decimal units (1 MB is 10^6 bytes). `stats` parses every file and prints each ratio next to the fixture's: elements per KB, text share, attributes per element, and the share of every element name that makes up at least 1% of the fixture. It exits with an error if any ratio is more than 5% off. Benchmarks get a corpus with `urdr_bench::corpus_dir`, which generates it on first use.

The tests in `crates/urdr-bench/tests/corpora.rs` check both corpora at 1 MB and 10 MB: every file parses, all ratios are within 5%, output is deterministic and prefix-stable, headword keys are unique, and the TEI `div`s and folios are in order.

## Running benchmarks

```sh
cargo bench -p urdr-bench                              # scale factors 0.01 and 0.1
URDR_BENCH_SCALES=0.01,0.1,1 cargo bench -p urdr-bench # also 1.0
```

| Benchmark | Measures |
| --- | --- |
| `parse/quick-xml/<scale>` | Parse-only baseline: the full `quick-xml` event stream with names, attributes and text decoded. A `urdr-xml-parse` group joins it when P0-12 lands. |

## Dictionary workload

`urdr-dictbench` runs the dictionary rows of `docs/benchmarks.md` against the storage engine directly:

```sh
cargo run --release -p urdr-bench --bin urdr-dictbench -- 100MB target/dictbench --out dictionary.json
```

It generates the corpus under the work directory (reused across runs), creates a fresh database in `<work-dir>/db` with the automatic path and value index, a range index on `//lemma` in Czech collation order and a full-text index whose units are `//lemma` and `//example` (Czech by default), and loads one file per transaction as `urdr import` does: the value, full-text and range indexes are deferred during the load and built once at its end (decision `bulk-import`), inside the load time. On standard error it reports how the load time splits into storing, commits, checkpoints and the index build, and, on Linux, the peak resident memory of each step (storing, index build, full-text packing, compaction). It then times four lookups over a fixed sample of headwords (`--samples`, default 1000), first once to warm the cache and then measured:

| Lookup | API |
| --- | --- |
| Exact lemma, accent- and case-insensitive | `ValueIndex::find_eq` on `//lemma`, folded form, the headword in capitals |
| Lemma prefix, first 50 in Czech order | `RangeIndex::first` on the first three letters of the headword |
| Undeclared path | `ValueIndex::find_eq` on `//subEntry/@search` |
| Phrase in lemmas and examples, top 20 with snippets | `FullTextIndex::search` for two neighbouring words taken from the stored examples, then a snippet of each hit |

Each lookup also reads the found nodes with a partial read of their documents (`NodeStore::read_partial`, decision 61), as a query returning them would. Queries go through the index APIs, not XQuery, until the query planner uses indexes (P1-02). The output is a Markdown table with p50, p95 and p99 latencies, the load time, the database size on disk and resident memory; `--out` also writes them as JSON. Before the lookups it prints how many bytes of log the load wrote, and where the disk space goes: the bytes the entries of each part take in their pages (documents, path index, value index, range index, full-text index and catalog; keys, values with their version headers, and 12-byte slots; keys are counted whole, though a page stores the prefix its keys share only once), the rest of the data file as "page slack and old versions" (unused space in pages, old versions, undo and free pages), and the log file. The JSON has these as `log_written_bytes` and `parts`, with `size` (the size argument as given) and `checkpoints`. The "index part" column is the time spent in the index alone, before reading the nodes. `--cache-mb` sets the buffer pool size (default 1024). `--checkpoint-mb` checkpoints after a file once that many MB were logged since the last checkpoint (default 256, as the server does between requests; 0 for only at the end), so old versions are reclaimed during the load. After the load it packs the full-text postings and compacts the database (decisions 77, `compaction-schedule` and `fulltext-shared-records`) as `urdr import` does after a big import, so the sizes and lookups are those of the compacted database; it prints how long that took, and the JSON has `compact_seconds` and `database_bytes_loaded` (the size before). `--compact no` skips it. Last, it stores 8 more files of the corpus, one per transaction with every index updated at once, as a user saving one document does, and prints their median and slowest time as "store one more file" (`store_one` in the JSON): at 1 GB this is dominated by reading the scattered index pages each file's entries go to.

## Storing one large document

`urdr-storebench` stores one large XML document in a fresh database, in one transaction, with the automatic path and value index, and prints the time, peak resident memory and resident memory after each step (open, read, parse, store, commit, checkpoint) as a Markdown table. Peak memory is read from `/proc/self/status`, so it is reported on Linux only:

```sh
cargo run --release -p urdr-bench --bin urdr-xmark -- 0.9 target/x100.xml
cargo run --release -p urdr-bench --bin urdr-storebench -- target/x100.xml target/storebench
```

By default it parses the document into records first and frees its text, as the server does, so parsing and storing show apart; `--split no` stores it from its text in one step. `--cache-mb` sets the buffer pool size (default 1024, the server's default); the pages the store fills count toward its memory. `--indexes yes` declares a full-text index on XMark's `//item` and a range index on its `@id` first, and adds an "index pending" step after the checkpoint, which fills them for a document stored in batches (`Catalog::index_pending`). `--replace yes` adds a "replace" step that stores the document again under its name, removing the old version's entries. `--stream-mb N` sets the size above which `store_xml` stores in batches (default 16); a large value stores whole, for comparison:

```sh
cargo run --release -p urdr-bench --bin urdr-storebench -- target/x100.xml target/storebench \
  --split no --indexes yes --replace yes
```

## Nightly archive

`.github/workflows/bench.yml` runs on demand on `main` (its nightly schedule was stopped on 30 Nov 2026). It benchmarks scale factors 0.01, 0.1 and 1, gathers the criterion estimates with `urdr-bench-collect` into one JSON file (commit, date, runner, the machine, and mean, median and standard deviation per benchmark), uploads it as an artifact, and commits it to the orphan `bench-results` branch as `results/<date>-<commit>.json`. That branch is the long-term record; only this job has write access, and only for that push.

## Reading through the engine

`urdr-readbench` measures how fast stored documents are read through `urdr-engine`, by one client and by several at once (performance review of 25 Nov 2026; decision `caller-thread-decode`):

```sh
cargo run --release -p urdr-bench --bin urdr-readbench -- 100MB target/readbench
```

It stores the dictionary corpus once into a database under the work directory, with the automatic path and value index, and reuses it in later runs, so runs before and after a change read the same files. Each measurement runs for `--seconds` (default 3): whole documents fetched and serialized, and indexed lookups of one entry (`collection("bench/dict")//entry[@num = "N"]`), each by one client and by `--clients` (default 4); the latency of lookups while another client reads the whole collection again and again (`--scan` gives another query for that client); and one big document (XMark at `--xmark`, default 0.1) fetched whole. It prints a Markdown table. Like the server it uses mimalloc (decision `memory-allocator`). It is run by hand; the nightly job does not run it.

Every result file (nightly, dictionary and comparison) records the machine it ran on under `machine`: the processor model, the logical cores and the total memory, from `urdr_bench::machine`. The dictionary and comparison reports also print it above their tables. Hosted runners vary from night to night, so compare results across days only when the machine matches; the 23 Nov 2026 run landed on a different runner, so the next night's load looked 37% faster and its prefix lookups 54% slower, while on one machine the two commits differed by about 7%.

The `dictionary` job of the same workflow runs `urdr-dictbench` at the size given as input, 100 MB by default (it ran at 100 MB nightly and at 1 GB weekly until 30 Nov 2026). Its JSON goes to the same branch as `results/<date>-<commit>-dictionary-<size>.json` and into the job summary.

Hosted runners are noisy, so treat changes under about 5% as noise.

## Evaluator work per item

`urdr-evalbench` measures how much work the query evaluator does for one item (performance review of 25 Nov 2026, finding Q4). Each case is one small query or stylesheet that does the same thing for every item, so a change to the evaluator shows as a change of one number:

| Case | One item is | Query or stylesheet |
| --- | --- | --- |
| `loop` | a `for` turn with an addition | `for $i in 1 to N return $i + 1` |
| `builtin` | a `for` turn that calls a built-in function | `for $i in 1 to N return abs($i)` |
| `call` | a `for` turn that calls a declared function | `local:f($i)`, where `local:f($x)` is `$x + 1` |
| `recursion` | a call of a declared function that calls itself twice | `local:fib(15)`, where `local:fib($n)` is `if ($n < 2) then $n else local:fib($n - 1) + local:fib($n - 2)` |
| `guarded` | a call of a declared function with `try`, `typeswitch`, `some` and a map | `local:g($i)`, where `local:g($x)` is `try { typeswitch ($x) case xs:string return 0 default return if (some $y in ($x, 0) satisfies $y lt 0) then 0 else map:size(map { 'k': $x }) } catch * { -1 }` |
| `paths` | a call of a declared function with paths, axis steps and predicates | `local:p($e, $i)` on an element `<a x="1"><b k="1">1</b><b>2</b><c/></a>`, where `local:p($n, $i)` is `if ($n/b[@k]/@k = '1' and $n/b[2]/parent::a[@x]) then $n/b[last()]/preceding-sibling::b[1] ! string(.) else $i` |
| `construct` | an element with an attribute and a child, constructed | `for $i in 1 to N return <a b="{$i}"><c>{$i}</c></a>` |
| `construct-into` | the same element, constructed in a loop inside its parent | `<r>{ for $i in 1 to N return <a b="{$i}"><c>{$i}</c></a> }</r>/a` |
| `construct-call` | the same element, made by a declared function called inside the parent | `<r>{ for $i in 1 to N return local:a($i) }</r>/a`, where `local:a($i)` is `<a b="{$i}"><c>{$i}</c></a>` |
| `walk` | an element reached on `//*` | `count(//*)` |
| `predicate` | an element tested with `[@id]` | `count(//*[@id])` |
| `compare` | an element tested with `[@id = 'person0']` | `count(//*[@id = 'person0'])` |
| `xslt-copy` | a node copied by the identity stylesheet | `<xsl:mode on-no-match="shallow-copy"/>` |
| `xslt-templates` | a node given to a template that makes an element | a template for `*` that makes `<e n="{local-name()}">`, and one for `text()` |

The loop cases take a million turns (500,000 for `guarded`; 200,000 for `paths`, `construct`, `construct-into` and `construct-call`; `recursion` takes a thousand, each of them the 1,973 calls of `local:fib(15)`, and is counted per call). The others read an XMark document of about 10 MB (173,059 elements, 488,060 nodes with text and attributes), generated under the work directory on first use and parsed into memory; no database is involved. Parsing the document and compiling the query or stylesheet are not measured, and neither is serializing the result. Each case runs once to fill caches and then `--runs` times (5 by default).

**It is run by hand**, before and after a change to the evaluator. Nothing runs it automatically: not CI, not the nightly job. Its test (`crates/urdr-bench/tests/evalbench.rs`) only checks that every case still runs, at a hundredth of the size.

```sh
cargo run --release -p urdr-bench --bin urdr-evalbench -- target/evalbench
cargo run --release -p urdr-bench --bin urdr-evalbench -- target/evalbench --case loop --runs 9 --out eval.json
scripts/evalbench-instructions.sh target/evalbench            # needs valgrind
scripts/evalbench-instructions.sh target/evalbench loop call  # only these cases
cargo run --release -p urdr-bench --bin urdr-evalbench -- target/evalbench --case recursion --old
OLD=1 scripts/evalbench-instructions.sh target/evalbench call recursion
```

`--old` (`OLD=1` for the script) runs the query cases the way function bodies ran before they were prepared (`DynamicContext::old_evaluation`, [evaluation](../query/evaluation.md#prepared-function-bodies)), so the two ways can be compared in one build; the stylesheet cases take no notice of it.

The first prints the time per item, as the median and the fastest of the runs. Times wobble by a few percent from run to run and more from machine to machine. `scripts/evalbench-instructions.sh` counts CPU instructions per item instead. It runs each case twice under valgrind's callgrind, once with only the warm-up run (`--untimed 0`) and once with one more run (`--untimed 1`), and divides the difference by the number of items. The count is the same on every run and does not depend on the machine's load, so it shows a change of one percent. It does not depend on the profiler finding a function by name either: valgrind cannot read the function names of some builds of the program (a first version of the script counted inside one named function and printed 0 for such a build). It is about 50 times slower than a plain run, so the script uses a fifth of the size (`SCALE=0.2`). The count per item hardly depends on the size (`walk` gives 769 at a fifth and at full size), but compare two runs at the same size. Like `urdr-readbench`, the program uses mimalloc on Linux, as the server does; with the system allocator a quarter of the instructions of `loop` were allocation.

Where the evaluator stood on 25 Nov 2026 (commit 4fb92ce, before the work on finding Q4), on an Intel Xeon at 2.1 GHz with 4 cores:

| Case | Instructions per item | ns per item |
| --- | ---: | ---: |
| `loop` | 3,026 | 392 |
| `builtin` | 4,112 | 616 |
| `call` | 4,592 | 651 |
| `construct` | 9,484 | 1,631 |
| `walk` | 769 | 155 |
| `predicate` | 6,092 | 947 |
| `compare` | 3,779 | 583 |
| `xslt-copy` | 21,720 | 4,283 |
| `xslt-templates` | 60,600 | 12,512 |

A pull request that changes the evaluator's cost per item gives this table before and after.

What the stages of that work changed, in instructions per item, each measured before and after on the same commit:

| Stage | Case | Before | After |
| --- | --- | ---: | ---: |
| 1: single values without a stream | `loop` | 3,025 | 1,109 |
| | `call` | 4,596 | 2,934 |
| 2: truth values of predicates and comparisons | `predicate` | 6,092 | 1,171 |
| | `compare` | 3,781 | 1,588 |
| | `xslt-templates` | 59,619 | 55,282 |
| 3a: calls of built-in functions | `builtin` | 4,118 | 2,872 |
| | `xslt-copy` | 21,751 | 21,089 |
| | `xslt-templates` | 37,112 | 34,720 |
| 3b: calls of declared functions, and type tests as conditions | `call` | 2,934 | 2,113 |
| | `xslt-copy` | 21,177 | 17,390 |
| | `xslt-templates` | 35,057 | 30,495 |
| Content of constructors built in place | `construct-into` | 18,829 | 8,315 |
| | `construct` | 9,746 | 9,808 |
| | `xslt-copy` | 21,198 | 21,144 |
| | `xslt-templates` | 35,034 | 35,078 |
| XSLT's attribute rules applied in place | `xslt-templates` | 30,543 | 28,798 |
| | `xslt-copy` | 19,217 | 19,318 |
| | `construct-into` | 8,316 | 8,402 |
| | `construct` | 9,857 | 9,935 |
| 4: calls of declared functions in the content of a constructor | `construct-call` | 20,839 | 9,311 |
| | `xslt-copy` | 19,328 | 11,962 |
| | `xslt-templates` | 28,800 | 18,719 |
| The result of a transformation built into its document node | `xslt-copy` | 11,980 | 10,327 |
| | `xslt-templates` | 18,756 | 16,556 |
| | `construct-call` | 9,351 | 9,389 |
| | `construct-into` | 8,411 | 8,453 |
| | `construct` | 9,937 | 9,981 |
| Maps that rise out of element content (`LowerOptions::rising_maps`) | `construct` | 9,981 | 10,057 |
| | `construct-into` | 8,453 | 8,459 |
| | `construct-call` | 9,389 | 9,405 |
| | `xslt-copy` | 10,328 | 10,331 |
| | `xslt-templates` | 16,559 | 16,574 |
| 5, part 1: a value of one item without a list | `xslt-copy` | 10,330 | 10,190 |
| | `xslt-templates` | 16,569 | 16,316 |
| | `call` | 2,111 | 2,111 |
| The nested call limit measured on the bench's thread | `call` | 2,110 | 2,133 |
| | `construct-call` | 9,414 | 9,437 |
| | `xslt-copy` | 10,198 | 10,207 |
| | `xslt-templates` | 16,339 | 16,368 |
| 5, part 2: a call of a built-in without a list per argument | `builtin` | 2,875 | 1,753 |
| | `xslt-templates` | 16,382 | 14,598 |
| | `xslt-copy` | 1,142 | 1,139 |
| | `call` | 2,133 | 2,136 |
| 5, part 3: an element copied without asking for its namespaces | `xslt-copy` | 1,049 | 695 |
| | `xslt-templates` | 14,548 | 14,547 |
| | `construct-into` | 8,307 | 8,308 |
| 5, part 4: single values passed on without a stream | `xslt-templates` | 14,554 | 14,222 |
| | `compare` | 1,589 | 1,593 |
| | `call` | 2,136 | 2,137 |
| 6, step 1: function bodies run from prepared steps | `xslt-templates` | 13,953 | 9,948 |
| | `construct-call` | 9,029 | 8,243 |
| | `call` | 2,137 | 2,028 |
| | `construct` | 9,943 | 9,682 |
| | `construct-into` | 8,050 | 7,819 |
| | `compare` | 1,210 | 1,209 |
| | `recursion`, the old way and from steps in one build | 3,561 | 2,421 |
| 6, step 2: steps for `try`, `typeswitch`, quantifiers, maps and document nodes | `guarded`, the old way and from steps in one build | 8,548 | 7,141 |
| | `xslt-templates` | 9,949 | 9,965 |
| | `call` | 2,028 | 2,032 |
| | `recursion` | 2,421 | 2,418 |
| 6, frames: the list of a call's frames takes the block of an earlier one | `guarded` | 7,141 | 7,005 |
| | `construct-call` | 7,556 | 7,568 |
| | `recursion` | 2,418 | 2,423 |
| 6, step 3: steps for axis steps, predicates, paths, filters and global variables | `paths`, the old way and from steps in one build | 36,112 | 19,718 |
| | `xslt-templates` | 9,968 | 9,688 |
| | `guarded` | 7,005 | 7,010 |
| | `recursion` | 2,423 | 2,426 |
| 6, the body of the query runs from steps | `loop` | 1,111 | 884 |
| | `builtin` | 1,745 | 1,369 |
| | `call` | 2,030 | 1,619 |
| | `guarded` | 7,010 | 6,181 |
| | `construct` | 9,420 | 8,508 |
| | `construct-into` | 7,130 | 6,331 |
| | `construct-call` | 7,570 | 6,982 |
| | `paths` | 19,718 | 18,938 |

Building content in place (`Builder::walk`, [evaluation](../query/evaluation.md#node-constructors)) is not a stage of that work but is measured the same way. `construct-into` was added with it; in time it went from 3,516 ns to 1,999 ns. The walk then learned to go through `urdr:attributes-first`, which XSLT puts around the content of the elements it makes: the attribute in `xslt-templates` is no longer built apart and copied. The rest of an XSLT result was still copied at each template then, because a template is a function call; stage 4 takes the walk through those.

Stage 4 goes through a call of a declared function on the way to the constructors (`Builder::call`), which is what a stylesheet's templates are. `construct-call` was added with it. A result node of a transformation is now built once, in the result, instead of being built and then copied once for each template it passes through on the way up. In time (the fastest of ten runs) `construct-call` went from about 4,050 ns to about 1,980 ns, `xslt-copy` from about 3,940 ns to about 2,340 ns and `xslt-templates` from about 6,130 ns to about 3,770 ns. The gain in `xslt-templates` needs both this and the walk through `urdr:attributes-first`: with only one of the two, the content of each element a template makes is still built apart.

After stage 4 one copy of a transformation's whole result was left: the result came out as a sequence of trees, and the result tree was made by copying them into a document node. `evaluate_to_document` builds the result into that document node from the start, where the stylesheet has no `xsl:result-document`. The cases that make no result tree run about 40 instructions more for each element, which is the builder taking the construction mode of each constructor it finds. In time, the identity transformation of the 20 MB dictionary of the [Saxon comparison](xslt-comparison.md) went from 3.96 s to 3.54 s and its `templates` workload from 0.75 s to 0.53 s.

None of this reached a stylesheet with an `xsl:result-document`: its generated code computed the content of every element that applies or calls templates first, to take the markers of result documents out of it, and copied the nodes into the element. The engine now lets those markers rise out of an element as it builds it ([evaluation](../query/evaluation.md#node-constructors)), and the generated code no longer does. None of the cases here has an `xsl:result-document`, so the rows above only show what the option costs where it is not set: about 75 instructions for an element that is built by a constructor call of its own (`construct`), and next to nothing for one built inside another. The gain is in the `tei2html` workload of the [Saxon comparison](xslt-comparison.md), the TEI stylesheets' HTML transformation: 11.5 s to 9.45 s, the fastest of three runs each, with the same output.

Stage 5 takes out allocations rather than work: a third of a large transformation's instructions are spent in the allocator. Its first part is `eval::few`: where the evaluator wants the whole value of an operator as a sequence (an argument of a declared function, the value of a function body, a `let`, the body of `try`, the value of a map entry), a value of no item or one is no longer put into a list first. The benchmark cases show little of it, since their functions mostly give one item directly already. The transformation of the TEI Lite documentation (2.6 MB) to HTML with the TEI stylesheets, run by hand under `callgrind` with `urdr-xslt-run`, went from 54.36 to 52.92 thousand million instructions (2.6% fewer) and from 108.6 to 102.4 million allocations.

Its second part is the call of a built-in function. A call that the function library answers from its arguments alone goes there without a list for each argument and for the result, is a single value where one is asked for, and the library remembers which of its fifteen parts of the `fn` namespace has a function instead of comparing the name with the names of every part before it ([evaluation](../query/evaluation.md#function-calls-p1-05)). A call such as `abs($i)` costs 39% fewer instructions, and a stylesheet with templates 11% fewer, since the code XSLT compiles to calls built-ins all the time. The TEI transformation went from 37.02 to 34.03 thousand million instructions (8.1% fewer), from 85.1 to 69.6 million calls of the allocator, and in time (the fastest of three runs) from 8.87 s to 8.38 s. (Its "before" is lower than the "after" of the first part because other work landed in between; `xslt-copy` has been at about 1,140 since an element is copied whole where no rule matches inside.)

Its third part is the copy of a subtree, which is most of what an identity transformation does. Below the copied element, an element that declares no namespace of its own is no longer asked for its in-scope namespaces, the value of a text node or an attribute is read where the tree keeps it instead of being made into a string first, and under `construction preserve` the typed value of a node is read only when the node is typed ([evaluation](../query/evaluation.md#node-constructors)). A node copied by the identity stylesheet costs 34% fewer instructions. The identity transformation of a 10 MB XMark document, parsing and serializing included, went from 1.98 to 1.81 thousand million instructions (8.9% fewer), and its transformation step from about 91 ms to about 71 ms (the fastest of three runs). The TEI transformation copies little: 33.50 to 33.38 thousand million instructions (0.4% fewer), and no difference in time that can be told from the noise. (`xslt-copy` went from 1,139 to 1,049 before this part, when the parser began to read a document held in memory in place.)

Its fourth part hands a single value on where an operator has none of its own. A conditional, the body of `try` and the code of a module pass on the value of their part without a stream for it; more operators are single values (comparisons, `and`, `or`, quantified expressions, `instance of`, `||`, a map constructor, `position()`, `last()`); and a condition reads the result of a call where it is ([evaluation](../query/evaluation.md#evaluation-p1-03-decision-27)). The cases here show little of it, because each of their turns was one single value already: a template costs 2.3% fewer instructions, and a general comparison four more (0.3%), which is the question whether its right side is one value. The gain is in the functions and templates of a real stylesheet, which are conditionals around calls. The TEI transformation went from 32.24 to 29.88 thousand million instructions (7.3% fewer), from 66.6 to 58.1 million calls of the allocator, and in time (the fastest of three runs) from 7.53 s to 7.11 s. The identity transformation does not change (1.608 thousand million instructions before and after). (The TEI "before" is lower than the "after" of the third part because other work landed in between.)

Stage 6 changes how the evaluator runs rather than trimming it. Its first step prepares the body of a declared function once, the first time it is called, into steps that know their operands and into a frame with a numbered place for every local variable; the items of a sequence are handed on instead of pulled through a stream, and a body called in the content of a constructor builds straight into the open node ([evaluation](../query/evaluation.md#prepared-function-bodies)). Only function bodies run that way so far, which is why the cases that are a loop in the body of the query (`loop`, `builtin`, `predicate`, `walk`, `xslt-copy`) do not move. A template of a stylesheet is a function: `xslt-templates` costs 29% fewer instructions. A call of a declared function costs 5% fewer from the body of the query and 32% fewer from another function's body (`recursion`, which was added with this step and is measured the old way with `--old`). `construct` and `construct-into` call no function; they gain from one thing that the two ways share, a value of one atomic value that becomes text without a list to join. The TEI transformation went from 28.96 to 26.89 thousand million instructions (7.2% fewer), from 54.0 to 42.1 million calls of the allocator, and in time (the fastest of five runs on a machine that was not quiet) from 8.5 s to 7.6 s. The identity transformation does not change (1.407 thousand million instructions before, 1.405 after).

Its second step gives steps to `try` with its `catch` clauses, `typeswitch`, `some` and `every`, map constructors, document constructors and an expression under a default collation of its own, which were kept as operators of the old way inside a prepared body, each with the variables it reads bound for it on every visit. A function whose body is a `try`, as a template's often is, was not run from steps at all. `guarded` was added with this step: a function with a `try`, a `typeswitch`, a quantifier and a map costs 16% fewer instructions for a call from steps than the old way. The other cases stay within 0.2%, some a few instructions up and some down: none of them has these expressions but `xslt-templates`, where what is now a step was one single value of the old way already (stage 5, part 4). The TEI transformation, counted three times on each side because one build differs by up to 0.3% from run to run: 26.92, 26.97 and 26.99 thousand million instructions before, 26.61, 26.61 and 26.62 after (1.3% fewer). The identity transformation does not change (1.405 thousand million both). A level of a nested call takes no more stack than before; three kinds of recursion through the new steps were added to `crates/urdr-xq-exec/tests/nested_call_limit.rs`.

A count of the TEI transformation by caller showed a cost the bench cases do not have: the list that holds the frames of nested calls began, for every call from code that does not run from steps, as the list of that call's arguments, and was moved to a larger block again and again as the calls inside it nested (about 274,000 such calls; growing their lists was 2.4% of the run). A list that has to grow for the first time now takes the block of a list that an earlier call has grown, and a query keeps up to sixteen of them ([evaluation](../query/evaluation.md)). The TEI transformation, three counts: 26.61, 26.61 and 26.62 thousand million instructions before, 26.02, 26.02 and 26.01 after (2.2% fewer). `guarded`, whose function has a variable beside its parameter, costs 2% less. A call whose list never grows takes nothing and gives nothing; each call from a step asks whether there is room, which is 5 instructions in `recursion` (0.2%), and a call that builds an element costs 12 more (0.16%). The other cases stay within 4 instructions.

Its third step gives steps to what a stylesheet's templates do most after calling one another: an axis step with its predicates, a path, a filter and a reference to a global variable ([evaluation](../query/evaluation.md#prepared-function-bodies)). Before it the TEI transformation ran 2.2 million expressions the old way from inside prepared bodies, each with its variables bound for it and a stream made for its result: half of them plain axis steps (`@type`, `..`, `self::div`, `ancestor::*`), then paths, global variables and steps with predicates. About 250,000 are left, of kinds no step has yet (an element or attribute whose name is computed, set operations, lookups, dynamic calls, `exists` and `count` of a stream). `paths` was added with this step: its function costs 45% fewer instructions for a call from steps than the old way. A template of `xslt-templates` costs 2.8% fewer; the cases without these expressions stay within 5 instructions. The TEI transformation: 26.02, 26.02 and 26.01 thousand million instructions before, 23.79 and 23.78 after (8.6% fewer). The identity transformation does not change. One kind of recursion through the new steps was added to `crates/urdr-xq-exec/tests/nested_call_limit.rs`, and two that were there are now checked to nest as deep from steps as the old way. That check runs in a debug build; measured in a release build, recursion through a predicate of a step first nested a fifth less deep than the old way (1,200 levels against 1,496 on 16 MiB), because a step is on the stack for as long as what takes its items runs. What builds a constructed node, the search a tree does for descendants and what a predicate with `last()` collects are functions of their own since, so that a step holds none of it while its takers run: 1,520 levels.

Then the body of the query itself runs from steps, where the host runs the query to its end ([evaluation](../query/evaluation.md#prepared-function-bodies)). Until then only the bodies of functions did, so a loop written in the query, or a call of a function from it, ran the old way one level up. The cases whose work is in the body of the query gain a tenth to a fifth; `recursion`, `walk`, `predicate`, `compare` and the two stylesheet cases stay where they were (their work is inside a function, or in one call of `count` over a path, which has no step). The steps of the body are made for each run and not kept with the plan, since the server copies a kept plan before it runs it. Making them costs one walk over the body: a run of the `loop` query with a single turn costs 12,392 instructions instead of 10,444, so the steps are paid for after nine turns.

The limit on nested function calls is not a stage either. The bench's thread says what stack it has, as the server's query threads do, so each call of a declared function reads where the stack is and compares it with where it began ([evaluation](../query/evaluation.md)): about 23 instructions for a call, 1% of a call that does nothing else and 0.2% of a template.

The descendant axes of a parsed tree are not a stage either. Such a tree keeps its nodes in one table in document order, and since 26 Nov 2026 it finds the next node of a kind or a name below a node by reading that table (`TreeSource::next_below`, [evaluation](../query/evaluation.md#evaluation-p1-03-decision-27)), where the evaluator went from node to node with a call for each link, each kind and each name. In instructions per item, on the same commit before and after: `walk` 780 to 383, `predicate` 1,183 to 819, `compare` 1,608 to 1,210, and the other cases as they were. These three select every element, so what is left is the work for a node that is selected (a handle, an item, the count or the predicate); a step that selects few of the nodes it passes reads the others at a few nanoseconds each. In a 20 MB TEI text of 84,607 elements and 165,726 text nodes, `count(//nomatch)` takes 1.4 ms instead of 11.4 ms, `count(//*)` 5.9 ms instead of 14.3 ms and `count(//text())` 10.6 ms instead of 15.4 ms.

The tables of constructed nodes are not a stage either. Under `construction preserve`, the default of XQuery, every element a constructor makes is recorded in a table keyed by its node key, and that table used the keyed hash of the standard library: several hundred instructions for an element. With a hash of two multiplications that starts from a seed drawn once per process ([evaluation](../query/evaluation.md#node-constructors)) `construct-into` went from 7,820 to 7,130 instructions per element, `construct-call` from 8,242 to 7,552 and `construct` from 9,681 to 9,431. Stylesheets compile with `strip` and keep no such table, so the XSLT cases do not move.

The check for cancelling is not a stage either, and instructions do not show it. A query checks its interrupt at every node an axis step visits, every turn of a loop and every call, and the check counted itself with an addition that locks (`fetch_add`): one instruction, but one that takes about as long as twenty others. One thread evaluates a query, so since 27 Nov 2026 the count is read and written instead, and a query without a memory limit no longer takes and gives back a share in the interrupt for each value it collects ([evaluation](../query/evaluation.md)). In instructions a check is two more than before (a read, an addition and a write for the one that locked), so the cases count up to 7 more for an item. In time, on a quiet machine, the build before and the build after one after the other in each of eight rounds of five runs, the fastest: `call` 243.0 to 204.6 ns (16% less), `recursion` 397.6 to 337.2, `walk` 63.4 to 55.3, `compare` 232.6 to 204.5, `builtin` 209.5 to 184.3, `loop` 149.5 to 133.4, `paths` 3,531 to 3,165, `guarded` 890 to 807, `predicate` 140.7 to 131.9, `xslt-templates` 1,834 to 1,742, the three `construct` cases 2 to 3% less, `xslt-copy` 1% less. The TEI transformation went from 5.29 s to 5.01 s. It was found while measuring a prototype that runs the turns of a loop on several threads: there all threads write that one count, and that was the largest thing that slowed each of them.

The split of a run's state into what one thread has to itself and what all threads of a run share (27 Nov 2026, decision `query-cores`, [evaluation](../query/evaluation.md#the-state-of-a-run)) is not a stage either, and is meant to cost one core nothing. Instructions for an item are the same before and after (the largest difference is 7 of 8,500, in `construct`). In time, measured as above, thirteen of the fourteen cases and the TEI transformation are within 2% either way. The fourteenth, `construct`, went from 1,874 to 1,443 ns with the same instructions. A simulated instruction cache (`valgrind --tool=cachegrind`) misses 12.4 million times for it instead of 15.1 million, so this is where the linker happened to put the code, not something the change does, and the next change may take it back.

A stage's "before" is not always the "after" of the stage above it: other work lands in between. Between stages 2 and 3a the stylesheet generator changed (#681, #682, #684), which took `xslt-templates` from 55,282 to 37,112. Between stages 3b and 4 copies began to keep their base URI (#691), which took `xslt-copy` from 17,390 to 19,217.

## Live charts

After the archive step, the nightly job on `main` also sends each result to the maintainer's chart notebook through its live data API (`scripts/chartbook.sh bench`). The `bench-results` branch stays the record, and the charts are only a view of it. Two charts are fed, with one line per benchmark (for example "quick-xml, XMark 0.1") and the commit time on the x axis:

| Identifier | Value |
| --- | --- |
| `parse-throughput` | MB/s (10^6 bytes per second) over the mean time |
| `parse-time` | Mean time in ms, with whiskers at ± one standard deviation |

The `dictionary` job sends its JSON the same way (`scripts/chartbook.sh dictionary`), on `main` only, with one line per corpus size (`100MB` nightly, `1GB` weekly):

| Identifier | Lines | Value |
| --- | --- | --- |
| `dict-lookup-p99` | one per lookup and size | p99 latency in ms |
| `dict-lookup-vs-target` | one per lookup and size | p99 as % of the lookup's target; under 100 meets it |
| `dict-load-time` | one per size | Bulk load time in s, indexes included (target 3 min at 1 GB) |
| `dict-load-parts` | one per step and size | Seconds spent on the import (documents and every index but the value index built per document, then the value index built once) and on the compaction after it, stacked |
| `dict-size-ratio` | one per size | Database size on disk ÷ XML size (target 3×, decided by Martin) |
| `dict-log-ratio` | one per size | Log bytes written during the load ÷ XML size |
| `dict-memory` | one per size | Resident memory in MB after the run (target 2 GB at 1 GB) |
| `dict-peak-memory` | one per size | Most resident memory in MB at any point of the run (`VmHWM`, Linux only), which the load reaches |
| `dict-size-parts` | one per part and size | Each part's bytes ÷ XML size, as printed by `urdr-dictbench` |

Nothing is sent without the `CHARTBOOK_TOKEN` repository secret. A send that fails only prints a warning and never fails the job. The script retries `429` and `503` responses, waiting as long as `Retry-After` asks (at most 60 s).

