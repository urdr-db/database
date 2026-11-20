# Page cache size

Taken on 20 Nov 2026 by the maintainer, for the performance work after
the first comparison with BaseX and eXist-db (decision
`database-comparison`).

Each open database keeps up to 1 GiB of its pages in memory by default,
set per server with `[storage] cache` in `urdr.toml` or `--cache-size`,
and per engine with `Engine::open_with_cache`. Memory is taken only as
pages are read. The default was 128 MiB, the buffer manager's own
default, which is still what `DbConfig::default()` gives.

Why: the value index is sorted by value, so every document of a bulk
load adds entries all over it. Once the index outgrows the cache, nearly
every new entry reads a page from disk. Loading the 100 MB dictionary
took 92 s with 128 MiB and 56 s with 1 GiB, with nothing else changed.

Chosen over a share of the machine's memory (adapts to the machine, but
needs a platform call and makes runs on different machines harder to
compare) and over keeping 128 MiB behind a setting (no change in memory
use, but big loads stay slow unless the operator knows to raise it). The
cost: a server with several large open databases can use up to 1 GiB for
each; lower the setting on small machines.
