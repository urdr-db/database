- `urdr-xslt`: a static expression of a stylesheet (`use-when`, a static variable or
  parameter, a shadow attribute) can call `fn:transform`, where the host gives the
  compiler a processor (`CompileOptions::static_host`,
  `TransformHost::static_transformer`). A stylesheet that did so is not kept in the
  compile cache. Such transformations nest eight deep; deeper is `urdr:LIMT0002`
  (decision `static-expressions-transform`, X-05).
- `urdr-xslt`: a function that `fn:transform` returns with raw delivery can be called
  by the query or stylesheet that got it, and by the static expressions after the one
  that got it: the transformation's run is kept for as long as its caller lives
  (`run_kept`, `call_transform_kept`, `static_eval::evaluate_keeping`). Before, such a
  call was `XPTY0004` unless the function needed nothing of its stylesheet (X-05).
- `urdr-engine`: the `Transform` request and `fn:transform` in queries give static
  expressions the processor that runs `fn:transform` in queries, for the same user and
  within the same limits, and keep the runs behind returned functions (X-05).
- `urdr-qt3-runner`: the XSLT runner gives static expressions its processor (X-05).
