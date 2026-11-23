// How many particles this machine can afford: the governor of the login
// screen's particles (docs/studio/design.md).
//
// It starts from what the browser says about the machine, then watches two
// clocks: how long apart frames arrive, and how long the worker takes per
// step. When either stays too slow for a while it drops to about 60% of the
// particles; when both stay comfortable for longer it adds a quarter more.
// It changes slowly both ways, and waits after each change, so it does not
// bounce between two counts. If even `MIN` particles stay too slow, it stops
// the animation for good and the picture holds still.

export const MIN = 1000;
export const MAX = 8000;
/** Below about 28 frames a second (a frame every 36 ms) is too slow. */
const SLOW_FRAME_MS = 36;
/** Above about 50 frames a second there is room for more. */
const FAST_FRAME_MS = 20;
/** The worker's step should leave it idle most of the time. */
const SLOW_STEP_MS = 12;
const FAST_STEP_MS = 5;
/** How long a state must last before the governor acts (ms). */
const SLOW_FOR = 2000;
const STOP_FOR = 3000;
const FAST_FOR = 5000;
/** After a change (and at the start), how long to let things settle (ms). */
const SETTLE = 1500;

export type Verdict = "same" | "fewer" | "more" | "stop";

export interface Hints {
  cores?: number;
  memoryGb?: number;
  saveData?: boolean;
}

/** Where to start, from what the browser says about the machine. */
export function startingCount({ cores = 4, memoryGb, saveData }: Hints): number {
  let n = cores <= 2 ? 2000 : cores <= 4 ? 3500 : 5000;
  if (memoryGb !== undefined && memoryGb <= 2) n = Math.min(n, 2000);
  if (saveData) n = Math.min(n, 1500);
  return Math.max(MIN, Math.min(MAX, n));
}

export class Governor {
  count: number;
  stopped = false;
  private frameMs = 16.7;
  private stepMs = 2;
  private slowSince: number | null = null;
  private fastSince: number | null = null;
  private quietUntil: number;

  /** The most particles this governor will grow to. */
  readonly max: number;

  constructor(count: number, now: number, max = MAX) {
    this.max = Math.max(MIN, max);
    this.count = Math.max(MIN, Math.min(this.max, Math.round(count)));
    this.quietUntil = now + SETTLE;
  }

  /** One frame: `interval` since the last one and the worker's last `step`,
   * in ms. Returns what to do; `count` already holds the new count. */
  frame(interval: number, step: number, now: number): Verdict {
    if (this.stopped) return "stop";
    // A long gap is the tab coming back from the background, not slowness.
    if (interval > 250) {
      this.quietUntil = now + SETTLE;
      return "same";
    }
    this.frameMs += (interval - this.frameMs) * 0.1;
    this.stepMs += (step - this.stepMs) * 0.1;
    if (now < this.quietUntil) return "same";

    const slow = this.frameMs > SLOW_FRAME_MS || this.stepMs > SLOW_STEP_MS;
    const fast = this.frameMs < FAST_FRAME_MS && this.stepMs < FAST_STEP_MS;
    this.slowSince = slow ? (this.slowSince ?? now) : null;
    this.fastSince = fast ? (this.fastSince ?? now) : null;

    if (this.slowSince !== null) {
      if (this.count > MIN && now - this.slowSince >= SLOW_FOR) {
        this.count = Math.max(MIN, Math.round(this.count * 0.6));
        return this.changed(now, "fewer");
      }
      if (this.count <= MIN && now - this.slowSince >= STOP_FOR) {
        this.stopped = true;
        return "stop";
      }
    }
    if (this.fastSince !== null && this.count < this.max && now - this.fastSince >= FAST_FOR) {
      this.count = Math.min(this.max, Math.round(this.count * 1.25));
      return this.changed(now, "more");
    }
    return "same";
  }

  private changed(now: number, verdict: Verdict): Verdict {
    this.slowSince = null;
    this.fastSince = null;
    this.quietUntil = now + SETTLE;
    return verdict;
  }
}
