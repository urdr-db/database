// A safe cone from the pointer to an open hover card.
//
// CodeMirror closes a hover card as soon as the pointer leaves the word
// it is about. A card that opens a little away from the word (below the
// line, or shifted sideways to fit the window) then closes on the way to
// it. This extension draws an invisible triangle from the last point the
// editor saw to the card's corners. While the pointer moves inside that
// triangle, the editor does not hear about the moves, so the card stays.
// When the pointer stops short of the card for GRACE ms, or leaves the
// triangle, the editor hears where it is and decides as it always has.
//
// Once the pointer is on a card, the card keeps its side of the line.
// CodeMirror otherwise moves a card that grows (more fixes, all allowed
// values) to the other side when it no longer fits, out from under the
// pointer, and the next move closes it. A card too tall for its side
// scrolls instead.
//
// It covers every hover card of the view: CodeMirror's hover tooltips
// (problems, attribute and element cards) and the problem list of the
// lint gutter's markers.

import { EditorView, getTooltip, showTooltip, ViewPlugin, type Tooltip } from "@codemirror/view";

/** How long the pointer may rest inside the cone before the editor hears of it. */
export const GRACE = 300;
/** Slack around a card, as CodeMirror's own test for being in one. */
const MARGIN = 4;
/** How far behind the pointer the cone starts, so it is not a needle at its tip. */
const BACK = 2;

type Point = { x: number; y: number };
type Box = { left: number; top: number; right: number; bottom: number };

/** Events this extension sends itself, which it lets through. */
const replayed = new WeakSet<Event>();

function sign(p: Point, a: Point, b: Point): number {
  return (p.x - b.x) * (a.y - b.y) - (a.x - b.x) * (p.y - b.y);
}

function inTriangle(p: Point, a: Point, b: Point, c: Point): boolean {
  const d1 = sign(p, a, b);
  const d2 = sign(p, b, c);
  const d3 = sign(p, c, a);
  const neg = d1 < 0 || d2 < 0 || d3 < 0;
  const pos = d1 > 0 || d2 > 0 || d3 > 0;
  return !(neg && pos);
}

function inBox(p: Point, r: Box, margin: number): boolean {
  return p.x >= r.left - margin && p.x <= r.right + margin && p.y >= r.top - margin && p.y <= r.bottom + margin;
}

/** Whether `p` lies in the cone from `apex` to the card `r`: the
 * smallest convex shape that holds both. */
export function inCone(apex: Point, r: Box, p: Point): boolean {
  if (inBox(p, r, MARGIN)) return true;
  const cx = (r.left + r.right) / 2;
  const cy = (r.top + r.bottom) / 2;
  const len = Math.hypot(cx - apex.x, cy - apex.y) || 1;
  const a = { x: apex.x - ((cx - apex.x) / len) * BACK, y: apex.y - ((cy - apex.y) / len) * BACK };
  const l = r.left - MARGIN;
  const t = r.top - MARGIN;
  const rt = r.right + MARGIN;
  const b = r.bottom + MARGIN;
  const tl = { x: l, y: t };
  const tr = { x: rt, y: t };
  const br = { x: rt, y: b };
  const bl = { x: l, y: b };
  // The hull of a point and a box is the union of the triangles from the
  // point to each pair of the box's corners.
  const pairs: [Point, Point][] = [[tl, tr], [tr, br], [br, bl], [bl, tl], [tl, br], [tr, bl]];
  return pairs.some(([c, d]) => inTriangle(p, a, c, d));
}

function distance(p: Point, r: Box): number {
  const dx = Math.max(r.left - p.x, 0, p.x - r.right);
  const dy = Math.max(r.top - p.y, 0, p.y - r.bottom);
  return Math.hypot(dx, dy);
}

class Cone {
  /** The last point the editor heard of. */
  apex: Point | null = null;
  /** Whether moves are being kept from the editor. */
  held = false;
  /** Whether the editor's own `mouseleave` was kept from it. */
  leftHeld = false;
  last: { x: number; y: number; target: EventTarget | null } | null = null;
  nearest = Infinity;
  timer: ReturnType<typeof setTimeout> | null = null;

  constructor(readonly view: EditorView) {
    window.addEventListener("mousemove", this.move, true);
    window.addEventListener("mouseleave", this.leave, true);
  }

  /** The open hover cards of this view. */
  cards(): Box[] {
    return this.open().map(([, r]) => r);
  }

