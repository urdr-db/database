# Crash-injection harness (`urdr-crashtest`)

`urdr-crashtest` runs a workload in a child process, kills it, restarts it on the same data directory and checks an invariant after every kill. It runs on Linux in CI for every pull request, and on macOS and Windows in the release workflow (see [CI](../ci.md)). It implements work package P0-05.

## How it works

`CrashTest::run(workload, verify)` is called from a `#[test]` function. In the parent it re-executes the current test binary with `--exact <name>` and `URDR_CRASHTEST_CHILD=<name>`; in that child the same call runs `workload` and exits. Each round:

1. The child starts on the shared data directory, recovers, and works. It calls `Worker::ack(op)` once an operation is durable and `Worker::crash_point()` where a crash is interesting.
2. The round ends in one of two ways, chosen from the seed:
   - **timer kill:** the parent kills the child after a random delay (`SIGKILL` on Unix, `TerminateProcess` on Windows);
   - **crash point:** the child calls `abort()` at the *n*-th crash point. This is exactly reproducible.
3. The parent calls `verify` with the data directory and every acknowledgement so far.

On failure the panic message gives the seed, the round, the kept data directory and the replay command (`URDR_CRASHTEST_SEED=0x… cargo test <name>`). `URDR_CRASHTEST_ROUNDS` overrides the number of rounds.

## What it does and does not cover

A killed process loses nothing the OS already accepted, so these tests find bugs in what the process does: acknowledging before `fsync`, writing in the wrong order, and failing to recover half-written files. Power loss, torn sectors and lost writes in the device are covered by the simulated disk in `urdr-sim` (see `simulation.md`).

## Acceptance tests

`crates/urdr-crashtest/tests/toy_store.rs`:

- `toy_store_survives_kills`: an append-only, checksummed, fsync-per-record store survives 12 rounds of kills, with every acknowledged record present after each one.
- `detects_ack_before_write`: a store that acknowledges before writing is caught.
