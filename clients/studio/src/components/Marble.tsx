// The viridian particles of the login screen's left half
// (docs/studio/design.md).
//
// Thousands of small discs of light drift on a slow current and push each
// other apart where they crowd; light adds up where they gather, so they
// glow as clouds. A press kicks the particles near it out and around, and
// the kick spreads through the crowd by their collisions until drag calms
// it; a drag pulls them along. The simulation (`particles/sim.ts`) runs in a
// worker, `particles/render.ts` draws it, and `particles/governor.ts` picks
// how many particles this machine can afford, from 1,000 to 8,000, and stops
// the animation (the picture holds still) when even 1,000 are too many.
//
// With reduced motion one still frame is drawn and nothing moves; without
// WebGL2 or workers a still SVG glow shows instead.
import { useEffect, useRef, useState } from "react";
import { Governor, startingCount } from "./particles/governor";
import { PALETTE, Painter, type Look } from "./particles/render";
import { H, MAX_PARTICLES, STRIDE, Sim, W } from "./particles/sim";
import type { Frame, Request } from "./particles/sim.worker";

/** Canvas pixels per CSS pixel, at most. */
const RESOLUTION = 1;
/** The picture counts as stirred while any particle keeps this much of the
 * light a press gave it. */
const STIRRED = 0.1;
/** Light per particle at 4,000 particles; fewer particles each give more,
 * so the picture keeps its brightness as the count changes. */
const LIGHT = 3;
/** Sprite diameter, in picture units. */
const SPRITE = 60;
/** Above 1 darkens the thin places and edges of the whirl (`Look.contrast`). */
const CONTRAST = 1;
/** Particles for the still frame drawn with reduced motion. */
const STILL_COUNT = 4000;

const look = (count: number): Look => ({
  sprite: SPRITE,
  contrast: CONTRAST,
  light: (LIGHT * 4000) / Math.max(1, count),
  palette: PALETTE,
});

