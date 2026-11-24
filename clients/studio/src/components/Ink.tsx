// Studio's marbled ink (docs/studio/design.md): green ink with blue pools
// and fine combed hairs, slowly drifting on a dark ground. A click turns
// the curves around it a little and a drag pulls them along; they drift
// back on their own.
//
// `Ink` fills its positioned parent (see `.ink` in app.css) and listens for
// presses on that parent, so content laid over it (on the login screen, the
// brand and the wordmark) does not block a drag. Use it wherever the illustration belongs:
// the login screen's left half and the desktop app's splash screen.
//
// It draws on the GPU (`ink/render.ts`); the CPU only moves the pull grid
// (`ink/pull.ts`) while a press or drag settles. It draws at most 30 frames
// a second while nothing is pulled, and fewer, simpler frames when the
// machine is slow; if even the simplest frames are too slow it stops
// drifting and draws only while a press or drag settles. With reduced motion it draws one still frame and does not
// react; without WebGL2 a still SVG glow of the same colours shows.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Pull } from "./ink/pull";
import { InkPainter, type Quality } from "./ink/render";
import { H, INK, W, type InkSettings } from "./ink/settings";

/** From richest to cheapest; the last is the fewest pixels and samples. */
const LEVELS: (Quality & { ratio: number })[] = [
  { field: 0.25, steps: 14, ratio: 1 },
  { field: 0.25, steps: 8, ratio: 0.75 },
  { field: 0.125, steps: 5, ratio: 0.5 },
];
/** Frames further apart than this, on average, are too slow (ms). */
const SLOW_MS = 40;
/** How long frames must stay slow before the ink gets simpler (ms). */
const SLOW_FOR = 2000;
/** At most this many CSS pixels for each unit of the picture. */
const MAX_SCALE = 1.5;

/** While nothing is pulled, frames at most this often (ms). */
const IDLE_MS = 33;
/** The time the still frame (reduced motion) shows, in seconds. */
const STILL_AT = 10;

export interface InkProps {
  /** The look; Studio's own by default. */
  settings?: InkSettings;
  className?: string;
  /** Drawn over the ink, such as a vignette. */
  children?: ReactNode;
}

