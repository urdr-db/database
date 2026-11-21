// The plan as a tree of coloured steps, and the legend that explains the
// colours. A step with steps under it folds on a click.
import { useMemo, useState } from "react";
import { parsePlan, PLAN_KINDS, type PlanNode } from "../lib/plan";
import { Icon } from "./Icon";

export function PlanTree({ text }: { text: string }) {
  const roots = useMemo(() => parsePlan(text), [text]);
  const [folded, setFolded] = useState<Set<string>>(new Set());
  const toggle = (key: string) =>
    setFolded((f) => {
      const n = new Set(f);
      if (!n.delete(key)) n.add(key);
      return n;
    });

  const node = (n: PlanNode, key: string, level: number) => {
    const open = !folded.has(key);
    const parent = n.children.length > 0;
    return (
      <li key={key} role="treeitem" aria-level={level} aria-expanded={parent ? open : undefined} aria-label={`${n.op} ${n.detail}`.trim()}>
        <div className={`plan-step ${n.kind}`} onClick={parent ? () => toggle(key) : undefined}>
          {parent ? (
            <button type="button" className="fold" aria-label={open ? "Fold" : "Unfold"} onClick={(e) => (e.stopPropagation(), toggle(key))}>
              <Icon name={open ? "chevd" : "chev"} size={12} />
            </button>
          ) : (
            <span className="fold" />
          )}
          <span className="dot" aria-hidden="true" />
          <span className="op">{n.op}</span>
          {n.detail && <span className="detail">{n.detail}</span>}
          {parent && !open && <span className="hidden-count">{count(n)}</span>}
        </div>
        {parent && open && <ul role="group">{n.children.map((c, i) => node(c, `${key}.${i}`, level + 1))}</ul>}
      </li>
    );
  };

  return (
    <ul className="plan plan-tree" role="tree" aria-label="Plan">
      {roots.map((r, i) => node(r, String(i), 1))}
    </ul>
  );
}

/** What the colours mean; pinned under the scrolling plan. */
export function PlanLegend() {
  return (
    <div className="plan-legend" role="note" aria-label="Plan colours">
      {PLAN_KINDS.map((k) => (
        <span key={k.kind} className={k.kind}>
          <span className="swatch" aria-hidden="true" />
          {k.name}
        </span>
      ))}
    </div>
  );
}

/** How many steps a folded step hides. */
function count(n: PlanNode): number {
  return n.children.reduce((s, c) => s + 1 + count(c), 0);
}
