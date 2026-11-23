// The particles of the login screen's left half (docs/studio/design.md):
// a plain simulation with no DOM, run in a worker (`sim.worker.ts`).
//
// Every particle is a small disc of light in the picture's 800 × 900 units.
// Each step it is
// - carried by a slow current: a swirling part (it moves light around
//   without bunching it) and a gathering part (it draws light together into
//   clouds), both sums of a few travelling waves, so the current never
//   repeats;
// - pushed apart from every particle closer than `radius`, as two soft
//   balls that overlap push each other out (a collision);
// - slowed towards the current by drag.
// A press gives the particles near it a kick, out and around; the kick then
// spreads through the crowd by those collisions and is calmed by drag.
//
// Finding the particles that touch is the costly part. Comparing every pair
// costs N² (64 million pairs for 8,000 particles); instead the particles are
// sorted into a grid of cells one `radius` wide, each step, and every
// particle looks only in its own cell and the eight around it.

/** The picture's size, in its own units. */
export const W = 800;
export const H = 900;
/** The most particles Studio's simulation holds (the governor's ceiling). */
export const MAX_PARTICLES = 8000;
/** Floats per particle in a frame: x, y, brightness, press light, the
 * light of drops and veins of their own, and the current where it is (so
 * a particle can be drawn as a streak along it). */
export const STRIDE = 7;

export interface Params {
  /** Particles closer than this (units) push each other apart. */
  radius: number;
  /** How hard they push (units/s² at full overlap). */
  stiffness: number;
  /** Particles relax towards the current with this time constant (s). */
  drag: number;
  /** The swirling current's speed (units/s) and wavelength (units). */
  swirl: number;
  swirlScale: number;
  /** The gathering current's speed (units/s) and wavelength (units). */
  gather: number;
  gatherScale: number;
  /** How fast the currents change (1 is the design's pace). */
  pace: number;
  /** A press: kick speed (units/s), its radius (units), how much of it is
   * out rather than around, and how long the light it adds lasts (s). */
  kick: number;
  kickRadius: number;
  kickOut: number;
  glowTime: number;
  /** Now and then, on its own: a soft drop (about every `dropEvery` s, at
   * `dropStrength` of a press), and a bright vein (about every `flowEvery`
   * s) of light given to the particles along a stretch `flowLength` long
   * and `flowWidth` wide, which the current then carries. 0 turns one off. */
  dropEvery: number;
  dropStrength: number;
  flowEvery: number;
  flowLength: number;
  flowWidth: number;
  /** How bright drops and veins of their own get (a press is 1), and how
   * long their light takes to swell in (s), so they arrive gently. */
  autoLight: number;
  swell: number;
  /** A steady drift under the current (units per second), and its heading
   * in degrees: 0 is to the right, 90 straight up. */
  drift: number;
  driftAngle: number;
}

export const DEFAULTS: Params = {
  radius: 10,
  stiffness: 960,
  drag: 0.55,
  swirl: 32,
  swirlScale: 500,
  gather: 20,
  gatherScale: 420,
  pace: 1,
  kick: 110,
  kickRadius: 29,
  kickOut: 0.3,
  glowTime: 2,
  dropEvery: 6,
  dropStrength: 0.5,
  flowEvery: 9,
  flowLength: 520,
  flowWidth: 50,
  autoLight: 1.45,
  swell: 1.95,
  drift: 10.5,
  driftAngle: 25,
};

/** One travelling wave of a current. */
interface Wave {
  kx: number;
  ky: number;
  w: number;
  phase: number;
  amp: number;
}

/** A small seeded random generator (mulberry32), so a start can be
 * repeated in tests. */
