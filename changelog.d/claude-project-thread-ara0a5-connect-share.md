- `urdr-engine`: when a schema site's name has several addresses, each
  connection attempt gets only its share of the download's time limit, so
  an address that does not answer no longer uses it all up. On Windows,
  `localhost` schemas served over IPv4 only were reported as too slow.
