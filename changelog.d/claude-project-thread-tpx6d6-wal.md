- `urdr-wal`: appending a log record costs about a fifth of what it did. The
  body is searched for runs of zeros once, not twice, in 32-byte blocks read
  eight bytes at a time, and is no longer copied before it is encoded. The
  bytes written to the log are unchanged. Storing documents in the 5 MB
  dictionary workload takes 13% fewer instructions (performance review
  of 25 Nov 2026).
