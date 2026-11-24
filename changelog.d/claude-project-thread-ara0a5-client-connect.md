- `urdr-client`: when the server's name has several addresses, each
  connection attempt gets only its share of the connect timeout, so an
  address that does not answer no longer uses it all up. On Windows,
  connecting to `localhost` when the server listens on IPv4 only failed
  with "no answer" after the timeout.
