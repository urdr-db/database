// Draws Studio's marbled ink with WebGL2, in two passes.
//
// 1. The field, at a fraction of the canvas's resolution: domain-warped
//    noise gives how much ink lies at each point and where blue pools, and
//    the contours of a smoother version give the direction the ink flows.
//    Presses and drags displace where each point reads the field from.
// 2. The ink, at full resolution: fine hairs come from smearing a small
//    noise texture along the flow (a line integral convolution), and the
//    amounts become the ground, dark ink, greens and blue.
//
// Both passes are a single full-screen triangle; the CPU only uploads the
// pull grid while a press or drag is settling.
import { CELL, type Pull } from "./pull";
import { H, W, type InkSettings } from "./settings";

const QUAD = `#version 300 es
in vec2 q;
void main() { gl_Position = vec4(q, 0.0, 1.0); }`;

const NOISE = `
uniform float uSeed;
vec2 h2(vec2 p) {
  p = vec2(dot(p, vec2(127.1, 311.7)), dot(p, vec2(269.5, 183.3)));
  return -1.0 + 2.0 * fract(sin(p + uSeed) * 43758.5453);
}
float n(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  vec2 u = f * f * (3.0 - 2.0 * f);
  return mix(mix(dot(h2(i), f), dot(h2(i + vec2(1, 0)), f - vec2(1, 0)), u.x),
             mix(dot(h2(i + vec2(0, 1)), f - vec2(0, 1)), dot(h2(i + vec2(1, 1)), f - vec2(1, 1)), u.x), u.y);
}
const mat2 M = mat2(1.6, 1.2, -1.2, 1.6);
float fbm5(vec2 p) { float a = 0.5, s = 0.0; for (int i = 0; i < 5; i++) { s += a * n(p); p = M * p; a *= 0.5; } return s; }
float fbm2(vec2 p) { float a = 0.5, s = 0.0; for (int i = 0; i < 2; i++) { s += a * n(p); p = M * p; a *= 0.5; } return s; }
`;

const FIELD = `#version 300 es
precision highp float;
uniform vec4 uView;        // left, top, width, height of the visible picture (units)
uniform vec2 uRes;         // this pass's size, in pixels
uniform float uT, uScale, uStretch, uWarp, uTilt, uDrift;
uniform sampler2D uPull;   // how far presses and drags moved the ink (units)
uniform vec2 uPullSize;    // the units the pull grid covers, from the view's corner
out vec4 o;
${NOISE}
vec2 toField(vec2 u) {
  vec2 p = u / 900.0;
  float c = cos(uTilt), s = sin(uTilt);
  p = mat2(c, -s, s, c) * p;
  return p * uScale * vec2(1.0 / uStretch, 1.0) * 1.4 + vec2(uT * uDrift, 0.0);
}
vec2 warp(vec2 p) { return p + uWarp * vec2(fbm5(p + vec2(0.0, uT * 0.3)), fbm5(p + vec2(5.2, 1.3) - uT * 0.2)); }
float pools;
float field(vec2 p) {
  vec2 w = warp(p);
  pools = fbm5(w * 0.9 + vec2(3.3, 7.1) + uT * 0.1);
  vec2 r = vec2(fbm5(w + vec2(1.7, 9.2) + uT * 0.15), fbm5(w + vec2(8.3, 2.8)));
  return fbm5(w * vec2(0.7, 1.4) + uWarp * r);
}
float smoother(vec2 p) {
  vec2 w = p + uWarp * vec2(fbm2(p + vec2(0.0, uT * 0.3)), fbm2(p + vec2(5.2, 1.3) - uT * 0.2));
  return fbm2(w * vec2(0.7, 1.4));
}
void main() {
  vec2 uv = gl_FragCoord.xy / uRes;
  uv.y = 1.0 - uv.y;
  vec2 u = uView.xy + uv * uView.zw;
  // The ink here came from where a press or drag pulled it from.
  u -= texture(uPull, (u - uView.xy) / uPullSize).xy;
  vec2 p = toField(u);
  float f = field(p);
  // The flow runs along the contours of a smoother version of the field,
  // turned back from field space to the picture's.
  float e = 0.1, c0 = smoother(p);
  vec2 g = vec2(smoother(p + vec2(e, 0.0)) - c0, smoother(p + vec2(0.0, e)) - c0);
  vec2 t = normalize(vec2(-g.y, g.x) + vec2(0.004, 0.0));
  float c = cos(uTilt), s = sin(uTilt);
  t = normalize(mat2(c, s, -s, c) * (t * vec2(uStretch, 1.0)));
  o = vec4(clamp(f + 0.5, 0.0, 1.0), clamp(pools + 0.5, 0.0, 1.0), t * 0.5 + 0.5);
}`;