export function Marble() {
  const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  const canvas = useRef<HTMLCanvasElement>(null);
  // Whether the particles are drawn; until then, and without WebGL2 or
  // workers, the still SVG picture shows.
  const [live, setLive] = useState(false);

  useEffect(() => {
    const el = canvas.current;
    const half = el?.parentElement?.parentElement;
    const gl = el?.getContext("webgl2", { alpha: false, antialias: false, depth: false, powerPreference: "low-power" });
    if (!el || !half || !gl) return;
    const painter = Painter.create(gl);
    if (!painter) return;

    // The visible part of the picture, as the SVG's `xMidYMid slice` places
    // it, and the picture's units per CSS pixel.
    let view: [number, number, number, number] = [0, 0, W, H];
    let unit = 1;
    const resize = () => {
      const { width, height } = half.getBoundingClientRect();
      const s = Math.max(width / W, height / H) || 1;
      unit = 1 / s;
      view = [W / 2 - width / (2 * s), H / 2 - height / (2 * s), width / s, height / s];
      const scale = Math.min(RESOLUTION, window.devicePixelRatio || 1);
      el.width = Math.max(1, Math.round(width * scale));
      el.height = Math.max(1, Math.round(height * scale));
      painter.resize(el.width, el.height, view);
    };
    resize();

    // Reduced motion: settle a crowd on this thread and draw it once.
    if (still || typeof Worker !== "function") {
      if (!still) return;
      const sim = new Sim(STILL_COUNT, undefined, 7);
      sim.step(4);
      const data = new Float32Array(STILL_COUNT * STRIDE);
      const count = sim.write(data);
      const paint = () => painter.draw(data, count, look(count));
      paint();
      setLive(true);
      const ro = new ResizeObserver(() => {
        resize();
        paint();
      });
      ro.observe(half);
      return () => ro.disconnect();
    }

    const worker = new Worker(new URL("./particles/sim.worker.ts", import.meta.url), { type: "module" });
    const send = (request: Request, transfer: Transferable[] = []) => worker.postMessage(request, transfer);
    const nav = navigator as Navigator & { deviceMemory?: number; connection?: { saveData?: boolean } };
    const governor = new Governor(
      startingCount({ cores: nav.hardwareConcurrency, memoryGb: nav.deviceMemory, saveData: nav.connection?.saveData }),
      performance.now(),
    );
    send({ type: "init", count: governor.count, seed: (Math.random() * 2 ** 31) | 0 });
    el.dataset.particles = String(governor.count);
    el.dataset.motion = "running";

    // Two buffers take turns: the worker fills one while the other is drawn.
    const free: Float32Array[] = [new Float32Array(MAX_PARTICLES * STRIDE), new Float32Array(MAX_PARTICLES * STRIDE)];
    let pending = false;
    let shown: { data: Float32Array; count: number } | null = null;
    let stepMs = 0;
    let asked = performance.now();
    let visible = true;
    let stopped = false;
    worker.onmessage = ({ data }: MessageEvent<Frame>) => {
      if (stopped) return;
      pending = false;
      if (shown) free.push(shown.data);
      shown = { data: data.buffer, count: data.count };
      stepMs = data.stepMs;
      el.dataset.water = data.stirred > STIRRED ? "moving" : "still";
      painter.draw(data.buffer, data.count, look(governor.count));
      setLive(true);
    };

    let frame = 0;
    let last = performance.now();
    const tick = (now: number) => {
      frame = requestAnimationFrame(tick);
      const interval = now - last;
      last = now;
      if (!visible) {
        asked = now;
        return;
      }
      const verdict = governor.frame(interval, stepMs, now);
      if (verdict === "fewer" || verdict === "more") {
        send({ type: "target", count: governor.count });
        el.dataset.particles = String(governor.count);
      } else if (verdict === "stop") {
        // Too slow even with the fewest particles: hold the last frame.
        stop();
        return;
      }
      // One step in flight at a time.
      const buffer = pending ? undefined : free.pop();
      if (buffer) {
        pending = true;
        send({ type: "step", dt: (now - asked) / 1000, buffer }, [buffer.buffer]);
        asked = now;
      }
    };
    frame = requestAnimationFrame(tick);
    const stop = () => {
      stopped = true;
      cancelAnimationFrame(frame);
      worker.terminate();
      el.dataset.motion = "stopped";
      el.dataset.water = "still";
    };

    // A press kicks the particles; dragging pulls them along.
    const at = (e: PointerEvent) => {
      const r = half.getBoundingClientRect();
      return [view[0] + (e.clientX - r.left) * unit, view[1] + (e.clientY - r.top) * unit] as const;
    };
    let held: { x: number; y: number; t: number } | null = null;
    const onDown = (e: PointerEvent) => {
      if (e.button !== 0 || stopped) return;
      const [x, y] = at(e);
      send({ type: "kick", x, y });
      el.dataset.water = "moving";
      held = { x, y, t: e.timeStamp };
    };
    const onMove = (e: PointerEvent) => {
      if (!held || stopped || !(e.buttons & 1)) return;
      const [x, y] = at(e);
      const dt = Math.max(0.008, (e.timeStamp - held.t) / 1000);
      const cap = 900;
      const mx = Math.max(-cap, Math.min(cap, (x - held.x) / dt));
      const my = Math.max(-cap, Math.min(cap, (y - held.y) / dt));
      send({ type: "stir", x, y, mx, my });
      held = { x, y, t: e.timeStamp };
    };
    const onUp = () => {
      held = null;
    };
    half.addEventListener("pointerdown", onDown);
    half.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    const ro = new ResizeObserver(() => {
      resize();
      if (shown) painter.draw(shown.data, shown.count, look(governor.count));
    });
    ro.observe(half);
    const io = new IntersectionObserver(([entry]) => {
      visible = entry?.isIntersecting ?? true;
    });
    io.observe(half);
    const onLost = (e: Event) => {
      e.preventDefault();
      stop();
      setLive(false);
    };
    el.addEventListener("webglcontextlost", onLost);
    return () => {
      stopped = true;
      cancelAnimationFrame(frame);
      worker.terminate();
      half.removeEventListener("pointerdown", onDown);
      half.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      el.removeEventListener("webglcontextlost", onLost);
      ro.disconnect();
      io.disconnect();
    };
  }, [still]);

  return (
    <div className="marble" aria-hidden="true">
      <svg viewBox="0 0 800 900" preserveAspectRatio="xMidYMid slice">
        <defs>
          {/* Without WebGL2: a still, grain-less glow of the same colours. */}
          <filter id="ink" x="0" y="0" width="100%" height="100%" colorInterpolationFilters="sRGB">
            <feTurbulence type="fractalNoise" baseFrequency="0.0022" numOctaves={4} seed={7} />
            <feColorMatrix type="matrix" values="0.05 0 0 0 -0.02  1.1 0 0 0 -0.42  0.85 0 0 0 -0.32  0 0 0 0 1" />
          </filter>
        </defs>
        <rect width="800" height="900" fill="#020908" />
        {/* The still picture, until (or unless) the particles are drawn. */}
        {!live && <rect x="-120" y="-120" width="1040" height="1140" filter="url(#ink)" />}
      </svg>
      <canvas ref={canvas} data-water="still" style={{ opacity: live ? 1 : 0 }} />
      <svg viewBox="0 0 800 900" preserveAspectRatio="xMidYMid slice">
        <defs>
          <radialGradient id="vig" cx="40%" cy="38%" r="80%">
            <stop offset="0" stopColor="#000000" stopOpacity={0} />
            <stop offset="1" stopColor="#030605" stopOpacity={0.85} />
          </radialGradient>
          <filter id="grain">
            <feTurbulence type="fractalNoise" baseFrequency="0.9" numOctaves={2} seed={2} />
            <feColorMatrix type="matrix" values="0 0 0 0 1  0 0 0 0 1  0 0 0 0 1  0 0 0 0.05 0" />
          </filter>
        </defs>
        <rect width="800" height="900" fill="url(#vig)" />
        <rect width="800" height="900" filter="url(#grain)" />
      </svg>
    </div>
  );
}
