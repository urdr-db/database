// A small floating dialog on frosted glass (docs/studio/design.md: glass only
// for what floats). Escape or a click outside closes it.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

/** With `wide`, room for a list, such as a schema check's results. */
export function Dialog({ title, children, onClose, wide }: { title: string; children: ReactNode; onClose: () => void; wide?: boolean }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    box.current?.querySelector<HTMLElement>("input, button.primary, button.danger")?.focus();
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  // On the page's body, so that its glass blurs what is behind it.
  return createPortal(
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={wide ? "dialog wide" : "dialog"} role="dialog" aria-modal="true" aria-label={title} ref={box}>
        <h2>{title}</h2>
        {children}
      </div>
    </div>,
    document.body,
  );
}

/** Asks for one name, such as a new database's. */
export function NameDialog({
  title,
  label,
  action,
  prefix,
  initial = "",
  note,
  onSubmit,
  onClose,
}: {
  title: string;
  label: string;
  action: string;
  prefix?: string;
  initial?: string;
  /** A line under the field about the name typed so far, if any. */
  note?: (name: string) => ReactNode;
  onSubmit: (name: string) => Promise<void>;
  onClose: () => void;
}) {
  const [name, setName] = useState(initial);
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title={title} onClose={onClose}>
      <form
        className="dialog-form"
        onSubmit={async (e) => {
          e.preventDefault();
          setBusy(true);
          setError(undefined);
          try {
            await onSubmit(name.trim());
            onClose();
          } catch (err) {
            setError(err instanceof Error ? err.message : String(err));
          } finally {
            setBusy(false);
          }
        }}
      >
        <label className="field">
          <span>{label}</span>
          <span className="prefixed">
            {prefix && <span className="mono prefix">{prefix}</span>}
            <input className="input" value={name} onChange={(e) => setName(e.target.value)} required spellCheck={false} autoCapitalize="off" />
          </span>
        </label>
        {note?.(name.trim()) && <div className="dialog-note">{note(name.trim())}</div>}
        {error && (
          <div className="notice error" role="alert">
            {error}
          </div>
        )}
        <div className="buttons">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={busy || !name.trim()}>
            {action}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** Asks before something that cannot be undone. */
export function ConfirmDialog({
  title,
  children,
  action,
  cancel = "Cancel",
  danger = true,
  onConfirm,
  onClose,
}: {
  title: string;
  children: ReactNode;
  action: string;
  /** The label of the button that closes without acting. */
  cancel?: string;
  /** A red button, for what cannot be undone. */
  danger?: boolean;
  onConfirm: () => Promise<void>;
  onClose: () => void;
}) {
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title={title} onClose={onClose}>
      <div className="dialog-form">
        <div style={{ color: "var(--muted)" }}>{children}</div>
        {error && (
          <div className="notice error" role="alert">
            {error}
          </div>
        )}
        <div className="buttons">
          <button type="button" className="btn" onClick={onClose}>
            {cancel}
          </button>
          <button
            type="button"
            className={danger ? "btn danger" : "btn primary"}
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              try {
                await onConfirm();
                onClose();
              } catch (err) {
                setError(err instanceof Error ? err.message : String(err));
              } finally {
                setBusy(false);
              }
            }}
          >
            {action}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

/**
 * A dialog around a form of the caller's fields: submitting runs
 * `onSubmit`, shows its error if it fails, and closes the dialog if not.
 */
export function FormDialog({
  title,
  action,
  valid = true,
  danger = false,
  children,
  onSubmit,
  onClose,
}: {
  title: string;
  action: string;
  valid?: boolean;
  danger?: boolean;
  children: ReactNode;
  onSubmit: () => Promise<void>;
  onClose: () => void;
}) {
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title={title} onClose={onClose}>
      <form
        className="dialog-form"
        onSubmit={async (e) => {
          e.preventDefault();
          setBusy(true);
          setError(undefined);
          try {
            await onSubmit();
            onClose();
          } catch (err) {
            setError(err instanceof Error ? err.message : String(err));
          } finally {
            setBusy(false);
          }
        }}
      >
        {children}
        {error && (
          <div className="notice error" role="alert">
            {error}
          </div>
        )}
        <div className="buttons">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className={danger ? "btn danger" : "btn primary"} disabled={busy || !valid}>
            {action}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