  open(): [Tooltip, Box][] {
    const out: [Tooltip, Box][] = [];
    for (const t of this.view.state.facet(showTooltip)) {
      if (!t) continue;
      const dom = getTooltip(this.view, t)?.dom;
      if (!dom || !(dom.classList.contains("cm-tooltip-hover") || dom.classList.contains("cm-tooltip-lint"))) continue;
      const r = dom.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) out.push([t, r]);
    }
    return out;
  }

  move = (e: MouseEvent) => {
    if (replayed.has(e)) return;
    const p = { x: e.clientX, y: e.clientY };
    if (this.view.dom.contains(e.target as Node | null)) this.leftHeld = false;
    const open = e.buttons ? [] : this.open();
    const cards = open.map(([, r]) => r);
    if (!cards.length) {
      this.reset();
      this.apex = p;
      return;
    }
    const on = open.find(([, r]) => inBox(p, r, MARGIN));
    if (on) {
      // CodeMirror reads the side rule from the tooltip at each placing,
      // and keeps the side it last chose; the tooltip lives as long as
      // the card does.
      (on[0] as { strictSide?: boolean }).strictSide = true;
      // On the card: the editor, told the pointer left for the card,
      // closes it when the pointer leaves the card again.
      if (this.leftHeld) this.replayLeave(e.target);
      this.reset();
      return;
    }
    const apex = this.apex;
    if (apex && cards.some((r) => inCone(apex, r, p))) {
      e.stopPropagation();
      this.hold(p, e.target, cards);
      return;
    }
    // Out of the cone: the editor hears this move, as it would have.
    if (this.leftHeld && !this.view.dom.contains(e.target as Node | null)) this.replayLeave(e.target);
    this.reset();
    this.apex = p;
  };

  leave = (e: MouseEvent) => {
    if (e.target !== this.view.dom || replayed.has(e) || !this.apex) return;
    const cards = this.cards();
    const to = e.relatedTarget as Node | null;
    if (!cards.length || (to && to instanceof Element && to.closest(".cm-tooltip"))) return;
    const p = { x: e.clientX, y: e.clientY };
    const apex = this.apex;
    if (!cards.some((r) => inCone(apex, r, p))) return;
    e.stopPropagation();
    this.leftHeld = true;
    this.hold(p, e.relatedTarget, cards);
  };

  hold(p: Point, target: EventTarget | null, cards: Box[]) {
    this.held = true;
    this.last = { ...p, target };
    const d = Math.min(...cards.map((r) => distance(p, r)));
    // Rest, or drift without getting closer, and the grace runs out.
    if (this.timer === null || d < this.nearest - 0.5) {
      if (this.timer !== null) clearTimeout(this.timer);
      this.timer = setTimeout(this.release, GRACE);
    }
    this.nearest = Math.min(this.nearest, d);
  }

  /** The grace is over: tell the editor where the pointer rests. */
  release = () => {
    this.timer = null;
    const last = this.last;
    if (!this.held || !last) return;
    let target = last.target instanceof Element && last.target.isConnected ? last.target : null;
    target ??= document.elementFromPoint(last.x, last.y);
    const inside = !!target && this.view.dom.contains(target);
    if (this.leftHeld && !inside) this.replayLeave(target);
    this.reset();
    this.apex = { x: last.x, y: last.y };
    if (target) {
      const ev = new MouseEvent("mousemove", { bubbles: true, cancelable: true, clientX: last.x, clientY: last.y, view: window });
      replayed.add(ev);
      target.dispatchEvent(ev);
    }
  };

  replayLeave(to: EventTarget | null) {
    this.leftHeld = false;
    const last = this.last;
    const ev = new MouseEvent("mouseleave", {
      clientX: last?.x ?? 0,
      clientY: last?.y ?? 0,
      relatedTarget: to,
      view: window,
    });
    replayed.add(ev);
    this.view.dom.dispatchEvent(ev);
  }

  reset() {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    this.held = false;
    this.leftHeld = false;
    this.last = null;
    this.nearest = Infinity;
  }

  destroy() {
    this.reset();
    window.removeEventListener("mousemove", this.move, true);
    window.removeEventListener("mouseleave", this.leave, true);
  }
}

/** Keeps a hover card open while the pointer moves towards it, and
 * on its side of the line while the pointer is on it. */
export function hoverCone() {
  return [
    ViewPlugin.define((view) => new Cone(view)),
    // A card kept on its side may be shortened to fit; it scrolls then.
    EditorView.baseTheme({ ".cm-tooltip.cm-tooltip-hover, .cm-tooltip.cm-tooltip-lint": { overflowY: "auto" } }),
  ];
}
