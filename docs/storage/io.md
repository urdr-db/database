# Platform I/O (`urdr-io`)

All database file I/O goes through `urdr-io` (ARCHITECTURE.md invariant 4).
The write-ahead log and page store use its `Fs` and `File` traits; the
simulator in `urdr-sim` implements the same traits with a simulated disk.

## Contract

- **Owned buffers.** `read_at` and `write_at` take an `IoBuf` by value and
  return it with the result. With completion-based I/O (io_uring, IOCP) this
  stays sound when a future is dropped mid-operation.
- **Alignment.** `IoBuf` memory is aligned to 4096 bytes; offsets and
  lengths must be multiples of 4096. Anything else fails with
  `InvalidInput` before any I/O.
- **Durability.** A write is durable only after `sync_data` completes:
  `fdatasync` on Linux, `F_FULLFSYNC` on macOS (the standard library uses it
  for `sync_data`), `FlushFileBuffers` on Windows. Directory entry changes
  (create, rename, remove) are durable after `sync_dir` on the parent; on
  Windows that is a no-op because NTFS journals metadata.
- **Failed flush.** If `sync_data` fails, the file is poisoned: every later
  write, `set_len` and `sync_data` fails. On Linux the kernel may already
  have dropped the dirty pages and cleared the error, so retrying could
  report data as durable when it is not. Recovery means reopening the file
  and replaying the WAL.
- **Direct I/O.** `DirectIo::Prefer` (the default) bypasses the page cache
  where the file system allows it and falls back to cached I/O otherwise;
  `File::is_direct` reports which. Linux uses `O_DIRECT`, Windows
  `FILE_FLAG_NO_BUFFERING`, macOS `F_NOCACHE` (a caching hint, not true
  direct I/O). None of them makes a write durable by itself; Windows does
  not use `FILE_FLAG_WRITE_THROUGH`, which would wait for the disk on every
  page write when `sync_data` at commit already covers durability.
- **Async.** Futures need not be `Send`, so the simulator's single-threaded
  executor can drive them.

## Backends

| Backend | Platforms | Status |
| --- | --- | --- |
| Thread pool (`PoolFs`) | All; fallback where io_uring is unavailable | Done |
| io_uring (`UringFs`) | Linux | Done: one ring per `UringFs`, driven by a ring thread woken through an eventfd; metadata calls use a small thread pool |
| IOCP (`IocpFs`) | Windows | Done: overlapped `ReadFile`/`WriteFile` on one completion port per `IocpFs`; `FlushFileBuffers` and metadata calls use a small thread pool |
| Simulated disk (`SimFs`) | `urdr-sim` | Done: in-memory, with crash, directory-durability and sync-failure injection; see `docs/testing/simulation.md` |

## Test suite

`urdr_io::testsuite` (feature `testsuite`) holds the cases every backend
must pass; `io_test_suite!` turns them into tests. The pool backend's tests
run in the system temp directory, or in `URDR_IO_TEST_DIR` if set, and
require direct I/O to work there. On tmpfs, point `URDR_IO_TEST_DIR` at a
real disk.
