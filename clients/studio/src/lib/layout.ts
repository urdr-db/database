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
/** The query editor's height above the results. */
export const EDITOR: Size = { initial: 268, min: 120, max: 900 };
/** The history's height under the project's files in Query's explorer. */
export const HISTORY: Size = { initial: 220, min: 72, max: 900 };
/** Whether the history is minimized to its head: 1 or 0. */
export const MINIMIZED: Size = { initial: 0, min: 0, max: 1 };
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

/** Every page that shows a size follows a drag on any of them. */
const listeners = new Map<string, Set<(v: number) => void>>();

export const clamp = (v: number, s: Size) => Math.min(s.max, Math.max(s.min, Math.round(v)));

/** A panel size named `name`, kept in the browser. Until it is set, the
 * size named `fallback` (if any) is used: the one width that Studio 0.1.1
 * shared between all pages. */
export function useStoredSize(name: string, size: Size, fallback?: string): [number, (v: number) => void] {
  const [value, setValue] = useState(() => {
    const stored = read();
    const v = stored[name] ?? (fallback === undefined ? undefined : stored[fallback]);
    return typeof v === "number" && Number.isFinite(v) ? clamp(v, size) : size.initial;
  });
  useEffect(() => {
    const set = listeners.get(name) ?? new Set();
    listeners.set(name, set.add(setValue));
    return () => void set.delete(setValue);
  }, [name]);
  const set = useCallback(
    (v: number) => {
      const next = clamp(v, size);
      for (const f of listeners.get(name) ?? [setValue]) f(next);
      try {
        localStorage.setItem(LAYOUT, JSON.stringify({ ...read(), [name]: next }));
      } catch {
        // A full or blocked storage only means the size is not kept.
      }
    },
    [name, size],
  );
  return [value, set];
}
