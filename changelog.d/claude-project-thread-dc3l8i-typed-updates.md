- `urdr-xq-update`: updating a validated tree keeps the types of the
  nodes the updates leave alone; changed nodes and their ancestors lose
  theirs (`upd:removeType`), and nodes inserted under an `xs:untyped`
  parent are untyped (`upd:setToUntyped`). Comments and processing
  instructions change no type. `urdr-xq-exec`: the copies of
  `copy … modify` are untyped whatever the construction mode, inserted
  and replacing content keeps its types under `construction preserve`,
  and renaming a processing instruction to a string ignores the default
  element namespace. The XQUTS runner is schema-aware: 741 of 742
  applicable tests pass (X-05).
