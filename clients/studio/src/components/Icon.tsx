// Stroke icons on a 20×20 grid, drawn for Studio (docs/studio/design.md,
// "Icons"). An icon shows a thing; a badge in its bottom-right corner says
// what happens to it, such as `db` with `plus` for New database.
import { useId } from "react";

const PATHS = {
  query: "M4 6l4 4-4 4M10 15h6",
  users:
    "M11 7a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM2.5 16c.6-2.8 2.8-4.5 5.5-4.5s4.9 1.7 5.5 4.5M13.5 4.3a3 3 0 0 1 0 5.4M15.5 11.8c1.2.7 2 2 2.3 3.7",
  backup: "M4 4h12a1 1 0 0 1 1 1v2a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4 8v7a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1V8M8 11h4",
  index: "M4 5h12M4 10h12M4 15h7",
  file: "M5 3h6l4 4v10H5zM11 3v4h4",
  transform: "M4 7h11M12 4l3 3-3 3M16 13H5M8 10l-3 3 3 3",
  chev: "M8 6l4 4-4 4",
  chevd: "M6 8l4 4 4-4",
  check: "M4.5 10.5l3.5 3.5 7.5-8",
  home: "M3.5 9 10 3.5 16.5 9v7a1 1 0 0 1-1 1h-3.5v-5h-4v5H4.5a1 1 0 0 1-1-1z",
  plus: "M10 4v12M4 10h12",
  plan: "M5 4v4h5M5 8v6h5M11 6h4a1 1 0 0 1 1 1v2a1 1 0 0 1-1 1h-4a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1zM11 12h4a1 1 0 0 1 1 1v2a1 1 0 0 1-1 1h-4a1 1 0 0 1-1-1v-2a1 1 0 0 1 1-1z",
  copy: "M8.5 7h6A1.5 1.5 0 0 1 16 8.5v6a1.5 1.5 0 0 1-1.5 1.5h-6A1.5 1.5 0 0 1 7 14.5v-6A1.5 1.5 0 0 1 8.5 7zM4 13V5a1 1 0 0 1 1-1h8",
  download: "M10 3v10M6 9l4 4 4-4M4 17h12",
  x: "M5 5l10 10M15 5L5 15",
  server: "M4.2 4h11.6A1.2 1.2 0 0 1 17 5.2v2.6A1.2 1.2 0 0 1 15.8 9H4.2A1.2 1.2 0 0 1 3 7.8V5.2A1.2 1.2 0 0 1 4.2 4zM4.2 11h11.6a1.2 1.2 0 0 1 1.2 1.2v2.6a1.2 1.2 0 0 1-1.2 1.2H4.2A1.2 1.2 0 0 1 3 14.8v-2.6A1.2 1.2 0 0 1 4.2 11zM6 6.5h.01M6 13.5h.01",
  history: "M3.5 10a6.5 6.5 0 1 0 2-4.7M3 3.5v3h3M10 7v3.5l2.5 1.5",
  stop: "M6 6h8v8H6z",
  // A cog with six square teeth, so it never reads as the sun (theme).
  settings:
    "M15.06 11.19L16.82 12.62L15.67 14.59L13.56 13.79L11.50 14.98L11.14 17.21L8.86 17.21L8.50 14.98L6.44 13.79L4.33 14.59L3.18 12.62L4.94 11.19L4.94 8.81L3.18 7.38L4.33 5.41L6.44 6.21L8.50 5.02L8.86 2.79L11.14 2.79L11.50 5.02L13.56 6.21L15.67 5.41L16.82 7.38L15.06 8.81zM12.20 10a2.2 2.2 0 1 1-4.4 0 2.2 2.2 0 0 1 4.4 0z",
  sun: "M13 10a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM10 2.5v1.5M10 16v1.5M2.5 10H4M16 10h1.5M4.7 4.7l1 1M14.3 14.3l1 1M4.7 15.3l1-1M14.3 5.7l1-1",
  moon: "M16 12.5A6.5 6.5 0 0 1 7.5 4a6.5 6.5 0 1 0 8.5 8.5z",
  monitor: "M3.5 4h13a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM7 17h6M10 14v3",
  logout: "M8 4H5a1 1 0 0 0-1 1v10a1 1 0 0 0 1 1h3M12 6l4 4-4 4M16 10H8",
  db: "M16 5c0 1.2-2.7 2.2-6 2.2S4 6.2 4 5s2.7-2.2 6-2.2 6 1 6 2.2zM4 5v10c0 1.2 2.7 2.2 6 2.2s6-1 6-2.2V5M4 10c0 1.2 2.7 2.2 6 2.2s6-1 6-2.2",
  folder:
    "M3 6.5A1.5 1.5 0 0 1 4.5 5H8l1.5 2h6A1.5 1.5 0 0 1 17 8.5v6A1.5 1.5 0 0 1 15.5 16h-11A1.5 1.5 0 0 1 3 14.5z",
  trash: "M4 6h12M8 6V4h4v2M6 6l1 10h6l1-10",
  upload: "M10 14V4M6 8l4-4 4 4M4 17h12",
  user: "M13 7a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM4.5 16.5c.7-3 3-4.8 5.5-4.8s4.8 1.8 5.5 4.8",
  shield: "M10 2.8l6 2.4v4.3c0 3.9-2.6 6.4-6 7.7-3.4-1.3-6-3.8-6-7.7V5.2z",
  key: "M12.5 3.5a4 4 0 1 1-3.3 6.3L4 15v2h2.5v-1.5H8V14h1.5l1.2-1.2M13.5 7h.01",
  compress: "M4 8h4V4M16 8h-4V4M4 12h4v4M16 12h-4v4",
  refresh: "M16 10a6 6 0 1 1-1.8-4.3M16 4v3.5h-3.5",
  logs: "M5 4h10v12H5zM8 8h4M8 11h4M8 14h2",
  book: "M4 4.5h4.5A1.5 1.5 0 0 1 10 6v10a1.5 1.5 0 0 0-1.5-1.5H4zM16 4.5h-4.5A1.5 1.5 0 0 0 10 6v10a1.5 1.5 0 0 1 1.5-1.5H16z",
  // A project's icon is one of these (PROJECT_ICONS), with book.
  scroll: "M7 4h8.5a1.5 1.5 0 0 1 0 3H14v8a2 2 0 0 1-2 2H4.5a1.5 1.5 0 0 1 0-3H6V5a1 1 0 0 1 1-1zM9 8h3M9 11h3",
  letter: "M3.5 5h13a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM3 6l7 5 7-5",
  map: "M3 5l4.5-1.5 5 2L17 4v11l-4.5 1.5-5-2L3 16zM7.5 3.5v11M12.5 5.5v11",
  seal: "M14 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0zM7.5 11.2 6.5 17l3.5-2 3.5 2-1-5.8",
  quill: "M16 3c-5 1-9 5-10.5 11L4 17M16 3c-.5 4-3 7-7.5 8.5M9 7.5l2 2",
  globe: "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0zM3 10h14M10 3c2 2 3 4.5 3 7s-1 5-3 7c-2-2-3-4.5-3-7s1-5 3-7z",
  flask: "M8 3h4M8.5 3v5L4 15.5A1 1 0 0 0 4.9 17h10.2a1 1 0 0 0 .9-1.5L11.5 8V3M6 12.5h8",
  tree: "M10 17v-4M10 3l5 7h-3l3 4H5l3-4H5z",
  star: "M10 3l2.1 4.3 4.7.7-3.4 3.3.8 4.7L10 13.8 5.8 16l.8-4.7L3.2 8l4.7-.7z",
  flag: "M5 17V3.5M5 4h9l-2 3.5 2 3.5H5",
  archive: "M3.5 4h13v3.5h-13zM4.5 7.5v8a1 1 0 0 0 1 1h9a1 1 0 0 0 1-1v-8M8 10.5h4",
  more: "M6 10a1 1 0 1 1-2 0 1 1 0 0 1 2 0zM11 10a1 1 0 1 1-2 0 1 1 0 0 1 2 0zM16 10a1 1 0 1 1-2 0 1 1 0 0 1 2 0z",
  anchor: "M11.5 4.5a1.5 1.5 0 1 1-3 0 1.5 1.5 0 0 1 3 0zM10 6v11M7 9h6M4 11.5c0 3 2.7 5.5 6 5.5s6-2.5 6-5.5",
  compass: "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0zM12.8 7.2l-1.6 4-4 1.6 1.6-4z",
  music: "M8 14.5V5l8-1.5v9.5M8 14.5a2 2 0 1 1-4 0 2 2 0 0 1 4 0zM16 13a2 2 0 1 1-4 0 2 2 0 0 1 4 0z",
  crown: "M4 15.5h12M4.5 13l-1.5-7 4 3 3-5 3 5 4-3-1.5 7z",
  // A Studio project: its files and folders, kept in the browser.
  project: "M3.5 7.5h13v8.5a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1zM7.5 7.5V5.5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v2M3.5 11.5h13",
  search: "M14 9a5 5 0 1 1-10 0 5 5 0 0 1 10 0zM13 13l4 4",
  edit: "M12.5 4.5l3 3L7 16H4v-3zM11 6l3 3",
  xml: "M5 3h6l4 4v10H5zM11 3v4h4M8.5 10.5 7 12l1.5 1.5M11.5 10.5 13 12l-1.5 1.5",
  save: "M4 4h9.5L16 6.5V16H4zM7 4v3.5h5V4M7 16v-5h6v5",
  format: "M4 5h12M7 9h9M7 13h9M4 17h12",
  keyboard: "M3.5 5.5h13a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1zM6 8.5h.01M9 8.5h.01M12 8.5h.01M15 8.5h.01M7 11.5h6",
  alert: "M10 3.5 17 16H3zM10 8.5v3.5M10 14.2v.1",
} as const;

