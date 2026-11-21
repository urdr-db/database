// The marbled phthalo-and-ink illustration of the login screen's left half
// (docs/studio/design.md). The veins drift slowly; the animation is left out
// when the system asks for reduced motion.
export function Marble() {
  const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  return (
    <svg aria-hidden="true" viewBox="0 0 800 900" preserveAspectRatio="xMidYMid slice">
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
          <feDisplacementMap in="veins" in2="warp" scale={220} xChannelSelector="R" yChannelSelector="G" />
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