export function random(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export class Sim {
  params: Params;
  /** The particles that are shown; the rest fade out and stop. */
  target: number;
  /** Particles in use: shown ones, plus ones still fading out. */
  live: number;
  time: number;

  readonly x: Float32Array;
  readonly y: Float32Array;
  readonly vx: Float32Array;
  readonly vy: Float32Array;
  /** Each particle's own brightness, twinkle rate and phase. */
  readonly base: Float32Array;
  readonly rate: Float32Array;
  readonly phase: Float32Array;
  /** Light added by presses; it fades by `glowTime`. */
  readonly energy: Float32Array;
  /** 0 to 1: particles fade in when added and out when dropped. */
  readonly fade: Float32Array;
  /** Light still to swell in, from drops and veins of their own. */
  readonly charge: Float32Array;
  /** Light of drops and veins of their own, kept apart from presses so it
   * can be drawn as a lighter glow; it fades by `glowTime`. */
  readonly glow: Float32Array;
  /** The current at each particle, as of the last step. */
  readonly fu: Float32Array;
  readonly fv: Float32Array;

  private rnd: () => number;
  /** Seconds until the next drop and vein of their own. */
  private nextDrop: number;
  private nextFlow: number;
  /** How stirred the picture is by presses (1 right after one, fading by
   * `glowTime`); drops and veins of their own leave it alone. */
  private stir = 0;
  private swirlWaves: Wave[] = [];
  private gatherWaves: Wave[] = [];
  // The grid: for each cell, where its particles start in `order`.
  private cols = 0;
  private rows = 0;
  private start = new Int32Array(1);
  private fill = new Int32Array(1);
  private order: Int32Array;
  private cellOf: Int32Array;
  private ax: Float32Array;
  private ay: Float32Array;
  /** The most particles this simulation holds. */
  readonly capacity: number;

  constructor(count: number, params: Params = DEFAULTS, seed = 1, capacity = MAX_PARTICLES) {
    this.params = { ...params };
    this.capacity = capacity;
    const floats = () => new Float32Array(capacity);
    this.x = floats();
    this.y = floats();
    this.vx = floats();
    this.vy = floats();
    this.base = floats();
    this.rate = floats();
    this.phase = floats();
    this.energy = floats();
    this.fade = floats();
    this.charge = floats();
    this.glow = floats();
    this.fu = floats();
    this.fv = floats();
    this.ax = floats();
    this.ay = floats();
    this.order = new Int32Array(capacity);
    this.cellOf = new Int32Array(capacity);
    const rnd = random(seed);
    this.rnd = rnd;
    for (let i = 0; i < capacity; i++) {
      this.x[i] = rnd() * W;
      this.y[i] = rnd() * H;
      this.base[i] = 0.35 + 0.65 * rnd() ** 2;
      this.rate[i] = 0.4 + 1.2 * rnd();
      this.phase[i] = rnd() * Math.PI * 2;
    }
    const waves = (n: number) =>
      Array.from({ length: n }, (_, k) => {
        const angle = rnd() * Math.PI * 2;
        const scale = 0.6 + 0.8 * rnd();
        return { kx: Math.cos(angle) / scale, ky: Math.sin(angle) / scale, w: (0.04 + 0.05 * rnd()) * (k % 2 ? -1 : 1), phase: rnd() * 6.283, amp: 1 / (k + 1) };
      });
    this.swirlWaves = waves(3);
    this.gatherWaves = waves(2);
    this.time = rnd() * 1000;
    this.nextDrop = this.wait(this.params.dropEvery);
    this.nextFlow = this.wait(this.params.flowEvery) * 0.3;
    this.target = Math.min(capacity, Math.max(0, Math.round(count)));
    this.live = this.target;
    this.fade.fill(1, 0, this.target);
    this.grid();
  }

  /** Show `count` particles: added ones fade in, dropped ones fade out. */
  setTarget(count: number) {
    count = Math.min(this.capacity, Math.max(0, Math.round(count)));
    for (let i = this.live; i < count; i++) {
      this.fade[i] = 0;
      this.vx[i] = 0;
      this.vy[i] = 0;
      this.energy[i] = 0;
      this.charge[i] = 0;
      this.glow[i] = 0;
    }
    this.target = count;
    this.live = Math.max(this.live, count);
  }

  setParams(params: Partial<Params>) {
    this.params = { ...this.params, ...params };
    this.nextDrop = Math.min(this.nextDrop, this.wait(this.params.dropEvery));
    this.nextFlow = Math.min(this.nextFlow, this.wait(this.params.flowEvery));
    this.grid();
  }

  private grid() {
    const r = Math.max(2, this.params.radius);
    this.cols = Math.ceil(W / r);
    this.rows = Math.ceil(H / r);
    const cells = this.cols * this.rows;
    if (this.start.length !== cells + 1) {
      this.start = new Int32Array(cells + 1);
      this.fill = new Int32Array(cells);
    }
  }

  /** The current at (x, y), into `out`. */
  private current(x: number, y: number, out: { u: number; v: number }) {
    const p = this.params;
    const t = this.time * p.pace;
    let u = 0;
    let v = 0;
    // Swirl: the curl of a stream function, so it moves without bunching.
    const ks = (2 * Math.PI) / p.swirlScale;
    for (const w of this.swirlWaves) {
      const c = Math.cos(ks * (w.kx * x + w.ky * y) + w.w * t + w.phase) * w.amp;
      u += c * w.ky;
      v -= c * w.kx;
    }
    u *= p.swirl;
    v *= p.swirl;
    // Gather: down the slope of a potential, so light collects into clouds.
    const kg = (2 * Math.PI) / p.gatherScale;
    let gu = 0;
    let gv = 0;
    for (const w of this.gatherWaves) {
      const c = Math.cos(kg * (w.kx * x + w.ky * y) + w.w * t + w.phase) * w.amp;
      gu -= c * w.kx;
      gv -= c * w.ky;
    }
    const a = (p.driftAngle * Math.PI) / 180;
    out.u = u + gu * p.gather + Math.cos(a) * p.drift;
    out.v = v + gv * p.gather - Math.sin(a) * p.drift;
  }

  /** A random wait around `every` seconds (from half to one and a half). */
  private wait(every: number): number {
    return every > 0 ? every * (0.5 + this.rnd()) : Infinity;
  }

  /** A press at (x, y): a kick out and around, and a little light. Drops
   * of the simulation's own pass `press` false. */
  kickAt(x: number, y: number, strength = 1, press = true) {
    const p = this.params;
    if (press) this.stir = 1;
    const R = p.kickRadius;
    for (let i = 0; i < this.live; i++) {
      let dx = this.x[i]! - x;
      let dy = this.y[i]! - y;
      const d2 = dx * dx + dy * dy;
      if (d2 > 9 * R * R) continue;
      const d = Math.sqrt(d2) || 1;
      dx /= d;
      dy /= d;
      const f = strength * Math.exp(-d2 / (2 * R * R));
      const s = p.kick * f;
      this.vx[i]! += s * (p.kickOut * dx - (1 - p.kickOut) * dy);
      this.vy[i]! += s * (p.kickOut * dy + (1 - p.kickOut) * dx);
      if (press) this.energy[i] = Math.min(1.5, this.energy[i]! + f);
      else this.charge[i]! += (f / Math.max(0.01, strength)) * p.autoLight;
    }
  }

  /** A drag through (x, y) at (mx, my) units/s: nearby particles are pulled
   * along with it. */
  stirAt(x: number, y: number, mx: number, my: number) {
    const R = this.params.kickRadius * 0.6;
    this.stir = 1;
    for (let i = 0; i < this.live; i++) {
      const dx = this.x[i]! - x;
      const dy = this.y[i]! - y;
      const d2 = dx * dx + dy * dy;
      if (d2 > 9 * R * R) continue;
      const w = 0.5 * Math.exp(-d2 / (2 * R * R));
      this.vx[i]! += (mx - this.vx[i]!) * w;
      this.vy[i]! += (my - this.vy[i]!) * w;
      this.energy[i] = Math.min(1.5, this.energy[i]! + w * 0.5);
    }
  }

  /** A bright vein through (x, y), along the current there: the
   * particles near a stretch `flowLength` long get light, fading towards
   * the stretch's ends and sides, and the current carries them on. */
  flowAt(x: number, y: number) {
    const p = this.params;
    const flow = { u: 0, v: 0 };
    this.current(x, y, flow);
    const speed = Math.hypot(flow.u, flow.v) || 1;
    const ux = flow.u / speed;
    const uy = flow.v / speed;
    const half = p.flowLength / 2;
    const w = p.flowWidth;
    for (let i = 0; i < this.live; i++) {
      const dx = this.x[i]! - x;
      const dy = this.y[i]! - y;
      const along = dx * ux + dy * uy;
      const across = -dx * uy + dy * ux;
      if (Math.abs(along) > half || Math.abs(across) > 3 * w) continue;
      const f = Math.cos(((along / half) * Math.PI) / 2) ** 2 * Math.exp(-(across * across) / (2 * w * w));
      this.charge[i]! += f * p.autoLight;
    }
  }

  /** Advance by `dt` seconds, in steps short enough to stay stable. */
  step(dt: number) {
    const most = 1 / 45;
    for (let left = dt; left > 1e-6; left -= most) this.substep(Math.min(most, left));
  }

  private substep(dt: number) {
    const p = this.params;
    const n = this.live;
    const { x, y, vx, vy, ax, ay, cellOf, order, start, fill } = this;
    const r = Math.max(2, p.radius);
    const cols = this.cols;
    const rows = this.rows;
    this.time += dt;
    this.stir *= Math.exp(-dt / Math.max(0.05, p.glowTime));
    // Drops and veins of the simulation's own.
    this.nextDrop -= dt;
    if (this.nextDrop <= 0) {
      this.kickAt(this.rnd() * W, this.rnd() * H, p.dropStrength, false);
      this.nextDrop = this.wait(p.dropEvery);
    }
    this.nextFlow -= dt;
    if (this.nextFlow <= 0) {
      this.flowAt(this.rnd() * W, this.rnd() * H);
      this.nextFlow = this.wait(p.flowEvery);
    }

    // Sort the particles into cells (a counting sort: count, add up, place).
    start.fill(0);
    for (let i = 0; i < n; i++) {
      const cx = Math.min(cols - 1, Math.max(0, (x[i]! / r) | 0));
      const cy = Math.min(rows - 1, Math.max(0, (y[i]! / r) | 0));
      const c = cy * cols + cx;
      cellOf[i] = c;
      start[c + 1]!++;
    }
    for (let c = 0; c < cols * rows; c++) start[c + 1]! += start[c]!;
    fill.set(start.subarray(0, cols * rows));
    for (let i = 0; i < n; i++) order[fill[cellOf[i]!]!++] = i;

    // Collisions: each particle against those in its own and nearby cells.
    // The picture wraps around at its edges, so the neighbours do too.
    const r2 = r * r;
    const k = p.stiffness;
    for (let i = 0; i < n; i++) {
      let fx = 0;
      let fy = 0;
      const xi = x[i]!;
      const yi = y[i]!;
      const c = cellOf[i]!;
      const cx = c % cols;
      const cy = (c / cols) | 0;
      for (let oy = -1; oy <= 1; oy++) {
        let ny = cy + oy;
        let shiftY = 0;
        if (ny < 0) {
          ny += rows;
          shiftY = -H;
        } else if (ny >= rows) {
          ny -= rows;
          shiftY = H;
        }
        for (let ox = -1; ox <= 1; ox++) {
          let nx = cx + ox;
          let shiftX = 0;
          if (nx < 0) {
            nx += cols;
            shiftX = -W;
          } else if (nx >= cols) {
            nx -= cols;
            shiftX = W;
          }
          const cell = ny * cols + nx;
          for (let s = start[cell]!, e = start[cell + 1]!; s < e; s++) {
            const j = order[s]!;
            if (j === i) continue;
            const dx = xi - (x[j]! + shiftX);
            const dy = yi - (y[j]! + shiftY);
            const d2 = dx * dx + dy * dy;
            if (d2 >= r2 || d2 === 0) continue;
            const d = Math.sqrt(d2);
            // Fading particles push softly, so one fading in on top of
            // another eases it aside instead of knocking it away.
            const push = (k * (r - d) * this.fade[j]!) / (r * d);
            fx += dx * push;
            fy += dy * push;
          }
        }
      }
      ax[i] = fx * this.fade[i]!;
      ay[i] = fy * this.fade[i]!;
    }

    // Move: collisions, drag towards the current, then wrap at the edges.
    const flow = { u: 0, v: 0 };
    const relax = 1 - Math.exp(-dt / Math.max(0.05, p.drag));
    const glow = Math.exp(-dt / Math.max(0.05, p.glowTime));
    const swell = 1 - Math.exp(-dt / Math.max(0.05, p.swell));
    const fadeStep = dt / 0.8;
    for (let i = 0; i < n; i++) {
      this.current(x[i]!, y[i]!, flow);
      this.fu[i] = flow.u;
      this.fv[i] = flow.v;
      let u = vx[i]! + ax[i]! * dt;
      let v = vy[i]! + ay[i]! * dt;
      u += (flow.u - u) * relax;
      v += (flow.v - v) * relax;
      // No particle outruns the picture in a frame.
      const speed = Math.hypot(u, v);
      if (speed > 900) {
        u *= 900 / speed;
        v *= 900 / speed;
      }
      vx[i] = u;
      vy[i] = v;
      let nx = x[i]! + u * dt;
      let ny = y[i]! + v * dt;
      if (nx < 0) nx += W;
      else if (nx >= W) nx -= W;
      if (ny < 0) ny += H;
      else if (ny >= H) ny -= H;
      x[i] = nx;
      y[i] = ny;
      // Press light fades; light of their own swells in from the charge,
      // then fades the same way.
      const add = this.charge[i]! * swell;
      this.charge[i]! -= add;
      this.energy[i]! *= glow;
      this.glow[i] = Math.min(1.5, this.glow[i]! * glow + add);
      this.fade[i] = i < this.target ? Math.min(1, this.fade[i]! + fadeStep) : Math.max(0, this.fade[i]! - fadeStep);
    }
    // Drop the particles that have faded out.
    while (this.live > this.target && this.fade[this.live - 1]! <= 0) this.live--;
  }

  /** Write the particles into `out` (`STRIDE` floats each); returns how many. */
  write(out: Float32Array): number {
    const n = Math.min(this.live, (out.length / STRIDE) | 0);
    const t = this.time;
    for (let i = 0; i < n; i++) {
      const o = i * STRIDE;
      out[o] = this.x[i]!;
      out[o + 1] = this.y[i]!;
      out[o + 2] = this.base[i]! * (0.78 + 0.22 * Math.sin(t * this.rate[i]! + this.phase[i]!)) * this.fade[i]!;
      out[o + 3] = this.energy[i]! * this.fade[i]!;
      out[o + 4] = this.glow[i]! * this.fade[i]!;
      out[o + 5] = this.fu[i]!;
      out[o + 6] = this.fv[i]!;
    }
    return n;
  }

  /** How stirred the picture is by presses and drags: 1 right after one,
   * fading to 0 by `glowTime`. */
  stirred(): number {
    return this.stir;
  }
}
