// Studio's own menus on frosted glass (docs/studio/design.md: glass only for
// what floats). A right-click opens the menu of what is under the pointer,
// listing what can be done with it; its last item, "Open browser menu",
// lets the next right-click through to the browser's own menu, as
// Shift+right-click always does.
import { useLayoutEffect, useRef, useState, type MouseEvent, type ReactNode, type Ref } from "react";
import { Icon } from "./Icon";
import { createPortal } from "react-dom";
import { place, useDismiss } from "../lib/dismiss";

export interface MenuAction {
  label: ReactNode;
  /** Shown on the right, such as a shortcut or a path. */
  hint?: string;
  onSelect(): void;
  disabled?: boolean;
}

/** An action, or a line between groups of actions. */
export type MenuEntry = MenuAction | "-";

export interface MenuProps {
  label: string;
  items: MenuEntry[];
  x: number;
  y: number;
  onClose(): void;
}

/** Moves the highlight in a menu by the arrow, Home and End keys: the
 * focused item is the highlighted one. With none yet, Down goes to the
 * first item and Up to the last, as in a desktop menu. */
export function menuKey(box: HTMLElement, e: { key: string; preventDefault(): void }): boolean {
  const by = ({ ArrowDown: 1, ArrowUp: -1, Home: -Infinity, End: Infinity } as Record<string, number>)[e.key];
  if (by === undefined) return false;
  e.preventDefault();
  const all = Array.from(box.querySelectorAll<HTMLElement>('[role="menuitem"]:not([aria-disabled="true"])'));
  if (!all.length) return true;
  const i = all.indexOf(document.activeElement as HTMLElement);
  const next = by === Infinity || (i < 0 && by === -1) ? all.length - 1 : by === -Infinity || i < 0 ? 0 : (i + by + all.length) % all.length;
  all[next]!.focus();
  return true;
}

/** The highlight follows the pointer: the item under it takes the focus. */
export function hoverItem(e: MouseEvent<HTMLElement>) {
  const item = e.currentTarget;
  if (item.getAttribute("aria-disabled") !== "true" && document.activeElement !== item) item.focus();
}

/** The pointer left the menu: nothing is highlighted, as in a desktop
 * menu, and the keys still work from the menu itself. */
export function leaveMenu(e: MouseEvent<HTMLElement>) {
  const box = e.currentTarget;
  if (box.contains(document.activeElement) && document.activeElement !== box) box.focus();
}

export function Menu({ label, items, x, y, onClose }: MenuProps) {
  const box = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState({ left: x, top: y });
  const returnTo = useRef<Element | null>(null);
  useDismiss([box], onClose);

  useLayoutEffect(() => {
    returnTo.current = document.activeElement;
    const r = box.current!.getBoundingClientRect();
    setAt(place(x, y, r.width, r.height));
    // Opened, nothing is highlighted until the pointer or a key moves.
    box.current!.focus();
    return () => {
      if (returnTo.current instanceof HTMLElement && returnTo.current.isConnected) returnTo.current.focus();
    };
  }, [x, y]);

  return createPortal(
    <div
      ref={box}
      className="menu"
      role="menu"
      aria-label={label}
      tabIndex={-1}
      style={{ left: at.left, top: at.top }}
      onContextMenu={(e) => e.preventDefault()}
      onMouseLeave={leaveMenu}
      onKeyDown={(e) => {
        if (menuKey(e.currentTarget, e)) return;
        if (e.key === "Tab") {
          e.preventDefault();
          onClose();
        }
      }}
    >
      {items.map((item, i) =>
        item === "-" ? (
          <div key={i} className="sep" role="separator" />
        ) : (
          <button
            key={i}
            type="button"
            role="menuitem"
            tabIndex={-1}
            className="menu-item"
            aria-disabled={item.disabled || undefined}
            onMouseMove={hoverItem}
            onClick={() => {
              if (item.disabled) return;
              onClose();
              item.onSelect();
            }}
          >
            <span className="text">{item.label}</span>
            {item.hint && <span className="hint">{item.hint}</span>}
          </button>
        ),
      )}
    </div>,
    document.body,
  );
}

/** The next right-click goes to the browser, once. */
let passThrough = false;

/** Drops separators at either end and doubled ones, left by actions the
 * user may not take. */
function tidy(items: (MenuEntry | false | undefined)[]): MenuEntry[] {
  const out: MenuEntry[] = [];
  for (const item of items) {
    if (!item) continue;
    if (item === "-" && (out.length === 0 || out[out.length - 1] === "-")) continue;
    out.push(item);
  }
  while (out[out.length - 1] === "-") out.pop();
  return out;
}

/** A toolbar's "⋯" button and the menu it opens: what the toolbar has no
 * room for (docs/studio/design.md, Editor toolbar). The editor's tabs and
 * Browse's panels share it. `items` is read when the menu opens; actions
 * given as `false` are left out. `children` floats beside the button, such
 * as a form one of the items opens, and `busy` keeps it marked open then. */
export function MoreButton({
  items,
  buttonRef,
  busy,
  children,
}: {
  items: () => (MenuEntry | false | undefined)[];
  buttonRef?: Ref<HTMLButtonElement>;
  busy?: boolean;
  children?: ReactNode;
}) {
  const [at, setAt] = useState<{ x: number; y: number }>();
  return (
    <span style={{ position: "relative" }}>
      <button
        ref={buttonRef}
        type="button"
        className="btn icon"
        aria-label="More"
        title="More"
        aria-haspopup="menu"
        aria-expanded={!!at || !!busy}
        onClick={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          setAt((m) => (m ? undefined : { x: r.right - 240, y: r.bottom + 4 }));
        }}
      >
        <Icon name="more" size={14} />
      </button>
      {at && <Menu label="More" x={at.x} y={at.y} items={tidy(items())} onClose={() => setAt(undefined)} />}
      {children}
    </span>
  );
}

/** Right-click menus: `open(e, label, items)` from an onContextMenu handler,
 * and render `menu` anywhere. Actions given as `false` are left out. */
export function useContextMenu(): {
  open(e: MouseEvent, label: string, items: (MenuEntry | false | undefined)[]): void;
  menu: ReactNode;
} {
  const [state, setState] = useState<{ label: string; items: MenuEntry[]; x: number; y: number }>();
  const open = (e: MouseEvent, label: string, items: (MenuEntry | false | undefined)[]) => {
    if (e.shiftKey || passThrough) {
      passThrough = false;
      // Not to a menu further out either: the browser's own menu opens.
      e.stopPropagation();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    // The context-menu key gives no pointer position: open at the element.
    let { clientX: x, clientY: y } = e;
    if (x === 0 && y === 0) {
      const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
      x = r.left + 12;
      y = r.bottom;
    }
    const list = tidy([...items, "-", { label: "Open browser menu", hint: "⇧ Right-click", onSelect: () => (passThrough = true) }]);
    setState({ label, items: list, x, y });
  };
  const menu = state && <Menu {...state} onClose={() => setState(undefined)} />;
  return { open, menu };
}
