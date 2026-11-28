// A splitter between two panels: drag it, or focus it and use the arrow
// keys, to resize the panel before it. A double-click puts the panel back to
// its first size (`onReset`, or `size.initial`). It sits in the 6 px gap between the panels.
import { useRef, type KeyboardEvent, type PointerEvent } from "react";
import type { Size } from "../lib/layout";

export interface SplitterProps {
  /** "x" between panels side by side, "y" between panels one above the other. */
  axis: "x" | "y";
  label: string;
  value: number;
  size: Size;
  onChange(v: number): void;
  /** A double-click: back to the first size. Without it, `size.initial`. */
  onReset?(): void;
  /** The panel resized is after the splitter, so dragging toward it grows it. */
  after?: boolean;
}

const STEP = 16;

export function Splitter({ axis, label, value, size, onChange, onReset, after = false }: SplitterProps) {
  const drag = useRef<{ from: number; start: number } | undefined>(undefined);
  const sign = after ? -1 : 1;

  const down = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { from: axis === "x" ? e.clientX : e.clientY, start: value };
    document.body.dataset.resizing = axis;
  };
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    onChange(d.start + sign * ((axis === "x" ? e.clientX : e.clientY) - d.from));
  };
  const up = (e: PointerEvent<HTMLDivElement>) => {
    drag.current = undefined;
    delete document.body.dataset.resizing;
    if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
  };
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    const grow = axis === "x" ? (after ? "ArrowLeft" : "ArrowRight") : after ? "ArrowUp" : "ArrowDown";
    const shrink = axis === "x" ? (after ? "ArrowRight" : "ArrowLeft") : after ? "ArrowDown" : "ArrowUp";
    const next =
      e.key === grow ? value + STEP : e.key === shrink ? value - STEP : e.key === "Home" ? size.min : e.key === "End" ? size.max : undefined;
    if (next === undefined) return;
    e.preventDefault();
    onChange(next);
  };

  return (
    <div
      className={`splitter ${axis}`}
      role="separator"
      tabIndex={0}
      aria-label={label}
      aria-orientation={axis === "x" ? "vertical" : "horizontal"}
      aria-valuenow={value}
      aria-valuemin={size.min}
      aria-valuemax={size.max}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onPointerCancel={up}
      onDoubleClick={() => (onReset ? onReset() : onChange(size.initial))}
      onKeyDown={key}
    />
  );
}
