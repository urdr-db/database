// The head of an explorer panel: its label on the left and its actions on
// the right, as small text or icon buttons of one height. Every page's
// explorer uses it, so they look alike.
import type { ReactNode } from "react";
import { Icon, type Badge, type IconName } from "./Icon";

export function PanelHead({ label, children }: { label: string; children?: ReactNode }) {
  return (
    <div className="head">
      <span className="label">{label}</span>
      {children && <span className="head-tools">{children}</span>}
    </div>
  );
}

/** An action in a panel head: icon-only with `icon`, otherwise its label as text. */
export function HeadButton({ label, icon, badge, title, onClick }: { label: string; icon?: IconName; badge?: Badge; title?: string; onClick(): void }) {
  return icon ? (
    <button type="button" className="btn ghost icon tiny" aria-label={label} title={title ?? label} onClick={onClick}>
      <Icon name={icon} badge={badge} size={14} />
    </button>
  ) : (
    <button type="button" className="btn ghost head-text" title={title} onClick={onClick}>
      {label}
    </button>
  );
}
