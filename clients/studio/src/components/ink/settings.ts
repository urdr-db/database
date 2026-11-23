// The look of Studio's marbled ink (docs/studio/design.md), as settled in
// the ink playground. Colours are sRGB hex.

/** The picture's size, in picture units; it covers its host like an SVG
 * with `preserveAspectRatio="xMidYMid slice"`. */
export const W = 800;
export const H = 900;

export interface InkSettings {
  /** The ground, dark ink, green, bright green and the blue of the pools. */
  bg: string;
  dark: string;
  green: string;
  bright: string;
  blue: string;
  /** Shapes: size (smaller is bigger), how much wider than tall, how much
   * they fold, their lean in degrees, and which arrangement. */
  scale: number;
  stretch: number;
  warp: number;
  tilt: number;
  seed: number;
  /** Ink amounts (about 0 to 1) where the ground gives way to dark ink and
   * to green, how soft the edges are, where blue pools start (lower is
   * more) and how strong they are. */
  gap: number;
  greenAt: number;
  edge: number;
  blueAt: number;
  blueMix: number;
  /** The combed hairs: strength, length and width (picture units), and
   * samples along each hair, each way. */
  grain: number;
  grainLen: number;
  grainSize: number;
  steps: number;
  /** How fast the ink changes, and how fast it drifts to the right. */
  speed: number;
  drift: number;
  /** Presses and drags (see `pull.ts`): seconds to ease in, reach in
   * picture units, drag and click strength, curl, and seconds to settle. */
  ease: number;
  reach: number;
  drag: number;
  twist: number;
  curl: number;
  settle: number;
}

export const INK: InkSettings = {
  bg: "#020908",
  dark: "#04190f",
  green: "#0f5c29",
  bright: "#24963f",
  blue: "#18348f",
  scale: 1.5,
  stretch: 2.3,
  warp: 1.6,
  tilt: 8,
  seed: 8.4,
  gap: 0.45,
  greenAt: 0.54,
  edge: 0.12,
  blueAt: 0.04,
  blueMix: 0.9,
  grain: 0.4,
  grainLen: 22,
  grainSize: 2.4,
  steps: 14,
  speed: 0.025,
  drift: 0.5,
  ease: 0.45,
  reach: 40,
  drag: 0.8,
  twist: 0.5,
  curl: 0.6,
  settle: 6,
};
