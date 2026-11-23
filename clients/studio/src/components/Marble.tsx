// The marbled phthalo-and-ink illustration of the login screen's left half
// (docs/studio/design.md).
//
// The ink is drawn by a small WebGL shader: the same veins as the still SVG
// picture below it, bent by a slowly changing warp that never repeats, so
// the paint keeps mixing and never jumps back to a start. A press drops
// into the bath: a coarse fluid simulation on the CPU (`Bath`) pushes the
// water out from the drop, the push spreads through the water and is slowed
// by drag until it stops, and the ink is carried along with the water and
// stays mixed where it ended (it eases back over a minute or so, so the
// picture never wears out). Dragging stirs the water the same way.
//
// With reduced motion the shader draws one still frame and nothing moves;
// without WebGL2 the still SVG picture shows instead.
import { useEffect, useRef, useState } from "react";

/** The picture's size, in its own units; the half shows it as `slice`. */
const W = 800;
const H = 900;
/** The fluid grid: one cell is `CELL` picture units. */
const CELL = 10;
const GX = W / CELL;
const GY = H / CELL;
/** How fast the paint mixes on its own (warp noise units per second). */
const FLOW = 0.0085;
/** Water slows by drag with this time constant, in seconds. */
const DRAG = 0.75;
/** How much the push spreads through the water (viscosity, units²/s). */
const VISCOSITY = 450;
/** Mixed ink eases back to the picture with this time constant, in seconds. */
const MEMORY = 45;
/** A drop's push: peak speed (units/s), radius of the push and its swirl. */
const DROP_SPEED = 130;
const DROP_RADIUS = 60;
const DROP_SWIRL = 0.9;
/** Canvas pixels per CSS pixel; the ink is soft, so a little under one. */
const RESOLUTION = 0.6;
/** The water counts as still below this speed (units/s). */
const STILL = 1;
/** No water moves faster than this, and no ink is carried further (units). */
const MAX_SPEED = 600;
const MAX_REACH = 400;
/** The longest single simulation step, in seconds. */
const MAX_STEP = 0.05;
/** The most simulated time one frame may cover, in seconds. */
const MAX_FRAME = 0.25;

const VERTEX = `#version 300 es
in vec2 a;
void main() { gl_Position = vec4(a, 0.0, 1.0); }`;

