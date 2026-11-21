- `urdr-client`: turn off Nagle's algorithm on the connection, as the
  server already does, so the last piece of a request no longer waits for
  the server's delayed acknowledgement. Storing the 100 MB dictionary
  with the index deferred drops from 20 s to 10 s. The TypeScript client
  does the same under Node.
