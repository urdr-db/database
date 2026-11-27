- `urdr-xq-exec`: the threads that help with the divided loops of a run
  live as long as the evaluation, not as long as one loop (decision
  `values-per-thread`, step 4; follows P1-05). A helper reads the run's
  dynamic context, its global variables and its `memo` results once and
  keeps the indexes it builds, and a loop that is divided starts a
  thread only when none is free. The helpers end when the evaluation
  does; a kept run has none waiting. Results do not change.