// The veins replicate the still SVG filter: a fractal noise, the same
// colour matrix and the same tables, displaced by a turbulence warp. The
// warp's noise is 3D and walks slowly along its third axis, so it changes
// without ever looping.
const FRAGMENT = `#version 300 es
precision highp float;
uniform vec4 uView;   // picture x0, y0, units per canvas pixel, canvas height
uniform float uTime;  // warp noise units
uniform sampler2D uStir;
out vec4 o;

vec3 h3(vec3 p) {
  p = vec3(dot(p, vec3(127.1, 311.7, 74.7)), dot(p, vec3(269.5, 183.3, 246.1)), dot(p, vec3(113.5, 271.9, 124.6)));
  return -1.0 + 2.0 * fract(sin(p) * 43758.5453123);
}
float noise(vec3 p) {
  vec3 i = floor(p);
  vec3 f = fract(p);
  vec3 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  return mix(mix(mix(dot(h3(i), f), dot(h3(i + vec3(1, 0, 0)), f - vec3(1, 0, 0)), u.x),
                 mix(dot(h3(i + vec3(0, 1, 0)), f - vec3(0, 1, 0)), dot(h3(i + vec3(1, 1, 0)), f - vec3(1, 1, 0)), u.x), u.y),
             mix(mix(dot(h3(i + vec3(0, 0, 1)), f - vec3(0, 0, 1)), dot(h3(i + vec3(1, 0, 1)), f - vec3(1, 0, 1)), u.x),
                 mix(dot(h3(i + vec3(0, 1, 1)), f - vec3(0, 1, 1)), dot(h3(i + vec3(1, 1, 1)), f - vec3(1, 1, 1)), u.x), u.y), u.z);
}

float table6(float x, float a, float b, float c, float d, float e, float f) {
  float t = clamp(x, 0.0, 1.0) * 5.0;
  float k = min(floor(t), 4.0);
  float v0 = k < 1.0 ? a : k < 2.0 ? b : k < 3.0 ? c : k < 4.0 ? d : e;
  float v1 = k < 1.0 ? b : k < 2.0 ? c : k < 3.0 ? d : k < 4.0 ? e : f;
  return mix(v0, v1, t - k);
}
float table8(float x, float a, float b, float c, float d, float e, float f, float g, float h) {
  float t = clamp(x, 0.0, 1.0) * 7.0;
  float k = min(floor(t), 6.0);
  float v0 = k < 1.0 ? a : k < 2.0 ? b : k < 3.0 ? c : k < 4.0 ? d : k < 5.0 ? e : k < 6.0 ? f : g;
  float v1 = k < 1.0 ? b : k < 2.0 ? c : k < 3.0 ? d : k < 4.0 ? e : k < 5.0 ? f : k < 6.0 ? g : h;
  return mix(v0, v1, t - k);
}

void main() {
  vec2 p = vec2(uView.x + gl_FragCoord.x * uView.z, uView.y + (uView.w - gl_FragCoord.y) * uView.z);
  // Where the water carried this ink from.
  p += texture(uStir, p / vec2(${W}.0, ${H}.0)).rg;

  // The warp: turbulence (sums of |noise|), one per axis.
  vec2 w = vec2(0.0);
  float amp = 1.0;
  vec2 f = vec2(0.0016, 0.0030);
  for (int i = 0; i < 3; i++) {
    float z = uTime * (1.0 + 0.37 * float(i));
    w.x += abs(noise(vec3(p * f, z))) * amp;
    w.y += abs(noise(vec3(p * f + 17.3, z + 5.1))) * amp;
    f *= 2.0;
    amp *= 0.5;
  }
  p += 220.0 * (w * 0.62 - 0.5);

  // The veins: fractal noise through the SVG's colour matrix and tables.
  float n = 0.0;
  amp = 1.0;
  f = vec2(0.0022, 0.0042);
  for (int i = 0; i < 6; i++) {
    n += noise(vec3(p * f, 3.7 + float(i) * 1.9)) * amp;
    f *= 2.0;
    amp *= 0.5;
  }
  float c = (n * 1.5 + 1.0) * 0.5 + 0.06;
  float g = clamp(1.25 * c - 0.42, 0.0, 1.0);
  float b = clamp(1.05 * c - 0.36, 0.0, 1.0);
  o = vec4(
    table6(0.01, 0.0, 0.02, 0.01, 0.06, 0.02, 0.01),
    table8(g, 0.02, 0.10, 0.05, 0.42, 0.12, 0.04, 0.30, 0.08),
    table8(b, 0.02, 0.09, 0.05, 0.34, 0.10, 0.04, 0.25, 0.07),
    1.0);
  // Smooth noise peaks a little lower than the SVG's; lift it to match.
  o.rgb *= 1.12;
}`;

/** The water of the marbling bath, on a coarse grid: its velocity, and for
 * each cell how far the ink there was carried (the offset back to where it
 * came from), both in picture units. */
export class Bath {
  readonly u = new Float32Array(GX * GY);
  readonly v = new Float32Array(GX * GY);
  /** Interleaved x, y offsets, ready to upload as an RG texture. */
  offset = new Float32Array(GX * GY * 2);
  private tu = new Float32Array(GX * GY);
  private tv = new Float32Array(GX * GY);
  private to = new Float32Array(GX * GY * 2);
  /** The fastest the water moves, after the last step. */
  speed = 0;
  /** The furthest any ink is carried, after the last step. */
  reach = 0;

