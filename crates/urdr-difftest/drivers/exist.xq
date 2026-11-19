(: Runs every job in /db/urdr-difftest/jobs.xml on eXist-db and returns
   the results as JSON. Used by urdr-difftest; see docs/testing/difftest.md. :)
serialize(array {
  for $job in doc("/db/urdr-difftest/jobs.xml")/jobs/job
  let $doc := doc(string($job/@doc))
  return try {
    map { "items": array {
      for $i in util:eval-with-context(string($job/q), (), false(), $doc)
      return if ($i instance of node())
        then map { "node": serialize($i, map { "method": "xml" }) }
        else map { "atomic": string($i) }
    } }
  } catch * {
    map { "error": string($err:code) }
  }
}, map { "method": "json" })