export function Ink({ settings = INK, className, children }: InkProps) {
  const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  const canvas = useRef<HTMLCanvasElement>(null);
  // Whether the ink is drawn; until then, and without WebGL2, the still SVG
  // glow shows.
  const [live, setLive] = useState(false);

  useEffect(() => {
    const el = canvas.current;
    const host = el?.parentElement?.parentElement;
    const gl = el?.getContext("webgl2", { alpha: false, antialias: false, depth: false, powerPreference: "low-power" });
    if (!el || !host || !gl) return;
    const painter = InkPainter.create(gl);
    if (!painter) return;

    let level = 0;
    // The visible part of the picture, as `xMidYMid slice` places it, and
    // the picture's units per CSS pixel.
    let view: [number, number, number, number] = [0, 0, W, H];
    let unit = 1;
    const pull = new Pull(settings);
    const resize = () => {
      const { width, height } = host.getBoundingClientRect();
      // Cover the window, but on a large one show more of the ink rather
      // than ever larger shapes.
      const s = Math.min(Math.max(width / W, height / H), MAX_SCALE) || 1;
      unit = 1 / s;
      view = [W / 2 - width / (2 * s), H / 2 - height / (2 * s), width / s, height / s];
      const ratio = Math.min(LEVELS[level]!.ratio, window.devicePixelRatio || 1);
      el.width = Math.max(1, Math.round(width * ratio));
      el.height = Math.max(1, Math.round(height * ratio));
      painter.quality = LEVELS[level]!;
      pull.size(view[2], view[3]);
      painter.resize(el.width, el.height, view, pull);
    };
    resize();

    if (still) {
      const paint = () => painter.draw(STILL_AT, settings);
      paint();
      el.dataset.motion = "still";
      setLive(true);
      const ro = new ResizeObserver(() => {
        resize();
        paint();
      });
      ro.observe(host);
      return () => ro.disconnect();
    }

    el.dataset.motion = "running";
    let time = STILL_AT;
    let last = performance.now();
    let drawn = 0;
    let slowMs = 16.7;
    let slowSince: number | null = null;
    let quietUntil = last + 1500;
    let visible = true;
    let stopped = false;
    // Whether the ink drifts on its own; on a machine too slow even for the
    // simplest frames it holds still and only follows presses.
    let drifting = true;
    let frame = 0;
    const tick = (now: number) => {
      frame = requestAnimationFrame(tick);
      const interval = now - last;
      last = now;
      if (!visible) return;
      // Presses settle at their own pace however slow the frames are.
      const dt = Math.min(interval, 250) / 1000;
      pull.step(dt);
      el.dataset.ink = pull.moving ? "moving" : "still";
      if (!drifting) {
        // Held still: draw only while a press or drag settles.
        if (pull.active) {
          painter.pull(pull);
          painter.draw(time, settings);
        }
        return;
      }
      // A long gap is the tab coming back, not slowness.
      if (interval > 250) {
        quietUntil = now + 1500;
        return;
      }
      time += dt;
      // Slow frames: make the ink simpler, and hold it still if it already is.
      slowMs += (interval - slowMs) * 0.1;
      if (now > quietUntil) {
        slowSince = slowMs > SLOW_MS ? (slowSince ?? now) : null;
        if (slowSince !== null && now - slowSince > SLOW_FOR) {
          slowSince = null;
          quietUntil = now + 1500;
          if (level < LEVELS.length - 1) {
            level++;
            el.dataset.quality = String(level);
            resize();
          } else {
            drifting = false;
            el.dataset.motion = "stopped";
            return;
          }
        }
      }
      if (!pull.active && now - drawn < IDLE_MS) return;
      drawn = now;
      if (pull.active) painter.pull(pull);
      painter.draw(time, settings);
      setLive(true);
    };
    frame = requestAnimationFrame(tick);
    const stop = () => {
      stopped = true;
      cancelAnimationFrame(frame);
      el.dataset.motion = "stopped";
      el.dataset.ink = "still";
    };

    // A click twists the curves; a drag pulls them along.
    const at = (e: PointerEvent) => {
      const r = host.getBoundingClientRect();
      return [(e.clientX - r.left) * unit, (e.clientY - r.top) * unit] as const;
    };
    let held: readonly [number, number] | null = null;
    const onDown = (e: PointerEvent) => {
      if (e.button !== 0 || stopped) return;
      held = at(e);
      pull.twist(...held);
      el.dataset.ink = "moving";
    };
    const onMove = (e: PointerEvent) => {
      if (!held || stopped || !(e.buttons & 1)) return;
      const next = at(e);
      pull.drag(next[0], next[1], next[0] - held[0], next[1] - held[1]);
      held = next;
    };
    const onUp = () => {
      held = null;
    };
    host.addEventListener("pointerdown", onDown);
    host.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    const ro = new ResizeObserver(() => {
      resize();
      if (stopped) painter.draw(time, settings);
    });
    ro.observe(host);
    const io = new IntersectionObserver(([entry]) => {
      visible = entry?.isIntersecting ?? true;
    });
    io.observe(host);
    const onLost = (e: Event) => {
      e.preventDefault();
      stop();
      setLive(false);
    };
    el.addEventListener("webglcontextlost", onLost);
    return () => {
      stopped = true;
      cancelAnimationFrame(frame);
      host.removeEventListener("pointerdown", onDown);
      host.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      el.removeEventListener("webglcontextlost", onLost);
      ro.disconnect();
      io.disconnect();
    };
  }, [still, settings]);

  return (
    <div className={className ? `ink ${className}` : "ink"} aria-hidden="true">
      <svg viewBox="0 0 800 900" preserveAspectRatio="xMidYMid slice">
        <defs>
          {/* Without WebGL2: a still glow of the same colours. */}
          <filter id="ink-still" x="0" y="0" width="100%" height="100%" colorInterpolationFilters="sRGB">
            <feTurbulence type="fractalNoise" baseFrequency="0.0016 0.0036" numOctaves={4} seed={7} />
            <feColorMatrix type="matrix" values="0.05 0 0 0 -0.02  1.1 0 0 0 -0.42  0.6 0 0 0 -0.22  0 0 0 0 1" />
          </filter>
        </defs>
        <rect width="800" height="900" fill={settings.bg} />
        {!live && <rect x="-120" y="-120" width="1040" height="1140" filter="url(#ink-still)" />}
      </svg>
      <canvas ref={canvas} data-ink="still" style={{ opacity: live ? 1 : 0 }} />
      {children}
    </div>
  );
}
