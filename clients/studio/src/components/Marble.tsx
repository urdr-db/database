// The marbled phthalo-and-ink illustration of the login screen's left half
// (docs/studio/design.md). The veins drift slowly. A press anywhere on the
// half drops into the ink like a drop of water into a marbling bath: the
// veins around it are pushed out in a slowly widening, slightly turning
// ring that settles back. Both are left out when the system asks for
// reduced motion.
import { useEffect, useRef } from "react";

/** How long a drop takes to settle, in milliseconds. */
const DROP_MS = 2600;
/** The ring's radius as it starts and as it ends, in the picture's units. */
const RING = [40, 300] as const;
/** How far the ring pushes the veins at its strongest. */
const PUSH = 90;
/** The size of the drop's displacement map, in pixels. */
const MAP = 128;

/** A displacement map of one drop: red and green say how far each point of
 * the ink is taken from, so the veins move out from the centre in a ring,
 * turned a little as marbling ink is by the comb; grey (0.5) stays put. */
function dropMap(): string | undefined {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = MAP;
  const g = canvas.getContext("2d");
  if (!g) return undefined;
  const image = g.createImageData(MAP, MAP);
  for (let y = 0; y < MAP; y++) {
    for (let x = 0; x < MAP; x++) {
      const dx = (x + 0.5) / (MAP / 2) - 1;
      const dy = (y + 0.5) / (MAP / 2) - 1;
      const r = Math.hypot(dx, dy);
      // Zero at the centre and the edge, strongest in between.
      const f = r < 1 ? Math.sin(Math.PI * r) ** 2 * (1 - r) * 1.6 : 0;
      const ux = r ? dx / r : 0;
      const uy = r ? dy / r : 0;
      // Out from the centre (taken from further in), and a quarter turned.
      const ox = -ux * f + -uy * f * 0.35;
      const oy = -uy * f + ux * f * 0.35;
      const i = (y * MAP + x) * 4;
      image.data[i] = Math.round(127.5 + 127.5 * Math.max(-1, Math.min(1, ox)));
      image.data[i + 1] = Math.round(127.5 + 127.5 * Math.max(-1, Math.min(1, oy)));
      image.data[i + 2] = 0;
      image.data[i + 3] = 255;
    }
  }
  g.putImageData(image, 0, 0);
  return canvas.toDataURL();
}

export function Marble() {
  const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  const svg = useRef<SVGSVGElement>(null);
  const drop = useRef<SVGFEImageElement>(null);
  const push = useRef<SVGFEDisplacementMapElement>(null);

  // A press on the half (the svg's parent, under the words) drops into the ink.
  useEffect(() => {
    const el = svg.current;
    const half = el?.parentElement;
    if (still || !el || !half || !drop.current || !push.current) return;
    const map = dropMap();
    if (!map) return;
    drop.current.setAttribute("href", map);
    let frame = 0;
    const onDown = (e: PointerEvent) => {
      if (e.button !== 0) return;
      const m = el.getScreenCTM();
      if (!m) return;
      const at = new DOMPoint(e.clientX, e.clientY).matrixTransform(m.inverse());
      const start = performance.now();
      cancelAnimationFrame(frame);
      const step = (now: number) => {
        const t = Math.min(1, (now - start) / DROP_MS);
        const ease = 1 - (1 - t) ** 3;
        const r = RING[0] + (RING[1] - RING[0]) * ease;
        // Quick to push, slow to settle, like the bath itself.
        const strength = PUSH * Math.min(1, t * 8) * (1 - t) ** 2;
        drop.current?.setAttribute("x", String(at.x - r));
        drop.current?.setAttribute("y", String(at.y - r));
        drop.current?.setAttribute("width", String(2 * r));
        drop.current?.setAttribute("height", String(2 * r));
        push.current?.setAttribute("scale", String(strength));
        if (t < 1) frame = requestAnimationFrame(step);
      };
      frame = requestAnimationFrame(step);
    };
    half.addEventListener("pointerdown", onDown);
    return () => {
      half.removeEventListener("pointerdown", onDown);
      cancelAnimationFrame(frame);
    };
  }, [still]);

  return (
    <svg ref={svg} aria-hidden="true" viewBox="0 0 800 900" preserveAspectRatio="xMidYMid slice">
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
          <feTurbulence type="turbulence" baseFrequency="0.0016 0.0030" numOctaves={3} seed={4} result="warp">
            {!still && (
              <animate
                attributeName="baseFrequency"
                dur="60s"
                values="0.0016 0.0030;0.0019 0.0034;0.0016 0.0030"
                repeatCount="indefinite"
              />
            )}
          </feTurbulence>
          <feDisplacementMap in="veins" in2="warp" scale={220} xChannelSelector="R" yChannelSelector="G" result="marbled" />
          {/* The drop: its map over grey, which leaves the rest of the ink still. */}
          <feFlood floodColor="rgb(128, 128, 0)" result="calm" />
          <feImage ref={drop} x="0" y="0" width="0" height="0" preserveAspectRatio="none" result="ring" />
          <feComposite in="ring" in2="calm" operator="over" result="ripple" />
          <feDisplacementMap ref={push} in="marbled" in2="ripple" scale={0} xChannelSelector="R" yChannelSelector="G" />
        </filter>
        <radialGradient id="vig" cx="40%" cy="38%" r="80%">
          <stop offset="0" stopColor="#000000" stopOpacity={0} />
          <stop offset="1" stopColor="#030605" stopOpacity={0.85} />
        </radialGradient>
        <filter id="grain">
          <feTurbulence type="fractalNoise" baseFrequency="0.9" numOctaves={2} seed={2} />
          <feColorMatrix type="matrix" values="0 0 0 0 1  0 0 0 0 1  0 0 0 0 1  0 0 0 0.05 0" />
        </filter>
      </defs>
      <rect width="800" height="900" fill="#06100D" />
      <rect x="-120" y="-120" width="1040" height="1140" filter="url(#ink)" />
      <rect width="800" height="900" fill="url(#vig)" />
      <rect width="800" height="900" filter="url(#grain)" />
    </svg>
  );
}
