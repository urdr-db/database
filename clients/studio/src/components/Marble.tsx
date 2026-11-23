// The login screen's left half: Studio's marbled ink (`Ink.tsx`) under a
// soft vignette and a fine grain (docs/studio/design.md).
import { Ink } from "./Ink";

export function Marble() {
  return (
    <Ink className="marble">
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
    </Ink>
  );
}
