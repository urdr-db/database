// Query tabs and history, kept in the browser between visits.
import type { DocumentRef, OutputMethod } from "@urdr/client";
import type { FileRef } from "./projects";

export interface StoredTab {
  id: number;
  title: string;
  /** The user named the tab; otherwise it is named from its query. */
  named?: boolean;
  text: string;
  context: DocumentRef | null;
  output: OutputMethod | "auto";
  timeoutMs: number;
  /** The most threads a run of the tab asks the server for (protocol
   * 1.16, decision `query-cores`); unset for the server's own number. */
  cores?: number;
  /** Set on a document tab, which edits a stored XML document instead of
   * a query. Its `text` is kept only while it has unsaved changes. */
  document?: StoredDocument;
  /** Set on a stylesheet tab, which runs its XSLT text with Transform; its
   * `context` is the source document. With `document` too, the stylesheet
   * is stored there; without, it is kept here like a query. */
  stylesheet?: boolean;
  /** A query tab's external variables, one `name [as TYPE] = value` per
   * line (see `parseVariables`). */
  variables?: string;
  /** A stylesheet tab's parameters, one `name = value` per line. */
  parameters?: string;
  /** A stylesheet tab's initial template, such as `main`. */
  initialTemplate?: string;
  /** A stylesheet tab's initial mode, such as `index`; not with an
   * initial template. */
  initialMode?: string;
  /** A stylesheet tab whose source is the text of another open tab, by
   * its id, sent as it is now, saved or not; instead of `context`. */
  sourceTab?: number;
  /** Whether a stylesheet tab checks `xsl:assert` when it runs; off by
   * default, as the XSLT specification asks. */
  assertions?: boolean;
  /** Set on a tab that edits a file of a project (decision
   * `studio-projects`): its text is kept in the project, not here, and
   * the file's extension says how the tab runs it. */
  file?: FileRef;
  /** A tab that is neither a file nor a stored document whose language,
   * XQuery, XPath or XSLT, was chosen: by the status line's picker or by
   * the tab bar's +. Until then the tab follows its text (a stylesheet is
   * XSLT, anything else XQuery). */
  kindPicked?: boolean;
  /** A tab that is neither a file nor a stored document whose text is
   * XPath, so it runs as XPath rather than XQuery. */
  xpath?: boolean;
}

export interface StoredDocument extends DocumentRef {
  /** The stored document's version when Studio last read or saved it;
   * a save is checked against it (decision `conditional-store`). Empty
   * from a server that keeps no versions. */
  version?: string;
  /** The tab's text differs from the stored document. */
  dirty?: boolean;
  /** A stored XQuery or XPath file, kept as a binary resource (decision
   * `binary-store`): the tab runs it like a query, and Save stores it
   * back byte for byte. */
  binary?: boolean;
}

/** Unsaved document text longer than this is not kept in the browser;
 * the tab opens the stored document again on the next visit. */
export const KEEP_UNSAVED = 1_000_000;

const TABS = "urdr-studio.tabs";
const HISTORY = "urdr-studio.history";
const HISTORY_SIZE = 50;
const GROUPS = "urdr-studio.guide-groups";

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

/** Where a project's tabs are kept; no project is the scratch space. */
function tabsKey(project?: string): string {
  return project ? `${TABS}.${project}` : TABS;
}

/** The tabs of `project`, or of the scratch space without one: each
 * project keeps its own tabs (ST-D23). */
export function loadTabs(project?: string): StoredTab[] {
  const tabs = read<StoredTab[]>(tabsKey(project));
  if (Array.isArray(tabs) && tabs.length > 0) return tabs;
  return [{ id: 1, title: "Query 1", text: project ? "" : FIRST_QUERY, context: null, output: "auto", timeoutMs: 30_000 }];
}

export function saveTabs(tabs: StoredTab[], project?: string): void {
  localStorage.setItem(tabsKey(project), JSON.stringify(tabs));
}

/** Forgets a deleted project's tabs. */
export function forgetTabs(project: string): void {
  localStorage.removeItem(tabsKey(project));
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

/** When a query in the history last ran, and how that run ended. */
export interface Run {
  /** Milliseconds since the epoch. */
  at: number;
  items?: number;
  ms?: number;
}

const RUNS = "urdr-studio.history-runs";

function loadRuns(): Record<string, Run> {
  const r = read<Record<string, Run>>(RUNS);
  return r && typeof r === "object" ? r : {};
}

/** The last run of each query in the history, by its text. */
export function historyRuns(): Record<string, Run> {
  return loadRuns();
}

function saveRuns(history: string[], runs: Record<string, Run>): void {
  // Only queries still in the history keep their run.
  const kept: Record<string, Run> = {};
  for (const q of history) if (runs[q]) kept[q] = runs[q];
  try {
    localStorage.setItem(RUNS, JSON.stringify(kept));
  } catch {
    // A full or blocked storage only loses the times.
  }
}

/** Forgets every query in the history. */
export function clearHistory(): string[] {
  localStorage.removeItem(HISTORY);
  localStorage.removeItem(RUNS);
  return changed([]);
}

/** Adds a query to the front of the history, noting when it ran, and
 * returns the new history. */
export function pushHistory(query: string): string[] {
  const h = [query, ...loadHistory().filter((q) => q !== query)].slice(0, HISTORY_SIZE);
  localStorage.setItem(HISTORY, JSON.stringify(h));
  saveRuns(h, { ...loadRuns(), [query]: { at: Date.now() } });
  return changed(h);
}

/** Notes how the last run of a query in the history ended. */
export function finishRun(query: string, items: number, ms: number): void {
  const runs = loadRuns();
  const run = runs[query];
  if (!run) return;
  const h = loadHistory();
  saveRuns(h, { ...runs, [query]: { ...run, items, ms } });
  changed(h);
}

/** Forgets one query in the history and returns the new history. */
export function removeHistory(query: string): string[] {
  const h = loadHistory().filter((q) => q !== query);
  localStorage.setItem(HISTORY, JSON.stringify(h));
  saveRuns(h, loadRuns());
  return changed(h);
}

/** How long ago `at` was, in words: "just now", "12 min ago", "yesterday". */
export function ago(at: number, now = Date.now()): string {
  const min = Math.floor((now - at) / 60_000);
  if (min < 1) return "just now";
  if (min < 60) return `${min} min ago`;
  const hours = Math.floor(min / 60);
  if (hours < 24) return `${hours} h ago`;
  const day = (t: number) => new Date(t).setHours(0, 0, 0, 0);
  if (day(now) - day(at) <= 86_400_000) return "yesterday";
  return new Date(at).toLocaleDateString(undefined, { day: "numeric", month: "short" });
}

/** The guide's groups the user opened. Every other group is folded. */
export function loadOpenGroups(): Set<string> {
  const g = read<string[]>(GROUPS);
  return new Set(Array.isArray(g) ? g.filter((x) => typeof x === "string") : []);
}

export function saveOpenGroups(open: Set<string>): void {
  try {
    localStorage.setItem(GROUPS, JSON.stringify([...open]));
  } catch {
    // A full or blocked storage only means the groups fold again next time.
  }
}