const INK_PASS = `#version 300 es
precision highp float;
uniform vec4 uView;
uniform vec2 uRes;
uniform sampler2D uField, uNoise;
uniform float uGrain, uLen, uSize, uGap, uGreen, uEdge, uBlueAt, uBlueMix;
uniform int uSteps;
uniform vec3 uBg, uDark, uGreenC, uBright, uBlue;
out vec4 o;
void main() {
  vec2 uv = gl_FragCoord.xy / uRes;
  uv.y = 1.0 - uv.y;
  vec4 F = texture(uField, gl_FragCoord.xy / uRes);
  vec2 u = uView.xy + uv * uView.zw;
  // Hairs: noise smeared along the flow, both ways from this point.
  float stepLen = uLen / float(uSteps);
  float gr = 0.0;
  for (int side = 0; side < 2; side++) {
    vec2 x = u;
    float sg = side == 0 ? 1.0 : -1.0;
    for (int i = 0; i < 24; i++) {
      if (i >= uSteps) break;
      vec2 fuv = (x - uView.xy) / uView.zw;
      fuv.y = 1.0 - fuv.y;
      vec2 t = texture(uField, fuv).zw * 2.0 - 1.0;
      x += sg * t * stepLen;
      gr += texture(uNoise, x / (uSize * 256.0)).r - 0.5;
    }
  }
  gr = gr / float(2 * uSteps) * 6.0;
  float d = F.x + gr * uGrain * 0.06;
  float pools = F.y - 0.5;
  float gm = smoothstep(uGreen, uGreen + uEdge, d);
  vec3 col = mix(uBg, uDark, smoothstep(uGap, uGreen, d));
  col = mix(col, mix(uGreenC, uBright, smoothstep(uGreen + 0.04, uGreen + 0.25, d)), gm);
  float bm = smoothstep(uBlueAt - 0.08, uBlueAt + 0.1, pools) * smoothstep(uGreen + 0.02, uGreen + 0.02 + uEdge, d) * uBlueMix;
  col = mix(col, uBlue * (0.7 + 1.4 * (d - uGreen)), bm);
  col *= 1.0 + gr * uGrain * 0.35;
  o = vec4(max(col, 0.0), 1.0);
}`;

type Program = { program: WebGLProgram; u: (name: string) => WebGLUniformLocation | null };

function compile(gl: WebGL2RenderingContext, fragment: string): Program | null {
  const program = gl.createProgram();
  for (const [type, source] of [
    [gl.VERTEX_SHADER, QUAD],
    [gl.FRAGMENT_SHADER, fragment],
  ] as const) {
    const shader = gl.createShader(type);
    if (!shader) return null;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) return null;
    gl.attachShader(program, shader);
  }
  gl.bindAttribLocation(program, 0, "q");
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  const cache = new Map<string, WebGLUniformLocation | null>();
  const u = (name: string) => {
    if (!cache.has(name)) cache.set(name, gl.getUniformLocation(program, name));
    return cache.get(name)!;
  };
  return { program, u };
}

const rgb = (hex: string): [number, number, number] =>
  [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255) as [number, number, number];

/** A small seeded random number generator (mulberry32). */
function random(seed: number) {
  let a = seed | 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function texture(gl: WebGL2RenderingContext, wrap: number): WebGLTexture {
  const t = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, t);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, wrap);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, wrap);
  return t;
}

/** How much work a frame does: the field pass's share of the canvas
 * resolution, and samples along each hair. */
export interface Quality {
  field: number;
  steps: number;
}

export class InkPainter {
  private fieldTex: WebGLTexture;
  private fieldFb: WebGLFramebuffer;
  private noiseTex: WebGLTexture;
  private pullTex: WebGLTexture;
  private half: boolean;
  private width = 1;
  private height = 1;
  private fieldW = 1;
  private fieldH = 1;
  private gx = 1;
  private gy = 1;
  private view: [number, number, number, number] = [0, 0, W, H];
  quality: Quality = { field: 0.25, steps: 14 };

