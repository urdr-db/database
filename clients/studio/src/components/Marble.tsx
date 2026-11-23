// The phthalo shimmer of the login screen's left half (docs/studio/design.md).
//
// A small WebGL shader draws a soft glow seen through fine, twinkling grain
// (see `GLOW` and `FRAGMENT`); it keeps changing and never loops back to a
// start. A press stirs the water under the light: a coarse fluid simulation
// on the CPU (`Bath`) swirls the water around the press, the swirl spreads
// through the water and is slowed by drag until it stops, and the light is
// carried along with the water and stays where it ended (it eases back over
// a minute or so). Dragging stirs the water the same way.
//
// With reduced motion the shader draws one still frame and nothing moves;
// without WebGL2 a still SVG glow shows instead.
import { useEffect, useRef, useState } from "react";

/** The picture's size, in its own units; the half shows it as `slice`. */
const W = 800;
const H = 900;
/** The fluid grid: one cell is `CELL` picture units. */
const CELL = 10;
const GX = W / CELL;
const GY = H / CELL;
/** Water slows by drag with this time constant, in seconds. */
const DRAG = 0.75;
/** How much the push spreads through the water (viscosity, units²/s). */
const VISCOSITY = 450;
/** Stirred light eases back to the picture with this time constant, in seconds. */
const MEMORY = 45;
/** A press's stir: peak speed (units/s), its radius, and how much it pushes
 * out rather than swirls (a strong push out carves a round hole). */
const DROP_SPEED = 75;
const DROP_RADIUS = 84;
const DROP_OUT = 0.2;
/** Canvas pixels per CSS pixel, at most. */
const RESOLUTION = 1;
/** The glow is drawn this many times coarser each way, then stretched. */
const GLOW_DIV = 8;
/** The water counts as still below this speed (units/s). */
const STILL = 1;
/** No water moves faster than this, and no light is carried further (units). */
const MAX_SPEED = 600;
const MAX_REACH = 400;
/** The longest single simulation step, in seconds. */
const MAX_STEP = 0.05;
/** The most simulated time one frame may cover, in seconds. */
const MAX_FRAME = 0.25;

const VERTEX = `#version 300 es
in vec2 a;
void main() { gl_Position = vec4(a, 0.0, 1.0); }`;


// Shimmer: a slow glow field, itself gently warped, seen through fine grain
// that keeps twinkling. Every layer walks through 3D noise along its third
// axis (time), so nothing ever loops back to a start.
//
// Two passes keep it cheap. The glow is soft, so it is drawn into a small
// texture (`GLOW_DIV` times smaller each way, so 1/64 of the pixels) where
// its ten noise lookups per pixel cost little, and stretched smoothly over
// the half. Only the grain, two noise lookups, runs at full resolution.
const COMMON = `#version 300 es
precision highp float;
uniform vec4 uView;   // picture x0, y0, units per pixel, target height
uniform float uTime;  // seconds
uniform sampler2D uStir;
out vec4 o;

// Integer hash (PCG): exact at any coordinate, unlike the usual sin() hash.
vec3 h3(vec3 p) {
  uvec3 v = uvec3(ivec3(p)) * 1664525u + 1013904223u;
  v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
  v ^= v >> 16u;
  v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
  return vec3(v) * (2.0 / 4294967295.0) - 1.0;
}
// Gradient noise, about -1 to 1.
float noise(vec3 p) {
  vec3 i = floor(p);
  vec3 f = fract(p);
  vec3 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  return mix(mix(mix(dot(h3(i), f), dot(h3(i + vec3(1, 0, 0)), f - vec3(1, 0, 0)), u.x),
                 mix(dot(h3(i + vec3(0, 1, 0)), f - vec3(0, 1, 0)), dot(h3(i + vec3(1, 1, 0)), f - vec3(1, 1, 0)), u.x), u.y),
             mix(mix(dot(h3(i + vec3(0, 0, 1)), f - vec3(0, 0, 1)), dot(h3(i + vec3(1, 0, 1)), f - vec3(1, 0, 1)), u.x),
                 mix(dot(h3(i + vec3(0, 1, 1)), f - vec3(0, 1, 1)), dot(h3(i + vec3(1, 1, 1)), f - vec3(1, 1, 1)), u.x), u.y), u.z);
}
// This pixel's place in the picture, where the water carried it from.
vec2 at() {
  vec2 p = vec2(uView.x + gl_FragCoord.x * uView.z, uView.y + (uView.w - gl_FragCoord.y) * uView.z);
  return p + texture(uStir, p / vec2(${W}.0, ${H}.0)).rg;
}
`;