  /** A stir at (x, y) moving by (mx, my) picture units per second: the
   * water near the stick is dragged towards the stick's speed. */
  stir(x: number, y: number, mx: number, my: number) {
    const r0 = DROP_RADIUS * 0.7;
    const reach = r0 * 2.5;
    const x0 = Math.max(0, Math.floor((x - reach) / CELL));
    const x1 = Math.min(GX - 1, Math.ceil((x + reach) / CELL));
    const y0 = Math.max(0, Math.floor((y - reach) / CELL));
    const y1 = Math.min(GY - 1, Math.ceil((y + reach) / CELL));
    for (let j = y0; j <= y1; j++) {
      for (let i = x0; i <= x1; i++) {
        const dx = (i + 0.5) * CELL - x;
        const dy = (j + 0.5) * CELL - y;
        const w = 0.6 * Math.exp(-(dx * dx + dy * dy) / (2 * r0 * r0));
        const c = j * GX + i;
        this.u[c]! += (mx - this.u[c]!) * w;
        this.v[c]! += (my - this.v[c]!) * w;
      }
    }
    this.speed = Math.max(this.speed, STILL * 2);
  }

  /** A drop at (x, y): water pushed out from it, turned a little. */
  drop(x: number, y: number) {
    const reach = DROP_RADIUS * 2.5;
    const x0 = Math.max(0, Math.floor((x - reach) / CELL));
    const x1 = Math.min(GX - 1, Math.ceil((x + reach) / CELL));
    const y0 = Math.max(0, Math.floor((y - reach) / CELL));
    const y1 = Math.min(GY - 1, Math.ceil((y + reach) / CELL));
    for (let j = y0; j <= y1; j++) {
      for (let i = x0; i <= x1; i++) {
        const dx = (i + 0.5) * CELL - x;
        const dy = (j + 0.5) * CELL - y;
        const r = Math.hypot(dx, dy);
        if (r > reach || r === 0) continue;
        const s = (DROP_SPEED * Math.exp(0.5 - (r * r) / (2 * DROP_RADIUS * DROP_RADIUS))) / DROP_RADIUS;
        const c = j * GX + i;
        // Out and turned; a drop on fast water adds to it, up to a limit.
        this.u[c] = clamp(this.u[c]! + s * (dx - DROP_SWIRL * dy), MAX_SPEED);
        this.v[c] = clamp(this.v[c]! + s * (dy + DROP_SWIRL * dx), MAX_SPEED);
      }
    }
    this.speed = Math.max(this.speed, STILL * 2);
  }

  /** Whether the water still moves. */
  get moving() {
    return this.speed > STILL;
  }

  /** Whether the water still moves or any ink is still carried. */
  get busy() {
    return this.speed > STILL || this.reach > 0.25;
  }

  /** Advance by `dt` seconds. */
  step(dt: number) {
    const { u, v, tu, tv, offset, to } = this;
    const k = dt / CELL;
    const nu = (VISCOSITY * dt) / (CELL * CELL);
    const drag = Math.exp(-dt / DRAG);
    const relax = Math.exp(-dt / MEMORY);
    let speed = 0;
    let reach = 0;
    for (let j = 0; j < GY; j++) {
      for (let i = 0; i < GX; i++) {
        const c = j * GX + i;
        // Where the water in this cell was a moment ago (in cells).
        const sx = i - u[c]! * k;
        const sy = j - v[c]! * k;
        // The water carries its own speed and the ink.
        const au = sample(u, sx, sy);
        const av = sample(v, sx, sy);
        // Viscosity spreads the push to the neighbours.
        const l = j * GX + Math.max(0, i - 1);
        const r = j * GX + Math.min(GX - 1, i + 1);
        const t = Math.max(0, j - 1) * GX + i;
        const b = Math.min(GY - 1, j + 1) * GX + i;
        const nuu = au + nu * (u[l]! + u[r]! + u[t]! + u[b]! - 4 * u[c]!);
        const nvv = av + nu * (v[l]! + v[r]! + v[t]! + v[b]! - 4 * v[c]!);
        tu[c] = nuu * drag;
        tv[c] = nvv * drag;
        speed = Math.max(speed, Math.abs(tu[c]), Math.abs(tv[c]));
        const ox = clamp((sample2(offset, sx, sy, 0) - u[c]! * dt) * relax, MAX_REACH);
        const oy = clamp((sample2(offset, sx, sy, 1) - v[c]! * dt) * relax, MAX_REACH);
        to[2 * c] = ox;
        to[2 * c + 1] = oy;
        reach = Math.max(reach, Math.abs(ox), Math.abs(oy));
      }
    }
    u.set(tu);
    v.set(tv);
    [this.offset, this.to] = [to, offset];
    this.speed = speed;
    this.reach = reach;
    if (!this.busy) {
      u.fill(0);
      v.fill(0);
      this.offset.fill(0);
      this.reach = 0;
    }
  }
}

