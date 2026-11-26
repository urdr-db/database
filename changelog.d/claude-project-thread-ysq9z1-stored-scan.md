- `urdr-nodestore`: a stored document finds the next node of a kind or a name below a node by
  reading its list of nodes (`TreeSource::next_below`, `scans` true), as a parsed tree does, so
  the `descendant` axes of a query or a stylesheet no longer go through it from node to node.
  Nothing stored changes (X-02).
