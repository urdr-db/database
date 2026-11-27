- `urdr-xq-exec`: what queries need to use several cores by default
  (decision `query-cores`; no host asks for cores yet). A host can give
  all its queries one count of the threads they may start together
  (`DynamicContext::shared_cores`), and `default_cores()` is the number
  a host takes when it was told none: the machine's cores, at most
  four. The threads of a query share the filter indexes they build; a
  query that built one on every new thread took 4.4 s on four threads
  and 2.5 s on one, and now takes 2.5 s on four (follows P1-05).
- `urdr-xdm`: a loop that runs under the cores option writes its place
  out only when a tree is made in it. One thread with the option on paid
  6% on a stylesheet of small templates and now pays 1.5%.
- `urdr-xslt`: `TransformOptions::cores` and `shared_cores` pass the
  option to a transformation. `None`, the default, runs it as before.
