- `urdr-server`: stylesheet messages come back with the result: the text of each
  `xsl:message`, and of each failed `xsl:assert`, in `TransformMessage` frames before the
  results or the error (protocol 1.12), in `"messages"` of `POST /v1/transform?results=all`,
  as `message:` lines in `\transform`, and from `transform_with_messages` and `onMessage` in
  the clients. A request can ask for `xsl:assert` checks (`assertions`, `\assertions on`),
  which stay off otherwise (decision `transform-request`, X-04).