function clamp(x: number, limit: number): number {
  return Math.max(-limit, Math.min(limit, x));
}

/** Bilinear sample of a GX×GY field at cell coordinates, clamped to the edge. */
function sample(f: Float32Array, x: number, y: number): number {
  x = Math.min(GX - 1, Math.max(0, x));
  y = Math.min(GY - 1, Math.max(0, y));
  const i = Math.min(GX - 2, Math.floor(x));
  const j = Math.min(GY - 2, Math.floor(y));
  const fx = x - i;
  const fy = y - j;
  const c = j * GX + i;
  return (f[c]! * (1 - fx) + f[c + 1]! * fx) * (1 - fy) + (f[c + GX]! * (1 - fx) + f[c + GX + 1]! * fx) * fy;
}

/** `sample` of one channel of an interleaved two-channel field. */
function sample2(f: Float32Array, x: number, y: number, ch: number): number {
  x = Math.min(GX - 1, Math.max(0, x));
  y = Math.min(GY - 1, Math.max(0, y));
  const i = Math.min(GX - 2, Math.floor(x));
  const j = Math.min(GY - 2, Math.floor(y));
  const fx = x - i;
  const fy = y - j;
  const c = (j * GX + i) * 2 + ch;
  const d = GX * 2;
  return (f[c]! * (1 - fx) + f[c + 2]! * fx) * (1 - fy) + (f[c + d]! * (1 - fx) + f[c + d + 2]! * fx) * fy;
}

function compile(gl: WebGL2RenderingContext): WebGLProgram | null {
  const program = gl.createProgram();
  for (const [type, source] of [
    [gl.VERTEX_SHADER, VERTEX],
    [gl.FRAGMENT_SHADER, FRAGMENT],
  ] as const) {
    const shader = gl.createShader(type);
    if (!shader) return null;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) return null;
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  return gl.getProgramParameter(program, gl.LINK_STATUS) ? program : null;
}

