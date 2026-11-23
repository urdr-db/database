// A text field that suggests values as the user types: Studio's frosted
// list under the field, in place of the browser's <datalist>. The arrows
// move through the list, Enter or Tab takes the highlighted entry, Escape
// closes the list (and only the list), and typing filters it. The list
// opens as the user types, or on the down arrow. Entries that
// end with "/" are steps on a path: taking one keeps the list open for
// the next step.
import { useEffect, useId, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import { place } from "../lib/dismiss";

export interface Suggestion {
  /** What the field holds after taking it. */
  value: string;
  /** What the list shows; `value` by default. */
  label?: string;
  /** Beside the label, such as "collection". */
  detail?: string;
}

export interface ComboboxProps {
  label: string;
  value: string;
  onChange(value: string): void;
  /** The suggestions for `text`, the field's text; called as it changes. */
  suggest(text: string): Promise<Suggestion[]>;
  /** Set to the list while it shows, so that a popover the field sits in
   * counts a press in it as inside. */
  listRef?: RefObject<HTMLDivElement | null>;
  className?: string;
  placeholder?: string;
  autoFocus?: boolean;
}

/** Entries that fit `typed`: those starting with it first, then those
 * containing it, ignoring case. */
export function rank(entries: Suggestion[], typed: string): Suggestion[] {
  const t = typed.toLowerCase();
  const label = (s: Suggestion) => (s.label ?? s.value).toLowerCase();
  const starts = entries.filter((s) => label(s).startsWith(t));
  const contains = entries.filter((s) => !label(s).startsWith(t) && label(s).includes(t));
  return [...starts, ...contains];
}

export function Combobox({ label, value, onChange, suggest, listRef, className = "input small", placeholder, autoFocus }: ComboboxProps) {
  const input = useRef<HTMLInputElement>(null);
  const own = useRef<HTMLDivElement>(null);
  const list = listRef ?? own;
  const id = useId();
  const [open, setOpen] = useState(false);
  const [options, setOptions] = useState<Suggestion[]>([]);
  const [active, setActive] = useState(0);
  const [at, setAt] = useState<{ left: number; top: number; width: number }>();
  // The latest request wins; older answers are dropped.
  const asked = useRef(0);

  const refresh = (text: string) => {
    const n = ++asked.current;
    suggest(text).then(
      (s) => {
        if (n !== asked.current) return;
        setOptions(s);
        // What is typed in full stays highlighted, so Enter keeps it.
        setActive(Math.max(0, s.findIndex((o) => o.value === text)));
        // Nothing to offer once the text is the one entry that fits.
        const done = s.length === 1 && s[0]!.value === text;
        setOpen(s.length > 0 && !done && document.activeElement === input.current);
      },
      () => n === asked.current && setOpen(false),
    );
  };

  const take = (s: Suggestion) => {
    onChange(s.value);
    if (s.value.endsWith("/")) refresh(s.value);
    else setOpen(false);
    input.current?.focus();
  };

  useLayoutEffect(() => {
    if (!open || !input.current || !list.current) return;
    const b = input.current.getBoundingClientRect();
    const l = list.current.getBoundingClientRect();
    setAt({ ...place(b.left, b.bottom + 4, Math.max(b.width, l.width), l.height, b.right, b.top - 4), width: b.width });
  }, [open, options, list]);

  useLayoutEffect(() => {
    if (open) list.current?.querySelector(`[data-i="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [open, active, list]);

  // Escape closes the list before it reaches the popover around the field:
  // listening from the start, and child effects running first, puts this
  // listener ahead of the popover's.
  const openRef = useRef(open);
  openRef.current = open;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || !openRef.current || document.activeElement !== input.current) return;
      e.stopImmediatePropagation();
      e.preventDefault();
      setOpen(false);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  return (
    <>
      <input
        ref={input}
        className={className}
        role="combobox"
        aria-label={label}
        aria-autocomplete="list"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-activedescendant={open ? `${id}-${active}` : undefined}
        value={value}
        placeholder={placeholder}
        autoFocus={autoFocus}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => {
          onChange(e.target.value);
          refresh(e.target.value);
        }}
        onBlur={() => setOpen(false)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" && !open) {
            e.preventDefault();
            refresh(value);
            return;
          }
          if (!open) return;
          if (e.key === "ArrowDown") setActive((a) => Math.min(options.length - 1, a + 1));
          else if (e.key === "ArrowUp") setActive((a) => Math.max(0, a - 1));
          else if (e.key === "Enter" || e.key === "Tab") {
            const s = options[active];
            // Taking what is already typed lets Enter submit the form.
            if (!s || s.value === value) {
              setOpen(false);
              return;
            }
            take(s);
          } else return;
          e.preventDefault();
        }}
      />
      {open &&
        createPortal(
          <div
            ref={list}
            id={id}
            className="listbox"
            role="listbox"
            aria-label={label}
            style={at ? { left: at.left, top: at.top, minWidth: at.width } : { left: 0, top: 0, visibility: "hidden" }}
          >
            {options.map((s, i) => (
              <div
                key={s.value}
                id={`${id}-${i}`}
                data-i={i}
                role="option"
                aria-selected={i === active}
                className={i === active ? "option active" : "option"}
                onMouseMove={() => i !== active && setActive(i)}
                // Keeps the focus in the field.
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => take(s)}
              >
                <span className="mono">{s.label ?? s.value}</span>
                {s.detail && <span className="detail">{s.detail}</span>}
              </div>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}
