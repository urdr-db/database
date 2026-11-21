// The Urðr mark (World tree): Algiz above, its mirror below as roots, a
// copper diamond between. Flat colours in the interface; `small` is the
// heavier variant for 32 px and below (logo README).
export function Mark({ size = 20, small = size <= 32 }: { size?: number; small?: boolean }) {
  const p = small
    ? { w: 4.4, top: "M24 5 V19.5", tl: "M24 19.5 C24 13.5 20 10 13.5 8", tr: "M24 19.5 C24 13.5 28 10 34.5 8", bot: "M24 43 V28.5", bl: "M24 28.5 C24 34.5 20 38 13.5 40", br: "M24 28.5 C24 34.5 28 38 34.5 40", d: 5.2 }
    : { w: 2.6, top: "M24 5.5 V20.2", tl: "M24 20.2 C24 14.6 20.4 10.6 14.6 8.2", tr: "M24 20.2 C24 14.6 27.6 10.6 33.4 8.2", bot: "M24 42.5 V27.8", bl: "M24 27.8 C24 33.4 20.4 37.4 14.6 39.8", br: "M24 27.8 C24 33.4 27.6 37.4 33.4 39.8", d: 3.6 };
  const o = 24 - p.d / 2;
  return (
    <svg width={size} height={size} viewBox="0 0 48 48" aria-hidden="true" style={{ flex: "none" }}>
      <g fill="none" stroke="var(--accent)" strokeWidth={p.w} strokeLinecap="round" strokeLinejoin="round">
        {[p.top, p.tl, p.tr, p.bot, p.bl, p.br].map((d) => (
          <path key={d} d={d} />
        ))}
      </g>
      <rect x={o} y={o} width={p.d} height={p.d} rx={p.d * 0.18} transform="rotate(45 24 24)" fill="var(--accent-2)" />
    </svg>
  );
}
