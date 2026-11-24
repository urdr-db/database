// How far presses and drags have pulled the ink (docs/studio/design.md):
// a displacement, in picture units, for every CELL × CELL patch of the
// picture. A click turns the curves around it a little; a drag pulls them
// along its path and curls them on either side, as in marbling. What is
// drawn eases towards the pull, and the pull drifts back to nothing.
//
// The grid covers the visible part of the picture, from its top left
// corner, so positions are in picture units from that corner.
import { H, INK, W, type InkSettings } from "./settings";

/** Picture units per patch. */
export const CELL = 5;

export class Pull {
  /** Patches across and down. */
  gx = W / CELL;
  gy = H / CELL;
  /** What is drawn: x, y for each patch, row by row from the top. */
  shown = new Float32Array(this.gx * this.gy * 2);
  private pull = new Float32Array(this.gx * this.gy * 2);
  private spare = new Float32Array(this.gx * this.gy * 2);
  /** Whether anything is pulled, so the texture needs updating. */
  active = false;
  /** Whether the drawn ink is still catching up with a press or drag. */
  moving = false;

  constructor(private settings: InkSettings = INK) {}

  /** Cover a visible part `width` × `height` units large. Anything still
   * pulled is let go. */
  size(width: number, height: number) {
    const gx = Math.max(1, Math.ceil(width / CELL));
    const gy = Math.max(1, Math.ceil(height / CELL));
    if (gx === this.gx && gy === this.gy) return;
    this.gx = gx;
    this.gy = gy;
    this.shown = new Float32Array(gx * gy * 2);
    this.pull = new Float32Array(gx * gy * 2);
    this.spare = new Float32Array(gx * gy * 2);
    this.active = false;
    this.moving = false;
  }

  /** A click at (x, y): the curves around it turn a little. */
  twist(x: number, y: number) {
    const s = this.settings;
    this.each(x, y, (n, ox, oy, f) => {
      this.pull[n]! += -oy * f * s.twist;
      this.pull[n + 1]! += ox * f * s.twist;
    });
  }

  /** A drag through (x, y) that moved by (mx, my) since the last one. */
  drag(x: number, y: number, mx: number, my: number) {
    const s = this.settings;
    const len = Math.hypot(mx, my);
    if (len < 0.01 || s.drag <= 0) return;
    const cap = 2.5 * s.reach;
    this.each(x, y, (n, ox, oy, f) => {
      // Which side of the path this patch is on, for the curls.
      const side = (mx * oy - my * ox) / (len * s.reach);
      let px = this.pull[n]! + f * s.drag * (mx - s.curl * my * side);
      let py = this.pull[n + 1]! + f * s.drag * (my + s.curl * mx * side);
      const m = Math.hypot(px, py);
      if (m > cap) {
        px *= cap / m;
        py *= cap / m;
      }
      this.pull[n] = px;
      this.pull[n + 1] = py;
    });
  }

  /** Advance by `dt` seconds: the pull drifts back (blurred a little, to
   * stay smooth) and what is drawn eases towards it. */
  step(dt: number) {
    if (!this.active) return;
    const s = this.settings;
    const keep = Math.exp(-dt / Math.max(0.1, s.settle));
    const ease = s.ease > 0 ? 1 - Math.exp(-dt / s.ease) : 1;
    const { pull, spare, shown, gx: GX, gy: GY } = this;
    let most = 0;
    let lag = 0;
    for (let j = 0; j < GY; j++) {
      for (let i = 0; i < GX; i++) {
        const n = (j * GX + i) * 2;
        for (let a = 0; a < 2; a++) {
          const c = pull[n + a]!;
          const l = i > 0 ? pull[n - 2 + a]! : c;
          const r = i < GX - 1 ? pull[n + 2 + a]! : c;
          const u = j > 0 ? pull[n - GX * 2 + a]! : c;
          const d = j < GY - 1 ? pull[n + GX * 2 + a]! : c;
          const next = (c * 0.6 + (l + r + u + d) * 0.1) * keep;
          spare[n + a] = next;
          const was = shown[n + a]!;
          const now = was + (next - was) * ease;
          shown[n + a] = now;
          most = Math.max(most, Math.abs(now));
          lag = Math.max(lag, Math.abs(next - now) - 0.1 * Math.abs(next));
        }
      }
    }
    this.pull = spare;
    this.spare = pull;
    this.moving = lag > 0.5;
    if (most < 0.05) {
      this.pull.fill(0);
      shown.fill(0);
      this.active = false;
      this.moving = false;
    }
  }

  /** Calls `fn` for each patch near (x, y) with its index in the arrays,
   * its offset from (x, y) and a soft falloff (1 at the middle). */
  private each(x: number, y: number, fn: (n: number, ox: number, oy: number, f: number) => void) {
    const { gx: GX, gy: GY } = this;
    const R = this.settings.reach;
    const reach = R / CELL;
    const ci = x / CELL - 0.5;
    const cj = y / CELL - 0.5;
    for (let j = Math.max(0, Math.floor(cj - 2.5 * reach)); j < Math.min(GY, cj + 2.5 * reach); j++) {
      for (let i = Math.max(0, Math.floor(ci - 2.5 * reach)); i < Math.min(GX, ci + 2.5 * reach); i++) {
        const ox = (i - ci) * CELL;
        const oy = (j - cj) * CELL;
        fn((j * GX + i) * 2, ox, oy, Math.exp(-(ox * ox + oy * oy) / (2 * R * R)));
      }
    }
    this.active = true;
    this.moving = true;
  }
}
