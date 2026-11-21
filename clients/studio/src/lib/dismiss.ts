// Closing what floats: a menu, a list of options or a popover closes on a
// press outside it, on Escape, and when the window loses focus or resizes.
import { useEffect, useRef, type RefObject } from "react";

/** Calls `onClose` when the user presses outside every element in `inside`
 * or presses Escape. Escape stops there, so a dialog under the menu stays
 * open and a running query is not cancelled. */
export function useDismiss(inside: RefObject<HTMLElement | null>[], onClose: () => void, active = true): void {
  const close = useRef(onClose);
  close.current = onClose;
  const refs = useRef(inside);
  refs.current = inside;
  useEffect(() => {
    if (!active) return;
    const within = (t: EventTarget | null) => t instanceof Node && refs.current.some((r) => r.current?.contains(t));
    const onDown = (e: Event) => {
      if (!within(e.target)) close.current();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      e.preventDefault();
      close.current();
    };
    const onLeave = () => close.current();
    document.addEventListener("pointerdown", onDown, true);
    document.addEventListener("contextmenu", onDown, true);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("blur", onLeave);
    window.addEventListener("resize", onLeave);
    return () => {
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("contextmenu", onDown, true);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("blur", onLeave);
      window.removeEventListener("resize", onLeave);
    };
  }, [active]);
}

/** Where a box `width` wide goes under `anchor`, `gap` below it, its left
 * edge lined up with the anchor's and kept on screen. Floating boxes are
 * drawn in a portal on the page's body, since a backdrop blur inside a
 * parent that clips or blurs shows nothing behind it. */
export function below(anchor: Element, gap: number, width = anchor.getBoundingClientRect().width): { left: number; top: number; width: number } {
  const r = anchor.getBoundingClientRect();
  const margin = 8;
  return { left: Math.max(margin, Math.min(r.left, window.innerWidth - margin - width)), top: r.bottom + gap, width };
}

/** Where a floating box of size `w`×`h` goes so that it stays on screen:
 * at (x, y), or flipped to the other side of `flipX`/`flipY` when it would
 * run off the right or bottom edge. */
export function place(x: number, y: number, w: number, h: number, flipX = x, flipY = y): { left: number; top: number } {
  const margin = 8;
  let left = x;
  let top = y;
  if (left + w > window.innerWidth - margin) left = Math.max(margin, Math.min(flipX - w, window.innerWidth - margin - w));
  if (top + h > window.innerHeight - margin) top = Math.max(margin, Math.min(flipY - h, window.innerHeight - margin - h));
  return { left, top };
}
