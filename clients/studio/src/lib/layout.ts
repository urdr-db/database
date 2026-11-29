// Panel sizes the user dragged to, kept in the browser between visits.
import { useCallback, useEffect, useState } from "react";

const LAYOUT = "urdr-studio.layout";

export interface Size {
  /** Used before the user drags, and after a double-click on the splitter. */
  initial: number;
  min: number;
  max: number;
}

/** The explorer's width. Each page keeps its own (see `explorerName`). */
export const EXPLORER: Size = { initial: 240, min: 180, max: 480 };

/** The stored name of `page`'s explorer width. */
export const explorerName = (page: "query" | "browse" | "admin" | "guides") => `explorer.${page}`;
/** The query editor's height above the results: the bounds, and the height
 * used before the page is measured. Once it is, the editor starts at
 * `EDITOR_SHARE` of the page's height (see `editorSize`). */
export const EDITOR: Size = { initial: 268, min: 120, max: 900 };
/** The share of the query page's height the editor panel gets until the
 * user drags the splitter; the results, problems and other views below
 * get the rest. */
export const EDITOR_SHARE = 0.7;
/** The least height left to the views below the editor. */
export const RESULTS_MIN = 120;

/** The editor's sizes on a query page `page` px high, where the editor
 * panel shows `chrome` px of tabs and bars above the editor itself, and the
 * splitter takes `gap` px. Before the page is measured (`page` 0), `EDITOR`. */
export function editorSize(page: number, chrome: number, gap = 6): Size {
  if (page <= 0) return EDITOR;
  const room = page - gap - chrome;
  const max = Math.max(EDITOR.min, room - RESULTS_MIN);
  const initial = Math.min(max, Math.max(EDITOR.min, Math.round((page - gap) * EDITOR_SHARE - chrome)));
  return { initial, min: EDITOR.min, max };
}
/** The preview's width beside a listing. */
export const PREVIEW: Size = { initial: 460, min: 300, max: 960 };

function read(): Record<string, number> {
  try {
    const v = JSON.parse(localStorage.getItem(LAYOUT) ?? "{}") as unknown;
    return v && typeof v === "object" ? (v as Record<string, number>) : {};
  } catch {
    return {};
  }
}

/** Every page that shows a size follows a drag on any of them (and a reset:
 * `undefined`). */
const listeners = new Map<string, Set<(v: number | undefined) => void>>();

export const clamp = (v: number, s: Size) => Math.min(s.max, Math.max(s.min, Math.round(v)));

/** A panel size named `name`, kept in the browser. Until it is set, the
 * size named `fallback` (if any) is used: the one width that Studio 0.1.1
 * shared between all pages. Then `size.initial`, which may change from one
 * render to the next (the editor's follows the window until it is dragged).
 * The third value forgets the stored size, back to `size.initial`. */
export function useStoredSize(name: string, size: Size, fallback?: string): [number, (v: number) => void, () => void] {
  const [stored, setStored] = useState<number | undefined>(() => {
    const all = read();
    const v = all[name] ?? (fallback === undefined ? undefined : all[fallback]);
    return typeof v === "number" && Number.isFinite(v) ? v : undefined;
  });
  useEffect(() => {
    const set = listeners.get(name) ?? new Set();
    listeners.set(name, set.add(setStored));
    return () => void set.delete(setStored);
  }, [name]);
  const set = useCallback(
    (v: number) => {
      const next = clamp(v, size);
      for (const f of listeners.get(name) ?? [setStored]) f(next);
      try {
        localStorage.setItem(LAYOUT, JSON.stringify({ ...read(), [name]: next }));
      } catch {
        // A full or blocked storage only means the size is not kept.
      }
    },
    [name, size],
  );
  const reset = useCallback(() => {
    for (const f of listeners.get(name) ?? [setStored]) f(undefined);
    try {
      const { [name]: _gone, ...rest } = read();
      localStorage.setItem(LAYOUT, JSON.stringify(rest));
    } catch {
      // As above.
    }
  }, [name]);
  return [stored === undefined ? clamp(size.initial, size) : clamp(stored, size), set, reset];
}
