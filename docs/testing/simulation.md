# Deterministic simulation (`urdr-sim`)

`urdr-sim` runs storage code in a world where a single 64-bit seed decides everything: which task runs next, how time passes, how long each disk operation takes, and which faults hit the disk. Replaying a seed replays the run exactly. It implements work package P0-04 and backs invariant 5 in `ARCHITECTURE.md`.

## Pieces

| Piece | Type | What it does |
| --- | --- | --- |
| Scheduler | `SimHandle` | Single-threaded async executor. When several tasks are ready, the seed picks the next one. `spawn`, `block_on`, `run_for`, `sleep`, `yield_now`. |
| Clock | `SimInstant` | Simulated nanoseconds. Moves a little after every poll and jumps to the next timer when all tasks wait. |
| Disk | `SimDisk`, `FaultConfig` | Files with a volatile cache and `sync`. Injects lost writes, torn writes, reordered persistence, sync errors and full disk. |
| Sync primitives | `sync::{Mutex, Notify, oneshot}` | Deterministic, FIFO, `!Send`. |
| Runner | `Runner`, `run_seed` | Sweeps seeds, prints the failing seed with a replay command, optionally checks determinism by running each seed twice. |
| Random numbers | `SimRng` | xoshiro256\*\* seeded through SplitMix64. Pinned by a test, because changing it would break old seeds. |

## Disk fault model

A write changes what reads see immediately and is queued until `sync` makes it durable. On a crash every queued write is resolved independently and in random order: it survives, survives torn (a random subset of its 512-byte sectors), or is dropped. Sectors are atomic. A file that was never synced disappears.

| Fault | `FaultConfig` field | Behaviour |
| --- | --- | --- |
| Lost write | `lost_write` | The write is acknowledged and stays visible, but never becomes durable, even after a successful `sync`. |
| Torn write | `torn_write` | A crash keeps only some sectors of a pending write. |
| Reordered persistence | `crash_survive` | A crash keeps an arbitrary subset of pending writes, in any order. |
| Sync error | `sync_error` | `sync` fails and the writes it covered are discarded (Linux "fsyncgate" behaviour). |
| Full disk | `capacity` | Writes that grow the disk past capacity fail with `DiskError::Full`. |

`FaultConfig::default()` is an honest disk: crashes drop and tear unsynced writes, but synced data is never lost. Correct code must pass every seed against it.

## Writing a simulation test

```rust
use urdr_sim::{FaultConfig, Runner};

#[test]
fn wal_survives_crashes() {
    Runner::new("wal_survives_crashes")
        .faults(FaultConfig::default())
        .check_determinism(true)
        .run(|sim| {
            // 1. Start the workload as tasks on sim.handle(), using sim.disk().
            // 2. sim.handle().run_for(random duration); sim.crash();
            // 3. Recover from sim.disk() and check the invariant.
            Ok(())
        });
}
```

Name the runner after the test function, so the printed replay command (`URDR_SIM_SEED=0x… cargo test <name>`) selects it.

| Variable | Effect |
| --- | --- |
| `URDR_SIM_SEED` | Replay one seed (hex with `0x`, or decimal). |
| `URDR_SIM_RUNS` | Number of seeds per sweep (default 100). |
| `URDR_SIM_BASE_SEED` | Start the sweep somewhere else, for nightly exploration. |

## Rules for code under simulation

- Take time, randomness, spawning and I/O from injected handles. Never spawn threads, read `std::time`, call `tokio` directly, or let `HashMap` iteration order affect behaviour.
- Never hold a page latch or other guard across `.await`. Mark latch scopes as no-await zones (`SimHandle::no_await_zone`, or register a counter with `SimHandle::set_no_await_check`); the executor fails any run that suspends inside one.
- Fixing a page is async; reading or writing an already-fixed page is plain synchronous code (agreed with the storage lane).

## Relation to `urdr-io`

`urdr-io` (layer 3) cannot depend on `urdr-sim` (test layer). Once P0-15 defines the async file trait in `urdr-io`, `urdr-sim` will implement it on `SimDisk`, so storage crates run unchanged on real and simulated disks.

## Acceptance test

`crates/urdr-sim/tests/toy_kv.rs` runs a toy key-value store (append-only log plus two checksummed metadata slots) with four concurrent writers, crashes it at a random time and checks that every acknowledged put survives. With an honest disk every seed passes. With `lost_write = 0.02` the store reports "lost write detected" on recovery, and replaying the failing seed reproduces the identical failure and trace hash.
