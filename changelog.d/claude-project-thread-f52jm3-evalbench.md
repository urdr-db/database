- `urdr-bench`: `urdr-evalbench` measures the work the query evaluator does
  per item (a loop turn, a function call, a constructed element, a node on
  a path, a node through an XSLT template), and
  `scripts/evalbench-instructions.sh` counts it in CPU instructions, which
  are the same on every run. Both are run by hand, before and after a
  change to the evaluator (performance review finding Q4).