/** The glow pass: large soft clouds that drift and fold, 0 to 1 in red. */
const GLOW = `${COMMON}
float fbm(vec3 p, int n) {
  float s = 0.0, a = 0.5;
  for (int i = 0; i < 4; i++) {
    if (i >= n) break;
    s += a * noise(p);
    p = p * 2.03 + vec3(1.7, 9.2, 0.0);
    a *= 0.5;
  }
  return s;
}
void main() {
  vec2 q = at() / 500.0;
  float t = uTime;
  vec2 w = vec2(fbm(vec3(q, t * 0.02), 3), fbm(vec3(q + 7.0, t * 0.02), 3));
  o = vec4(smoothstep(-0.18, 0.28, fbm(vec3(q + 0.6 * w, t * 0.025), 4)), 0.0, 0.0, 1.0);
}`;

/** The picture pass: the glow, through two layers of twinkling grain. */
const FRAGMENT = `${COMMON}
uniform sampler2D uGlow;
uniform vec2 uSize;   // target size in pixels

// Viridian, from the design references: a near-black teal ground, deep teal
// shadows, viridian glow and rare jade highlights; never mint or cyan.
const vec3 BG = vec3(0.008, 0.035, 0.032);
const vec3 SHADOW = vec3(0.02, 0.16, 0.16);
const vec3 VIRIDIAN = vec3(0.05, 0.50, 0.38);
const vec3 JADE = vec3(0.12, 0.62, 0.48);

void main() {
  vec2 p = at();
  float t = uTime;
  float glow = texture(uGlow, gl_FragCoord.xy / uSize).r;
  float grain = 0.5 + 0.5 * (noise(vec3(p / 5.5, t * 0.6)) * 0.6 + noise(vec3(p / 2.7 + 31.0, t * 0.9)) * 0.4);
  float sparkle = smoothstep(0.62, 0.9, grain) * glow * glow;
  vec3 col = BG + mix(SHADOW, VIRIDIAN, glow) * glow * (0.95 + 0.6 * grain);
  col += JADE * sparkle * 0.45;
  o = vec4(col, 1.0);
}`;

/** The water of the marbling bath, on a coarse grid: its velocity, and for
 * each cell how far the light there was carried (the offset back to where it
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
  /** The furthest any light is carried, after the last step. */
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
        this.u[c] = clamp(this.u[c]! + s * (DROP_OUT * dx - dy), MAX_SPEED);
        this.v[c] = clamp(this.v[c]! + s * (DROP_OUT * dy + dx), MAX_SPEED);
      }
    }
    this.speed = Math.max(this.speed, STILL * 2);
  }

  /** Whether the water still moves. */
  get moving() {
    return this.speed > STILL;
  }

  /** Whether the water still moves or any light is still carried. */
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
        // The water carries its own speed and the light.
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