  private constructor(
    private gl: WebGL2RenderingContext,
    private field: Program,
    private ink: Program,
  ) {
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    this.half = !!gl.getExtension("EXT_color_buffer_float");
    // White noise for the hairs, smoothed by linear filtering.
    this.noiseTex = texture(gl, gl.REPEAT);
    const rnd = random(7);
    const noise = new Uint8Array(256 * 256);
    for (let i = 0; i < noise.length; i++) noise[i] = rnd() * 256;
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, 256, 256, 0, gl.RED, gl.UNSIGNED_BYTE, noise);
    this.fieldTex = texture(gl, gl.CLAMP_TO_EDGE);
    this.fieldFb = gl.createFramebuffer();
    this.pullTex = texture(gl, gl.CLAMP_TO_EDGE);
    this.pullGrid(W / CELL, H / CELL);
  }

  /** A painter on `gl`, or null when the shaders do not compile. */
  static create(gl: WebGL2RenderingContext): InkPainter | null {
    const field = compile(gl, FIELD);
    const ink = compile(gl, INK_PASS);
    return field && ink ? new InkPainter(gl, field, ink) : null;
  }

  /** An empty pull grid `gx` × `gy` patches large. */
  private pullGrid(gx: number, gy: number) {
    const gl = this.gl;
    this.gx = gx;
    this.gy = gy;
    gl.bindTexture(gl.TEXTURE_2D, this.pullTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RG16F, gx, gy, 0, gl.RG, gl.FLOAT, new Float32Array(gx * gy * 2));
  }

  /** The canvas is `width` × `height` pixels and shows the picture's `view`
   * (left, top, width, height in units), with `pull`'s grid over it. */
  resize(width: number, height: number, view: [number, number, number, number], pull: Pull) {
    const gl = this.gl;
    if (pull.gx !== this.gx || pull.gy !== this.gy) this.pullGrid(pull.gx, pull.gy);
    this.width = width;
    this.height = height;
    this.view = view;
    this.fieldW = Math.max(1, Math.round(width * this.quality.field));
    this.fieldH = Math.max(1, Math.round(height * this.quality.field));
    gl.bindTexture(gl.TEXTURE_2D, this.fieldTex);
    const store = (half: boolean) =>
      half
        ? gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, this.fieldW, this.fieldH, 0, gl.RGBA, gl.HALF_FLOAT, null)
        : gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, this.fieldW, this.fieldH, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    store(this.half);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fieldFb);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.fieldTex, 0);
    if (this.half && gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
      // Some drivers list the extension but cannot render to half floats.
      this.half = false;
      store(false);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  /** Hand over the pull grid (`Pull.shown`). */
  pull(pull: Pull) {
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.pullTex);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, this.gx, this.gy, gl.RG, gl.FLOAT, pull.shown);
  }

  /** Draw the ink at `time` seconds. */
  draw(time: number, s: InkSettings) {
    const gl = this.gl;
    const T = time * s.speed;
    const f = this.field;
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fieldFb);
    gl.viewport(0, 0, this.fieldW, this.fieldH);
    gl.useProgram(f.program);
    gl.uniform4f(f.u("uView"), ...this.view);
    gl.uniform2f(f.u("uRes"), this.fieldW, this.fieldH);
    gl.uniform1f(f.u("uT"), T);
    gl.uniform1f(f.u("uSeed"), s.seed);
    gl.uniform1f(f.u("uScale"), s.scale);
    gl.uniform1f(f.u("uStretch"), s.stretch);
    gl.uniform1f(f.u("uWarp"), s.warp);
    gl.uniform1f(f.u("uTilt"), (s.tilt * Math.PI) / 180);
    gl.uniform1f(f.u("uDrift"), s.drift);
    gl.uniform2f(f.u("uPullSize"), this.gx * CELL, this.gy * CELL);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.pullTex);
    gl.uniform1i(f.u("uPull"), 0);
    gl.drawArrays(gl.TRIANGLES, 0, 3);

    const k = this.ink;
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, this.width, this.height);
    gl.useProgram(k.program);
    gl.uniform4f(k.u("uView"), ...this.view);
    gl.uniform2f(k.u("uRes"), this.width, this.height);
    gl.uniform1f(k.u("uGrain"), s.grain);
    gl.uniform1f(k.u("uLen"), s.grainLen);
    gl.uniform1f(k.u("uSize"), s.grainSize);
    gl.uniform1i(k.u("uSteps"), Math.max(1, Math.min(24, Math.min(s.steps, this.quality.steps))));
    gl.uniform1f(k.u("uGap"), s.gap);
    gl.uniform1f(k.u("uGreen"), s.greenAt);
    gl.uniform1f(k.u("uEdge"), s.edge);
    gl.uniform1f(k.u("uBlueAt"), s.blueAt);
    gl.uniform1f(k.u("uBlueMix"), s.blueMix);
    gl.uniform3f(k.u("uBg"), ...rgb(s.bg));
    gl.uniform3f(k.u("uDark"), ...rgb(s.dark));
    gl.uniform3f(k.u("uGreenC"), ...rgb(s.green));
    gl.uniform3f(k.u("uBright"), ...rgb(s.bright));
    gl.uniform3f(k.u("uBlue"), ...rgb(s.blue));
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.fieldTex);
    gl.uniform1i(k.u("uField"), 0);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.noiseTex);
    gl.uniform1i(k.u("uNoise"), 1);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
}

