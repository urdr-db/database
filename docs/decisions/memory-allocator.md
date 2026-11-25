# Memory allocator

Taken on 21 Nov 2026 by the maintainer, for the performance work after
the first comparison with BaseX and eXist-db (decision
`database-comparison`).

The `urdr` server program uses mimalloc as its memory allocator (the
`mimalloc` crate, MIT licence) instead of the system's. Only the binary
sets it: the library crates, and programs that embed the engine, keep
whatever allocator their program chooses. The `urdr-dictbench`
benchmark uses mimalloc too on Linux, where it runs, so that its numbers show what the server
does: with the system allocator, allocating and freeing were about 18%
of its profile (performance review of 25 Nov 2026, finding W5).

Why: reading or storing a document makes and frees one or more small
allocations per node, millions in a bulk load, and the system allocators
spend much of their time on them. On the 100 MB dictionary benchmark,
with nothing else changed, the load took 17.8 s instead of about 25 s,
and every lookup got faster (2,000 lookups each, p99): exact 1.66 to
1.46 ms, prefix 20.6 to 16.9 ms, path 3.29 to 2.10 ms, phrase 88 to
79 ms, fetch 4.41 to 3.53 ms. Peak memory during the load went from
about 440 MB to 510 MB.

Chosen over jemalloc (as fast here, but not supported on Windows with
MSVC) and over cutting allocations in the node store first (no new
dependency, but about 2 to 3 s of the load, more code to review, and the
rest of the engine keeps paying the system allocator's price). The cost:
one more dependency, built from C, so building the server needs a C
compiler, which every supported platform's toolchain has.
