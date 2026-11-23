// Studio's own drop-down: a button that opens a frosted list of options, in
// place of the browser's <select>. It works by keyboard as a select does:
// arrows, Home and End, typing a letter, Enter or Space to pick, Escape.
import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { place, useDismiss } from "../lib/dismiss";
import { Icon } from "./Icon";

export interface SelectOption<T> {
  value: T;
  label: string;
  /** Options with the same group are listed under its name. */
  group?: string;
}

export interface SelectProps<T> {
  /** The accessible name, such as the field's label. */
  label: string;
  value: T;
  options: SelectOption<T>[];
  onChange(value: NoInfer<T>): void;
  /** "quiet" for the pickers above the editor: a label and the value, no box. */
  variant?: "input" | "quiet";
  small?: boolean;
  /** Shown when no option has the value. */
  placeholder?: string;
  /** Before the value in the quiet variant, such as "Output". */
  prefix?: ReactNode;
}

export function Select<T extends string | number>({ label, value, options, onChange, variant = "input", small, placeholder, prefix }: SelectProps<T>) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const id = useId();
  const current = options.find((o) => o.value === value);
  const [active, setActive] = useState(0);
  const [at, setAt] = useState<{ left: number; top: number; minWidth: number }>();
  const typed = useRef({ text: "", at: 0 });

  useDismiss([button, list], () => setOpen(false), open);

  /** Opened by a key, the current option is highlighted; by the pointer,
   * none is until the pointer moves over one, as in a desktop menu. The
   * current option is marked by its check either way. */
  const show = (byKey: boolean) => {
    setActive(byKey ? Math.max(0, options.findIndex((o) => o.value === value)) : -1);
    setOpen(true);
  };
  const pick = (i: number) => {
    const o = options[i];
    setOpen(false);
    button.current?.focus();
    if (o && o.value !== value) onChange(o.value);
  };

  useLayoutEffect(() => {
    if (!open || !button.current || !list.current) return;
    const b = button.current.getBoundingClientRect();
    const l = list.current.getBoundingClientRect();
    setAt({ ...place(b.left, b.bottom + 4, l.width, l.height, b.right, b.top - 4), minWidth: b.width });
  }, [open]);

  useLayoutEffect(() => {
    if (open) list.current?.querySelector(`[data-i="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [open, active]);

  const onKey = (e: KeyboardEvent) => {
    const k = e.key;
    if (!open) {
      if (k === "ArrowDown" || k === "ArrowUp" || k === "Enter" || k === " ") {
        e.preventDefault();
        show(true);
      }
      return;
    }
    if (k === "ArrowDown") setActive((a) => Math.min(options.length - 1, a + 1));
    else if (k === "ArrowUp") setActive((a) => (a < 0 ? options.length - 1 : Math.max(0, a - 1)));
    else if (k === "Home") setActive(0);
    else if (k === "End") setActive(options.length - 1);
    else if (k === "Enter" || k === " ") pick(active);
    else if (k === "Tab") setOpen(false);
    else if (k.length === 1 && /\S/.test(k)) {
      const now = Date.now();
      typed.current = { text: (now - typed.current.at < 700 ? typed.current.text : "") + k.toLowerCase(), at: now };
      const i = options.findIndex((o) => o.label.toLowerCase().startsWith(typed.current.text));
      if (i >= 0) setActive(i);
    } else return;
    if (k !== "Tab") e.preventDefault();
  };

  let lastGroup: string | undefined;
  return (
    <>
      <button
        ref={button}
        type="button"
        role="combobox"
        aria-label={label}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-activedescendant={open && active >= 0 ? `${id}-${active}` : undefined}
        className={variant === "quiet" ? "quiet select" : `input select${small ? " small" : ""}`}
        onClick={(e) => (open ? setOpen(false) : show(e.detail === 0))}
        onKeyDown={onKey}
      >
        {prefix}
        <span className={variant === "quiet" ? "value" : current ? "value" : "value placeholder"}>{current?.label ?? placeholder ?? ""}</span>
        <Icon name="chevd" size={12} />
      </button>
      {open &&
        createPortal(
          <div
            ref={list}
            id={id}
            className="listbox"
            role="listbox"
            aria-label={label}
            onMouseLeave={() => setActive(-1)}
            style={at ? { left: at.left, top: at.top, minWidth: at.minWidth } : { left: 0, top: 0, visibility: "hidden" }}
          >
            {options.map((o, i) => {
              const head = o.group !== lastGroup && o.group;
              lastGroup = o.group;
              return (
                <div key={i} style={{ display: "contents" }}>
                  {head && (
                    <div className="group" role="presentation">
                      {head}
                    </div>
                  )}
                  <div
                    id={`${id}-${i}`}
                    data-i={i}
                    role="option"
                    aria-selected={o.value === value}
                    className={i === active ? "option active" : "option"}
                    // Not on mouseenter: a list that opens under a resting
                    // pointer keeps the keyboard's choice.
                    onMouseMove={() => i !== active && setActive(i)}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => pick(i)}
                  >
                    <span>{o.label}</span>
                    {o.value === value && <Icon name="check" size={14} />}
                  </div>
                </div>
              );
            })}
          </div>,
          document.body,
        )}
    </>
  );
}
