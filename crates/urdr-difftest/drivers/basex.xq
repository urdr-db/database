(: Runs every job in $jobs on BaseX and returns the results as JSON.
   Used by urdr-difftest; see docs/testing/difftest.md. :)
declare variable $jobs external;

serialize(array {
  for $job in doc($jobs)/jobs/job
  let $doc := doc(string($job/@doc))
  return try {
    map { "items": array {
      for $i in xquery:eval(string($job/q), map { "": $doc })
      return if ($i instance of node())
        then map { "node": serialize($i, map { "method": "xml" }) }
        else map { "atomic": string($i) }
    } }
  } catch * {
    map { "error": string($err:code) }
  }
}, map { "method": "json" })