/** Where an icon drawn with a badge differs: the part the badge would
 * cover is left out rather than cut to a stub. */
const UNDER_BADGE: Partial<Record<keyof typeof PATHS, string>> = {
  query: "M4 6l4 4-4 4",
};

/** What happens to the thing: made (`plus`), saved into it (`down`), linked
 * to it (`link`), opened elsewhere (`out`), checked (`check`). */
const BADGES = {
  plus: "M15.5 12.6v5.8M12.6 15.5h5.8",
  down: "M15.5 12.5v5.5M13.2 15.8l2.3 2.3 2.3-2.3",
  link: "M14.3 16.7l2.4-2.4M13.6 15.2l-.9.9a1.5 1.5 0 0 0 2.2 2.2l.9-.9M17.4 15.8l.9-.9a1.5 1.5 0 0 0-2.2-2.2l-.9.9",
  out: "M13.5 17.5l4-4M14.8 13.5h2.7v2.7",
  check: "M13 15.6l1.8 1.8 3.4-3.6",
} as const;

export type IconName = keyof typeof PATHS | "play";
export type Badge = keyof typeof BADGES;

/**
 * A stroke icon; with `badge`, the badge is drawn in a cut-out of the
 * icon's bottom-right corner, so it reads at 14 px without an outline.
 */
export function Icon({ name, badge, size = 16 }: { name: IconName; badge?: Badge; size?: number }) {
  // An id fit for url(#…): useId may hold characters that need escaping.
  const mask = `icon-${useId().replace(/[^\w-]/g, "")}`;
  const body =
    name === "play" ? <path d="M6 4.5v11l9-5.5z" fill="currentColor" /> : <path d={(badge && UNDER_BADGE[name]) || PATHS[name]} />;
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 20 20"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      style={{ flex: "none" }}
    >
      {badge ? (
        <>
          <mask id={mask}>
            <rect width="20" height="20" fill="#fff" />
            <circle cx="15.5" cy="15.5" r="5.2" fill="#000" />
          </mask>
          <g mask={`url(#${mask})`}>{body}</g>
          <path d={BADGES[badge]} />
        </>
      ) : (
        body
      )}
    </svg>
  );
}
