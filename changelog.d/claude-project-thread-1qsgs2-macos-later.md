- `urdr-engine`: an open transaction is idle from the end of its last step,
  not its start, and a step that reached the database's thread runs before
  the thread looks for idle transactions again. A slow step, such as a store
  on macOS where syncing to disk is slow, could make the next step find its
  transaction rolled back (`urdr:TXN0003`) although it came within the idle
  timeout; the 0.5.0 release run's `an_idle_transaction_is_rolled_back` test
  failed that way on macOS.
- Release workflow: macOS is tested and built by the new **Release (macOS)**
  workflow, as Windows is by **Release (Windows)**. A macOS failure no longer
  stops the release: the macOS binaries are left out, the draft says they are
  pending, and **Release (macOS)** started by hand with the tag adds them once
  they pass. Started with no tag, it only runs the macOS tests.
