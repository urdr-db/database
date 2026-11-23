// Draws the login screen's particles with WebGL2, in two passes.
//
// 1. Every particle is a soft sprite, round or drawn out into a streak
//    along the current, added up (additive blending) into a texture at half
//    (or full) resolution: red holds how much light falls on each
//    pixel, green how much of it was stirred up by a press, and blue the
//    light of drops and veins that come on their own. Light simply
//    adds up where particles crowd, so clouds glow brighter.
// 2. One full-screen pass turns those amounts into the design's viridian
//    colours, with a soft curve (1 − e^−x) so crowded places glow instead of
//    clipping to white.
//
// Floating-point accumulation keeps faint, overlapping sprites smooth;
// without it, an 8-bit texture is used at a lower gain.
import { STRIDE, W, H } from "./sim";

const SPRITE_VERTEX = `#version 300 es
in vec4 a;            // x, y (picture units), brightness, press light
in float b;           // light of drops and veins of their own
in vec2 c;            // the current where the particle is (units per second)
uniform vec4 uView;   // left, top, width, height of the visible picture (units)
uniform float uSize;  // sprite diameter, in target pixels
uniform float uGain;
uniform float uStreak;   // how much longer than wide at full speed
uniform float uMaxPoint; // the largest point the driver draws
out vec3 vLight;
out vec2 vDir;
out float vLong;
void main() {
  vec2 p = (a.xy - uView.xy) / uView.zw;
  gl_Position = vec4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
  float speed = length(c);
  float stretch = 1.0 + uStreak * min(speed / 40.0, 1.5);
  float size = min(uSize * stretch, uMaxPoint);
  gl_PointSize = size;
  vDir = speed > 1e-4 ? c / speed : vec2(1.0, 0.0);
  vLong = max(1.0, size / uSize);
  // A longer streak spreads its light over more of the picture, though
  // not all of it, so streaks still read.
  vLight = vec3(a.zw, b) * uGain / sqrt(vLong);
}`;

const SPRITE_FRAGMENT = `#version 300 es
precision mediump float;
in vec3 vLight;
in vec2 vDir;
in float vLong;
out vec4 o;
void main() {
  vec2 d = gl_PointCoord * 2.0 - 1.0;
  // Along the current the sprite fills the point; across it, it is
  // vLong times narrower.
  float along = dot(d, vDir);
  float across = (d.x * vDir.y - d.y * vDir.x) * vLong;
  float r2 = along * along + across * across;
  if (r2 > 1.0) discard;
  float a = exp(-r2 * 3.5) - 0.03;
  o = vec4(vLight * max(a, 0.0), 0.0);
}`;

const QUAD_VERTEX = `#version 300 es
in vec2 q;
void main() { gl_Position = vec4(q, 0.0, 1.0); }`;

const COMPOSE_FRAGMENT = `#version 300 es
precision highp float;
uniform sampler2D uLight;
uniform vec2 uSize;
uniform float uGain;
uniform float uContrast;
uniform vec3 uBg, uShadow, uGlow, uJade, uVein, uCore;
uniform float uCoreAmount;
out vec4 o;
void main() {
  vec3 l = texture(uLight, gl_FragCoord.xy / uSize).rgb * uGain;
  // Contrast keeps the brightest light and lets the rest fall away towards
  // the ground, so the whirl's thin places and edges read darker.
  float g = pow(1.0 - exp(-l.x), uContrast);
  float e = 1.0 - exp(-l.y);
  float v = 1.0 - exp(-l.z);
  vec3 col = uBg + mix(uShadow, uGlow, g) * g;
  // Where the light is thickest, a deep core colour, as in marbled ink.
  col = mix(col, uCore * (0.6 + 0.6 * g), smoothstep(0.55, 0.95, g) * uCoreAmount);
  // Drops and veins of their own: a light, soft green that brightens the
  // particles they pass rather than painting over them.
  col += uVein * v * (0.25 + 0.5 * g);
  // A press: the jade flash.
  col += uJade * e * 0.8;
  o = vec4(col, 1.0);
}`;

export interface Palette {
  bg: [number, number, number];
  shadow: [number, number, number];
  glow: [number, number, number];
  jade: [number, number, number];
  /** The soft green of drops and veins of their own. */
  vein: [number, number, number];
  /** The deep colour where light is thickest (see `Look.core`). */
  core: [number, number, number];
}

/** The viridian of the design references (docs/studio/design.md). */
export const PALETTE: Palette = {
  bg: [0.008, 0.035, 0.031],
  shadow: [0.02, 0.161, 0.161],
  glow: [0.071, 0.329, 0.259],
  jade: [0.122, 0.62, 0.478],
  vein: [0.063, 0.494, 0.365],
  core: [0.08, 0.2, 0.52],
};

export interface Look {
  /** Sprite diameter, in picture units. */
  sprite: number;
  /** Light per particle; raise it for fewer particles so the total holds. */
  light: number;
  /** 1 leaves the light as it adds up; above 1 darkens thin places and
   * edges while the brightest light stays. */
  contrast?: number;
  /** How much longer than wide a particle is drawn, along the current, at
   * full speed (0: round). */
  streak?: number;
  /** 0 to 1: how much of the palette's core colour shows where light is
   * thickest. */
  core?: number;
  palette: Palette;
}

