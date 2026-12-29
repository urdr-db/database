- `urdr-xq-exec`, `urdr-engine`: a relative location hint of
  `fn:load-xquery-module` resolves against the module that makes the call,
  as in `import module`, and no longer against the query's context
  document. In the query itself, `declare base-uri` now counts too (#646).
- `urdr-xq-exec`: test and document that `invoke updating` may call a
  function that is not updating, as XQuery Update 3.0 allows (#647).
