- `urdr-xslt`: a template can call the function a static variable holds: one that `fn:transform`
  returned in a static expression (it was `XPTY0004` at run time), or an inline function that
  reads another static variable (it was `XPDY0002`). The compiled stylesheet keeps the runs
  behind such variables. A stylesheet that keeps one is not kept in the compile cache, since a
  call into the run reads and stops as the request that compiled it does (decision
  `static-expressions-transform`, X-05).
