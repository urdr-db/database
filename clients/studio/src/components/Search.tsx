// The search in the title bar, Studio's command palette: Ctrl+K (⌘K on a
// Mac) or a click puts the cursor in it, and a glass list under it finds
// Studio's commands, the databases, their collections and documents, and
// the guide's pages. Typing a path such as `dict/haller/` lists what is in
// that collection. Arrow keys move through the list, Enter picks, Escape
// leaves (docs/studio/design.md, "Layout").
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { Client } from "@urdr/client";
import { ORDER } from "../guides/content";
import { below, useDismiss } from "../lib/dismiss";
import { Icon, type Badge, type IconName } from "./Icon";

/** One of Studio's commands. */
export interface Command {
  label: string;
  /** Other words it is found by. */
  words?: string;
  /** A shortcut, shown on the right. */
  hint?: string;
  icon: IconName;
  /** What the command does to the thing its icon shows. */
  badge?: Badge;
  run(): void;
}

export interface SearchProps {
  /** None in the offline app before a login: only commands and guides are found. */
  client?: Client;
  commands: Command[];
  /** Shows a database, a collection or (with `document`) a document in Browse. */
  onBrowse(database: string, path: string, document?: string): void;
  onGuide(file: string): void;
}

interface Result {
  key: string;
  group: string;
  icon: IconName;
  badge?: Badge;
  label: ReactNode;
  hint?: string;
  run(): void;
}

/** A place in a database: a collection (`path`, "" for the database) or a document in it. */
interface Entry {
  database: string;
  path: string;
  document?: string;
}

const mac = typeof navigator !== "undefined" && navigator.platform.startsWith("Mac");
/** The shortcut that opens the search. */
export const SEARCH_KEY = mac ? "⌘K" : "Ctrl K";
/** Results shown per group, at most. */
const PER_GROUP = 8;

const full = (e: Entry) => [e.database, e.path, e.document].filter(Boolean).join("/");

/** 0 for a match at the start of `text` or of a word in it, 1 inside, -1 for none. */
function rank(text: string, q: string): number {
  const t = text.toLowerCase();
  const i = t.indexOf(q);
  if (i < 0) return -1;
  return i === 0 || /[\s/._-]/.test(t[i - 1]!) ? 0 : 1;
}

function best<T>(items: T[], text: (t: T) => string, q: string): T[] {
  return items
    .map((item) => ({ item, r: rank(text(item), q) }))
    .filter((x) => x.r >= 0)
    .sort((a, b) => a.r - b.r)
    .slice(0, PER_GROUP)
    .map((x) => x.item);
}

