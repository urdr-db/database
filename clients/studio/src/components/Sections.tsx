// Sections of an explorer, as in a code editor's side bar: each has a head
// with an arrow that collapses it to that head, its own actions, and a
// body that scrolls. The open sections share the height; the line between
// two of them drags to give one more room. A section's head drags onto
// another's to reorder them, and its right-click menu moves, collapses
// and resets them. The order, what is collapsed and the sizes are kept in
// the browser per explorer (ST-13 part 5).
import { Fragment, useCallback, useRef, useState, type DragEvent, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { Icon } from "./Icon";
import { useContextMenu } from "./Menu";

export interface Section {
  /** Stable across visits: the layout is kept under it. */
  id: string;
  /** What the head says, and the section's accessible name. */
  label: string;
  /** In place of the label in the head, as a project switcher. */
  title?: ReactNode;
  /** Actions in the head, shown while the section is open. */
  tools?: ReactNode;
  children: ReactNode;
}

interface Layout {
  order: string[];
  collapsed: string[];
  /** Share of the height of each open section, in pixels when last set. */
  sizes: Record<string, number>;
}

/** The least an open section shrinks to, head included. */
const MIN = 72;
const STEP = 16;
const KEY = "urdr-studio.sections.";

function readLayout(name: string): Layout {
  try {
    const v = JSON.parse(localStorage.getItem(KEY + name) ?? "{}") as Partial<Layout>;
    return {
      order: Array.isArray(v.order) ? v.order.filter((x): x is string => typeof x === "string") : [],
      collapsed: Array.isArray(v.collapsed) ? v.collapsed.filter((x): x is string => typeof x === "string") : [],
      sizes: v.sizes && typeof v.sizes === "object" ? Object.fromEntries(Object.entries(v.sizes).filter(([, n]) => typeof n === "number" && n > 0)) : {},
    };
  } catch {
    return { order: [], collapsed: [], sizes: {} };
  }
}

/** `sections` in the order the user left them; ones not seen before go
 * where they are given. With `initial`, the share each starts with. */
export function Sections({ name, sections, initial = {} }: { name: string; sections: Section[]; initial?: Record<string, number> }) {
  const [layout, setLayoutState] = useState(() => readLayout(name));
  const setLayout = useCallback(
    (change: (l: Layout) => Layout) =>
      setLayoutState((l) => {
        const next = change(l);
        localStorage.setItem(KEY + name, JSON.stringify(next));
        return next;
      }),
    [name],
  );
  const menu = useContextMenu();
  const boxes = useRef(new Map<string, HTMLElement>());
  const [dragging, setDragging] = useState<string>();
  const [dropAt, setDropAt] = useState<{ id: string; after: boolean }>();

  // Known sections in the kept order, then new ones in their given place.
  const given = sections.map((s) => s.id);
  const order = layout.order.filter((id) => given.includes(id));
  for (const [i, id] of given.entries()) {
    if (order.includes(id)) continue;
    const before = given.slice(i + 1).find((g) => order.includes(g));
    order.splice(before ? order.indexOf(before) : order.length, 0, id);
  }
  const shown = order.map((id) => sections.find((s) => s.id === id)!);
  const isOpen = (id: string) => !layout.collapsed.includes(id);
  const size = (id: string) => layout.sizes[id] ?? initial[id] ?? 200;

  const move = (id: string, to: number) =>
    setLayout((l) => {
      const next = order.filter((o) => o !== id);
      next.splice(Math.max(0, Math.min(to, next.length)), 0, id);
      return { ...l, order: next };
    });
  const toggle = (id: string) =>
    setLayout((l) => ({ ...l, collapsed: l.collapsed.includes(id) ? l.collapsed.filter((c) => c !== id) : [...l.collapsed, id] }));

  /** Gives `above` `delta` pixels more and `below` as many less, within
   * the least each may have; the other open sections keep their height. */
  const resize = (above: string, below: string, delta: number, from?: Record<string, number>) => {
    const heights = from ?? measure();
    const a = heights[above] ?? MIN;
    const b = heights[below] ?? MIN;
    const na = Math.max(MIN, Math.min(a + b - MIN, a + delta));
    setLayout((l) => ({ ...l, sizes: { ...l.sizes, ...heights, [above]: na, [below]: a + b - na } }));
  };
  const measure = () => {
    const out: Record<string, number> = {};
    for (const s of shown) {
      const box = boxes.current.get(s.id);
      if (box && isOpen(s.id)) out[s.id] = box.getBoundingClientRect().height;
    }
    return out;
  };

  const onSashDown = (above: string, below: string) => (e: PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const start = e.clientY;
    const from = measure();
    const target = e.currentTarget;
    target.setPointerCapture(e.pointerId);
    const onMove = (m: globalThis.PointerEvent) => resize(above, below, m.clientY - start, from);
    const onUp = () => {
      target.removeEventListener("pointermove", onMove);
      target.removeEventListener("pointerup", onUp);
      target.removeEventListener("pointercancel", onUp);
    };
    target.addEventListener("pointermove", onMove);
    target.addEventListener("pointerup", onUp);
    target.addEventListener("pointercancel", onUp);
  };
  const onSashKey = (above: string, below: string) => (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    e.preventDefault();
    resize(above, below, e.key === "ArrowUp" ? -STEP : STEP);
  };

  const onDragOver = (id: string) => (e: DragEvent<HTMLElement>) => {
    if (!dragging || dragging === id) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    const r = e.currentTarget.getBoundingClientRect();
    const after = e.clientY > r.top + r.height / 2;
    if (dropAt?.id !== id || dropAt.after !== after) setDropAt({ id, after });
  };
  const onDrop = (id: string) => (e: DragEvent<HTMLElement>) => {
    e.preventDefault();
    if (dragging && dragging !== id) {
      const rest = order.filter((o) => o !== dragging);
      const r = e.currentTarget.getBoundingClientRect();
      const after = e.clientY > r.top + r.height / 2;
      move(dragging, rest.indexOf(id) + (after ? 1 : 0));
    }
    setDragging(undefined);
    setDropAt(undefined);
  };

  let lastOpen: string | undefined;
  return (
    <div className="sections">
      {shown.map((s, i) => {
        const open = isOpen(s.id);
        const sash = open && lastOpen;
        const above = lastOpen;
        if (open) lastOpen = s.id;
        const label = s.label;
        return (
          <Fragment key={s.id}>
            {sash && above && (
              <div
                className="section-sash"
                role="separator"
                aria-orientation="horizontal"
                aria-label={`Resize ${label}`}
                tabIndex={0}
                onPointerDown={onSashDown(above, s.id)}
                onKeyDown={onSashKey(above, s.id)}
              />
            )}
            <aside
              ref={(el) => {
                if (el) boxes.current.set(s.id, el);
                else boxes.current.delete(s.id);
              }}
              aria-label={label}
              className={`section${open ? "" : " collapsed"}${dropAt?.id === s.id ? (dropAt.after ? " drop-after" : " drop-before") : ""}`}
              style={open ? { flexGrow: size(s.id) } : undefined}
              onDragOver={onDragOver(s.id)}
              onDragLeave={(e) => {
                if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDropAt(undefined);
              }}
              onDrop={onDrop(s.id)}
            >
              <div
                className="head section-head"
                draggable
                onDragStart={(e) => {
                  e.dataTransfer.effectAllowed = "move";
                  e.dataTransfer.setData("text/plain", label);
                  setDragging(s.id);
                }}
                onDragEnd={() => {
                  setDragging(undefined);
                  setDropAt(undefined);
                }}
                onContextMenu={(e) =>
                  menu.open(e, label, [
                    { label: open ? `Collapse ${label}` : `Expand ${label}`, onSelect: () => toggle(s.id) },
                    i > 0 && { label: "Move up", onSelect: () => move(s.id, i - 1) },
                    i < shown.length - 1 && { label: "Move down", onSelect: () => move(s.id, i + 1) },
                    "-",
                    { label: "Reset the layout", onSelect: () => setLayout(() => ({ order: [], collapsed: [], sizes: {} })) },
                  ])
                }
              >
                <button type="button" className="section-toggle" aria-expanded={open} aria-label={open ? `Collapse ${label}` : `Expand ${label}`} onClick={() => toggle(s.id)}>
                  <Icon name={open ? "chevd" : "chev"} size={12} />
                </button>
                {s.title ?? (
                  <span className="label" onClick={() => toggle(s.id)}>
                    {label}
                  </span>
                )}
                {open && s.tools && <span className="head-tools">{s.tools}</span>}
              </div>
              {open && <div className="section-body">{s.children}</div>}
            </aside>
          </Fragment>
        );
      })}
      {menu.menu}
    </div>
  );
}
