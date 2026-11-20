- `urdr-nodestore`: stored documents are compressed chunk by chunk with
  LZ4 when that makes them smaller; in the 10 MB dictionary they take
  0.57 times the XML size instead of 1.23 (decision `chunk-compression`,
  P1-10).