export function Search({ client, commands, onBrowse, onGuide }: SearchProps) {
  const input = useRef<HTMLInputElement>(null);
  const field = useRef<HTMLSpanElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const returnTo = useRef<Element | null>(null);
  const [text, setText] = useState("");
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  // The databases and what is at their top, read once per opening.
  const [places, setPlaces] = useState<Entry[]>([]);
  // What is in a collection named by a typed path, by `database/path`.
  const [listed, setListed] = useState<Map<string, Entry[]>>(new Map());

  const close = (refocus = true) => {
    setOpen(false);
    setText("");
    setActive(0);
    if (refocus && returnTo.current instanceof HTMLElement && returnTo.current.isConnected) returnTo.current.focus();
    else input.current?.blur();
    returnTo.current = null;
  };
  // A right-click menu opened on the field (Select all, Paste) keeps it open.
  const menu = useMemo(() => ({ get current() { return document.querySelector<HTMLElement>(".menu"); } }), []);
  useDismiss([box, input, menu], () => close(false), open);

  // The list hangs under the field, drawn on the page's body so that its
  // glass blurs what is behind it (a resize closes it, see useDismiss).
  const [at, setAt] = useState<{ left: number; top: number; width: number }>();
  useLayoutEffect(() => {
    if (open && field.current) setAt(below(field.current, 6));
  }, [open]);

  // Ctrl+K or ⌘K from anywhere, from the moment the search is drawn.
  useLayoutEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() === "k" && (mac ? e.metaKey : e.ctrlKey) && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        if (document.activeElement !== input.current) returnTo.current = document.activeElement;
        input.current?.focus();
        input.current?.select();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  // On opening, the databases and the collections and documents at their top.
  useEffect(() => {
    if (!open || !client) return;
    let stop = false;
    void (async () => {
      try {
        const databases = await client.listDatabases();
        const tops = await Promise.all(
          databases.slice(0, 50).map(async (database): Promise<Entry[]> => {
            try {
              const l = await client.listCollection(database, "");
              return [
                ...l.collections.map((path) => ({ database, path })),
                ...l.resources.map((r) => ({ database, path: "", document: r.name })),
              ];
            } catch {
              return [];
            }
          }),
        );
        if (!stop) setPlaces([...databases.map((database) => ({ database, path: "" })), ...tops.flat()]);
      } catch {
        // Without a listing the search still finds commands and guides.
      }
    })();
    return () => {
      stop = true;
    };
  }, [open, client]);

  const q = text.trim().toLowerCase();
  // A typed path: the collection before the last "/", and the start of a name in it.
  const slash = text.trim().lastIndexOf("/");
  const dir = slash > 0 ? text.trim().slice(0, slash) : undefined;
  useEffect(() => {
    if (!open || !client || !dir || listed.has(dir)) return;
    const [database, ...rest] = dir.split("/");
    if (!database) return;
    const path = rest.join("/");
    let stop = false;
    client.listCollection(database, path).then(
      (l) => {
        if (stop) return;
        const entries: Entry[] = [
          ...l.collections.map((p) => ({ database, path: p })),
          ...l.resources.map((r) => ({ database, path, document: r.name })),
        ];
        setListed((m) => new Map(m).set(dir, entries));
      },
      () => !stop && setListed((m) => new Map(m).set(dir, [])),
    );
    return () => {
      stop = true;
    };
  }, [open, dir, listed, client]);

  const results = useMemo((): Result[] => {
    const out: Result[] = [];
    const found = best(commands, (c) => `${c.label} ${c.words ?? ""}`, q);
    for (const c of found) out.push({ key: `c:${c.label}`, group: "Commands", icon: c.icon, badge: c.badge, label: c.label, hint: c.hint, run: c.run });
    const placeResult = (e: Entry): Result => ({
      key: `p:${full(e)}`,
      group: e.document ? "Documents" : e.path ? "Collections" : "Databases",
      icon: e.document ? "xml" : e.path ? "folder" : "db",
      label: <span className="mono">{full(e)}</span>,
      hint: e.document ? "Preview" : "Browse",
      run: () => onBrowse(e.database, e.path, e.document),
    });
    if (dir !== undefined) {
      const name = text.trim().slice(slash + 1).toLowerCase();
      const inside = listed.get(dir) ?? [];
      for (const e of best(inside, (x) => (x.document ?? x.path.split("/").pop() ?? ""), name)) out.push(placeResult(e));
    } else if (q) {
      for (const group of ["Databases", "Collections", "Documents"]) {
        const of = places.filter((e) => (e.document ? "Documents" : e.path ? "Collections" : "Databases") === group);
        for (const e of best(of, full, q)) out.push(placeResult(e));
      }
    } else {
      for (const e of places.filter((p) => !p.path && !p.document).slice(0, PER_GROUP)) out.push(placeResult(e));
    }
    if (q) {
      for (const p of best(ORDER, (g) => g.title, q)) {
        out.push({ key: `g:${p.file}`, group: "Guides", icon: "book", label: p.title, run: () => onGuide(p.file) });
      }
    }
    // Keep the groups together, in the order they first appear.
    const order = [...new Set(out.map((r) => r.group))];
    return order.flatMap((g) => out.filter((r) => r.group === g));
  }, [commands, places, listed, q, dir, slash, text, onBrowse, onGuide]);

  useEffect(() => setActive(0), [q]);

  const pick = (r: Result) => {
    close(false);
    r.run();
  };

  return (
    <span ref={field} className="search-box">
      <label className="search-field">
        <Icon name="search" size={14} />
        <input
          ref={input}
          role="combobox"
          aria-label="Search Studio"
          aria-expanded={open}
          aria-controls="search-results"
          aria-autocomplete="list"
          aria-activedescendant={open && results[active] ? `search-${active}` : undefined}
          placeholder={client ? "Search databases, documents and commands" : "Search commands and guides"}
          value={text}
          onFocus={(e) => {
            if (!returnTo.current && e.relatedTarget instanceof Element) returnTo.current = e.relatedTarget;
            setOpen(true);
          }}
          onChange={(e) => {
            setText(e.target.value);
            setOpen(true);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              const n = results.length;
              if (n) setActive((a) => (a + (e.key === "ArrowDown" ? 1 : n - 1)) % n);
            } else if (e.key === "Enter") {
              e.preventDefault();
              const r = results[active];
              if (r) pick(r);
            } else if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              close();
            }
          }}
        />
        {!open && <kbd>{SEARCH_KEY}</kbd>}
      </label>
      {open &&
        createPortal(
          <div
            ref={box}
            id="search-results"
            className="listbox search-results"
            role="listbox"
            aria-label="Search results"
            style={at ? { left: at.left, top: at.top, width: at.width } : { visibility: "hidden" }}
            onMouseDown={(e) => e.preventDefault()}
          >
            {results.length === 0 && <div className="empty">{q ? `Nothing matches “${text.trim()}”.` : "Type to search."}</div>}
            {results.map((r, i) => (
              <div key={r.key} style={{ display: "contents" }}>
                {(i === 0 || results[i - 1]!.group !== r.group) && <div className="group">{r.group}</div>}
                <div
                  id={`search-${i}`}
                  role="option"
                  aria-selected={i === active}
                  className={i === active ? "option active" : "option"}
                  onMouseMove={() => setActive(i)}
                  onClick={() => pick(r)}
                >
                  <Icon name={r.icon} badge={r.badge} size={14} />
                  <span className="text">{r.label}</span>
                  {r.hint && <span className="hint">{r.hint}</span>}
                </div>
              </div>
            ))}
          </div>,
          document.body,
        )}
    </span>
  );
}
