- `urdr-index`: the path index keeps one list of node labels per path and
  document instead of one entry per node: 0.13 times the XML size instead
  of 1.01 in the 10 MB dictionary, and a 30% faster load; an index of the
  older layout is rebuilt when the catalog opens (decision `path-index-lists`, P1-14a).