export function Marble() {
  const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  const canvas = useRef<HTMLCanvasElement>(null);
  // Whether the shader draws the ink; until then, and without WebGL2, the
  // still SVG picture shows.
  const [live, setLive] = useState(false);

  useEffect(() => {
    const el = canvas.current;
    const half = el?.parentElement?.parentElement;
    const gl = el?.getContext("webgl2", { alpha: false, antialias: false, depth: false, powerPreference: "low-power" });
    if (!el || !half || !gl) return;
    const program = compile(gl);
    if (!program) return;
    gl.useProgram(program);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const a = gl.getAttribLocation(program, "a");
    gl.enableVertexAttribArray(a);
    gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    const bath = new Bath();
    const upload = () => gl.texImage2D(gl.TEXTURE_2D, 0, gl.RG16F, GX, GY, 0, gl.RG, gl.FLOAT, bath.offset);
    upload();
    const uView = gl.getUniformLocation(program, "uView");
    const uTime = gl.getUniformLocation(program, "uTime");

    // The picture's units per CSS pixel and its top left corner, as the
    // SVG's `xMidYMid slice` places it.
    let view = { x0: 0, y0: 0, k: 1 };
    const resize = () => {
      const { width, height } = half.getBoundingClientRect();
      const s = Math.max(width / W, height / H) || 1;
      view = { x0: W / 2 - width / (2 * s), y0: H / 2 - height / (2 * s), k: 1 / s };
      const scale = Math.min(RESOLUTION, window.devicePixelRatio || 1);
      el.width = Math.max(1, Math.round(width * scale));
      el.height = Math.max(1, Math.round(height * scale));
      gl.viewport(0, 0, el.width, el.height);
      gl.uniform4f(uView, view.x0, view.y0, (view.k * width) / el.width, el.height);
    };
    // The warp starts somewhere different each visit; it is never at a start.
    let time = Math.random() * 100;
    const draw = () => {
      gl.uniform1f(uTime, time);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    };
    resize();
    draw();
    setLive(true);
    if (still) {
      const ro = new ResizeObserver(() => {
        resize();
        draw();
      });
      ro.observe(half);
      return () => ro.disconnect();
    }

    let frame = 0;
    let drawn = performance.now();
    let visible = true;
    const tick = (now: number) => {
      frame = requestAnimationFrame(tick);
      if (!visible) {
        drawn = now;
        return;
      }
      // While the water moves, every frame; the slow drift and the ink
      // easing back need only about 30 frames a second.
      if (!bath.moving && now - drawn < 32) return;
      // The water follows the clock, not the frame rate: a slow frame is
      // simulated in several short steps, each short enough for the
      // viscosity step to stay stable, so the ink settles in the same time
      // on a slow machine.
      const elapsed = Math.min(MAX_FRAME, (now - drawn) / 1000);
      drawn = now;
      time += elapsed * FLOW;
      if (bath.busy) {
        for (let left = elapsed; left > 1e-6 && bath.busy; left -= MAX_STEP) {
          bath.step(Math.min(MAX_STEP, left));
        }
        upload();
        el.dataset.water = bath.moving ? "moving" : "still";
      }
      draw();
    };
    frame = requestAnimationFrame(tick);

    // A press drops into the water; dragging stirs it.
    const at = (e: PointerEvent) => {
      const r = half.getBoundingClientRect();
      return [view.x0 + (e.clientX - r.left) * view.k, view.y0 + (e.clientY - r.top) * view.k] as const;
    };
    let held: { x: number; y: number; t: number } | null = null;
    const onDown = (e: PointerEvent) => {
      if (e.button !== 0) return;
      const [x, y] = at(e);
      bath.drop(x, y);
      el.dataset.water = "moving";
      held = { x, y, t: e.timeStamp };
    };
    const onMove = (e: PointerEvent) => {
      if (!held || !(e.buttons & 1)) return;
      const [x, y] = at(e);
      const dt = Math.max(0.008, (e.timeStamp - held.t) / 1000);
      const cap = 900;
      const mx = Math.max(-cap, Math.min(cap, (x - held.x) / dt));
      const my = Math.max(-cap, Math.min(cap, (y - held.y) / dt));
      bath.stir(x, y, mx, my);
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
      draw();
    });
    ro.observe(half);
    const io = new IntersectionObserver(([entry]) => {
      visible = entry?.isIntersecting ?? true;
    });
    io.observe(half);
    const onLost = (e: Event) => {
      e.preventDefault();
      cancelAnimationFrame(frame);
      setLive(false);
    };
    el.addEventListener("webglcontextlost", onLost);
    return () => {
      cancelAnimationFrame(frame);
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
          <filter id="ink" x="0" y="0" width="100%" height="100%" colorInterpolationFilters="sRGB">
            <feTurbulence type="fractalNoise" baseFrequency="0.0022 0.0042" numOctaves={6} seed={11} result="base" />
            <feColorMatrix
              in="base"
              type="matrix"
              values="0 0 0 0 0.01  1.25 0 0 0 -0.42  1.05 0 0 0 -0.36  0 0 0 0 1"
              result="col"
            />
            <feComponentTransfer in="col" result="veins">
              <feFuncR type="table" tableValues="0 0.02 0.01 0.06 0.02 0.01" />
              <feFuncG type="table" tableValues="0.02 0.10 0.05 0.42 0.12 0.04 0.30 0.08" />
              <feFuncB type="table" tableValues="0.02 0.09 0.05 0.34 0.10 0.04 0.25 0.07" />
            </feComponentTransfer>
            <feTurbulence type="turbulence" baseFrequency="0.0016 0.0030" numOctaves={3} seed={4} result="warp" />
            <feDisplacementMap in="veins" in2="warp" scale={220} xChannelSelector="R" yChannelSelector="G" />
          </filter>
        </defs>
        <rect width="800" height="900" fill="#06100D" />
        {/* The still picture, until (or unless) the shader draws the ink. */}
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