function compile(gl: WebGL2RenderingContext, vertex: string, fragment: string): WebGLProgram | null {
  const program = gl.createProgram();
  for (const [type, source] of [
    [gl.VERTEX_SHADER, vertex],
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

export class Painter {
  private sprites: WebGLProgram;
  private compose: WebGLProgram;
  private points: WebGLVertexArrayObject;
  private quad: WebGLVertexArrayObject;
  private pointBuffer: WebGLBuffer;
  private light: WebGLTexture;
  private target: WebGLFramebuffer;
  /** Accumulation in floats (true) or bytes (false, at 1/8 the gain). */
  private float: boolean;
  private width = 1;
  private height = 1;
  private lightW = 1;
  private lightH = 1;
  /** The visible part of the picture: left, top, width, height (units). */
  private view = [0, 0, W, H] as [number, number, number, number];
  /** The light texture's size against the canvas: 0.5 (half) or 1 (full,
   * sharper streaks for four times the fill). Takes effect on `resize`. */
  detail = 0.5;
  private maxPoint: number;

  private constructor(private gl: WebGL2RenderingContext, sprites: WebGLProgram, compose: WebGLProgram) {
    this.sprites = sprites;
    this.compose = compose;
    this.float = !!gl.getExtension("EXT_color_buffer_float");
    this.pointBuffer = gl.createBuffer();
    this.points = gl.createVertexArray();
    gl.bindVertexArray(this.points);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.pointBuffer);
    const a = gl.getAttribLocation(sprites, "a");
    gl.enableVertexAttribArray(a);
    gl.vertexAttribPointer(a, 4, gl.FLOAT, false, STRIDE * 4, 0);
    const b = gl.getAttribLocation(sprites, "b");
    gl.enableVertexAttribArray(b);
    gl.vertexAttribPointer(b, 1, gl.FLOAT, false, STRIDE * 4, 16);
    const c = gl.getAttribLocation(sprites, "c");
    gl.enableVertexAttribArray(c);
    gl.vertexAttribPointer(c, 2, gl.FLOAT, false, STRIDE * 4, 20);
    const range = gl.getParameter(gl.ALIASED_POINT_SIZE_RANGE) as Float32Array | null;
    this.maxPoint = range?.[1] ?? 64;
    this.quad = gl.createVertexArray();
    gl.bindVertexArray(this.quad);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const q = gl.getAttribLocation(compose, "q");
    gl.enableVertexAttribArray(q);
    gl.vertexAttribPointer(q, 2, gl.FLOAT, false, 0, 0);
    gl.bindVertexArray(null);
    this.light = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, this.light);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    this.target = gl.createFramebuffer();
  }

  /** A painter on `gl`, or null when the shaders do not compile. */
  static create(gl: WebGL2RenderingContext): Painter | null {
    const sprites = compile(gl, SPRITE_VERTEX, SPRITE_FRAGMENT);
    const compose = compile(gl, QUAD_VERTEX, COMPOSE_FRAGMENT);
    return sprites && compose ? new Painter(gl, sprites, compose) : null;
  }

  /** The canvas is `width` × `height` pixels and shows the picture's
   * `view` (left, top, width, height in units). */
  resize(width: number, height: number, view: [number, number, number, number]) {
    const gl = this.gl;
    this.width = width;
    this.height = height;
    this.view = view;
    this.lightW = Math.max(1, Math.ceil(width * this.detail));
    this.lightH = Math.max(1, Math.ceil(height * this.detail));
    gl.bindTexture(gl.TEXTURE_2D, this.light);
    if (this.float) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, this.lightW, this.lightH, 0, gl.RGBA, gl.HALF_FLOAT, null);
    else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, this.lightW, this.lightH, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.target);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.light, 0);
    if (this.float && gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
      // Some drivers list the extension but cannot render to half floats.
      this.float = false;
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, this.lightW, this.lightH, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  /** Draw `count` particles from `data` (`STRIDE` floats each). */
  draw(data: Float32Array, count: number, look: Look) {
    const gl = this.gl;
    const scale = this.float ? 1 : 1 / 8;
    // Pass 1: the sprites, added up at half (or full) resolution.
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.target);
    gl.viewport(0, 0, this.lightW, this.lightH);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE);
    gl.useProgram(this.sprites);
    gl.uniform4f(gl.getUniformLocation(this.sprites, "uView"), ...this.view);
    gl.uniform1f(gl.getUniformLocation(this.sprites, "uSize"), Math.max(2, (look.sprite / this.view[2]) * this.lightW));
    gl.uniform1f(gl.getUniformLocation(this.sprites, "uGain"), look.light * scale);
    gl.uniform1f(gl.getUniformLocation(this.sprites, "uStreak"), look.streak ?? 0);
    gl.uniform1f(gl.getUniformLocation(this.sprites, "uMaxPoint"), this.maxPoint);
    gl.bindVertexArray(this.points);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.pointBuffer);
    gl.bufferData(gl.ARRAY_BUFFER, data.subarray(0, count * STRIDE), gl.STREAM_DRAW);
    gl.drawArrays(gl.POINTS, 0, count);
    gl.disable(gl.BLEND);
    // Pass 2: amounts of light to colours, at full resolution.
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, this.width, this.height);
    gl.useProgram(this.compose);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.light);
    const p = look.palette;
    const u = (n: string) => gl.getUniformLocation(this.compose, n);
    gl.uniform1i(u("uLight"), 0);
    gl.uniform2f(u("uSize"), this.width, this.height);
    gl.uniform1f(u("uGain"), 1 / scale);
    gl.uniform1f(u("uContrast"), look.contrast ?? 1);
    gl.uniform3f(u("uBg"), ...p.bg);
    gl.uniform3f(u("uShadow"), ...p.shadow);
    gl.uniform3f(u("uGlow"), ...p.glow);
    gl.uniform3f(u("uJade"), ...p.jade);
    gl.uniform3f(u("uVein"), ...p.vein);
    gl.uniform3f(u("uCore"), ...p.core);
    gl.uniform1f(u("uCoreAmount"), look.core ?? 0);
    gl.bindVertexArray(this.quad);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindVertexArray(null);
  }
}