function compile(gl: WebGL2RenderingContext, fragment: string): WebGLProgram | null {
  const program = gl.createProgram();
  for (const [type, source] of [
    [gl.VERTEX_SHADER, VERTEX],
    [gl.FRAGMENT_SHADER, fragment],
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
  // Whether the shader draws the light; until then, and without WebGL2, the
  // still SVG picture shows.
  const [live, setLive] = useState(false);

  useEffect(() => {
    const el = canvas.current;
    const half = el?.parentElement?.parentElement;
    const gl = el?.getContext("webgl2", { alpha: false, antialias: false, depth: false, powerPreference: "low-power" });
    if (!el || !half || !gl) return;
    const glowProgram = compile(gl, GLOW);
    const program = compile(gl, FRAGMENT);
    if (!program || !glowProgram) return;
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    for (const prog of [glowProgram, program]) {
      const a = gl.getAttribLocation(prog, "a");
      gl.enableVertexAttribArray(a);
      gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
    }
    const texture = (unit: number) => {
      const t = gl.createTexture();
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, t);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      return t;
    };
    // Unit 1: the glow, drawn by the first pass. Unit 0: the water's offsets.
    const glowTexture = texture(1);
    const glowTarget = gl.createFramebuffer();
    texture(0);
    const bath = new Bath();
    const upload = () => gl.texImage2D(gl.TEXTURE_2D, 0, gl.RG16F, GX, GY, 0, gl.RG, gl.FLOAT, bath.offset);
    upload();
    const uniforms = (prog: WebGLProgram) => ({
      view: gl.getUniformLocation(prog, "uView"),
      time: gl.getUniformLocation(prog, "uTime"),
    });
    const glowU = uniforms(glowProgram);
    const mainU = uniforms(program);
    gl.useProgram(glowProgram);
    gl.uniform1i(gl.getUniformLocation(glowProgram, "uStir"), 0);
    gl.useProgram(program);
    gl.uniform1i(gl.getUniformLocation(program, "uStir"), 0);
    gl.uniform1i(gl.getUniformLocation(program, "uGlow"), 1);
    const uSize = gl.getUniformLocation(program, "uSize");

    // The picture's units per CSS pixel and its top left corner, as the
    // SVG's `xMidYMid slice` places it.
    let view = { x0: 0, y0: 0, k: 1 };
    let glowSize = [1, 1];
    const resize = () => {
      const { width, height } = half.getBoundingClientRect();
      const s = Math.max(width / W, height / H) || 1;
      view = { x0: W / 2 - width / (2 * s), y0: H / 2 - height / (2 * s), k: 1 / s };
      const scale = Math.min(RESOLUTION, window.devicePixelRatio || 1);
      el.width = Math.max(1, Math.round(width * scale));
      el.height = Math.max(1, Math.round(height * scale));
      glowSize = [Math.ceil(el.width / GLOW_DIV), Math.ceil(el.height / GLOW_DIV)];
      gl.activeTexture(gl.TEXTURE1);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, glowSize[0]!, glowSize[1]!, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, glowTarget);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, glowTexture, 0);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.activeTexture(gl.TEXTURE0);
      // The glow texture covers exactly the canvas, a little coarser.
      gl.useProgram(glowProgram);
      gl.uniform4f(glowU.view, view.x0, view.y0, (view.k * width) / el.width * (el.width / glowSize[0]!), glowSize[1]!);
      gl.useProgram(program);
      gl.uniform4f(mainU.view, view.x0, view.y0, (view.k * width) / el.width, el.height);
      gl.uniform2f(uSize, el.width, el.height);
    };
    // Each visit starts somewhere else in the noise; it is never at a start.
    let time = Math.random() * 1000;
    const draw = () => {
      gl.useProgram(glowProgram);
      gl.uniform1f(glowU.time, time);
      gl.bindFramebuffer(gl.FRAMEBUFFER, glowTarget);
      gl.viewport(0, 0, glowSize[0]!, glowSize[1]!);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      gl.useProgram(program);
      gl.uniform1f(mainU.time, time);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, el.width, el.height);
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
      // While the water moves, every frame; the slow drift and the light
      // easing back need only about 30 frames a second.
      if (!bath.moving && now - drawn < 32) return;
      // The water follows the clock, not the frame rate: a slow frame is
      // simulated in several short steps, each short enough for the
      // viscosity step to stay stable, so the light settles in the same time
      // on a slow machine.
      const elapsed = Math.min(MAX_FRAME, (now - drawn) / 1000);
      drawn = now;
      time += elapsed;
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
          {/* Without WebGL2: a still, grain-less glow of the same colours. */}
          <filter id="ink" x="0" y="0" width="100%" height="100%" colorInterpolationFilters="sRGB">
            <feTurbulence type="fractalNoise" baseFrequency="0.0022" numOctaves={4} seed={7} />
            <feColorMatrix type="matrix" values="0.05 0 0 0 -0.02  1.1 0 0 0 -0.42  0.85 0 0 0 -0.32  0 0 0 0 1" />
          </filter>
        </defs>
        <rect width="800" height="900" fill="#020908" />
        {/* The still picture, until (or unless) the shader draws the light. */}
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
