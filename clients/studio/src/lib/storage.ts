// Query tabs and history, kept in the browser between visits.
import type { DocumentRef, OutputMethod } from "@urdr/client";

export interface StoredTab {
  id: number;
  title: string;
  /** The user named the tab; otherwise it is named from its query. */
  named?: boolean;
  text: string;
  context: DocumentRef | null;
  output: OutputMethod | "auto";
  timeoutMs: number;
}

const TABS = "urdr-studio.tabs";
const HISTORY = "urdr-studio.history";
const HISTORY_SIZE = 50;

const FIRST_QUERY = `xquery version "3.1";
(: Ctrl+Enter runs the query; Shift+Ctrl+Enter shows its plan. :)
for $n in 1 to 5
return <square n="{$n}">{ $n * $n }</square>
`;

function read<T>(key: string): T | undefined {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : undefined;
  } catch {
    return undefined;
  }
}

export function loadTabs(): StoredTab[] {
  const tabs = read<StoredTab[]>(TABS);
  if (Array.isArray(tabs) && tabs.length > 0) return tabs;
  return [{ id: 1, title: "Query 1", text: FIRST_QUERY, context: null, output: "auto", timeoutMs: 30_000 }];
}

export function saveTabs(tabs: StoredTab[]): void {
  localStorage.setItem(TABS, JSON.stringify(tabs));
}

export function loadHistory(): string[] {
  const h = read<string[]>(HISTORY);
  return Array.isArray(h) ? h : [];
}

const listeners = new Set<(history: string[]) => void>();

/** Calls `f` with the new history whenever it changes; returns the unsubscribe. */
export function onHistory(f: (history: string[]) => void): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

function changed(h: string[]): string[] {
  for (const f of listeners) f(h);
  return h;
}

/** Forgets every query in the history. */
export function clearHistory(): string[] {
  localStorage.removeItem(HISTORY);
  return changed([]);
}

/** Adds a query to the front of the history and returns the new history. */
export function pushHistory(query: string): string[] {
  const h = [query, ...loadHistory().filter((q) => q !== query)].slice(0, HISTORY_SIZE);
  localStorage.setItem(HISTORY, JSON.stringify(h));
  return changed(h);
}

/** Forgets one query in the history and returns the new history. */
export function removeHistory(query: string): string[] {
  const h = loadHistory().filter((q) => q !== query);
  localStorage.setItem(HISTORY, JSON.stringify(h));
  return changed(h);
}
