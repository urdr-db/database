// Panel sizes the user dragged to, kept in the browser between visits.
import { useCallback, useEffect, useState } from "react";

const LAYOUT = "urdr-studio.layout";

export interface Size {
  /** Used before the user drags, and after a double-click on the splitter. */
  initial: number;
  min: number;
  max: number;
}

/** The explorer's width: the same on every page. */
export const EXPLORER: Size = { initial: 240, min: 180, max: 480 };
/** The query editor's height above the results. */
export const EDITOR: Size = { initial: 268, min: 120, max: 900 };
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

/** A panel size named `name`, kept in the browser. */
export function useStoredSize(name: string, size: Size): [number, (v: number) => void] {
  const [value, setValue] = useState(() => {
    const v = read()[name];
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
