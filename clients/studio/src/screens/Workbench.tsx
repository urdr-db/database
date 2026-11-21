// The query workbench (work package ST-03): query tabs over one CodeMirror
// view, quiet pickers for context, output and timeout, streamed results with
// Load all and Cancel, the plan, and errors marked at their span. Each tab
// keeps its last results and its last plan until it is closed, and is named
// from its query until the user renames it (double-click the tab).
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type RefObject } from "react";
import { createPortal } from "react-dom";
import type { EditorState } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { UrdrError, type OutputMethod, type QueryOptions, type ResultItem, type SourceSpan } from "@urdr/client";
import { Icon } from "../components/Icon";
import { HeadButton, PanelHead } from "../components/PanelHead";
import { useContextMenu } from "../components/Menu";
import { PlanLegend, PlanTree } from "../components/PlanTree";
import { Select } from "../components/Select";
import { Splitter } from "../components/Splitter";
import { editorExtensions, newState, QueryEditor, showError, type EditorHandlers } from "../editor/QueryEditor";
import { highlighted, type CodeKind } from "../editor/highlight";
import { below, useDismiss } from "../lib/dismiss";
import { EDITOR, EXPLORER, explorerName, useStoredSize } from "../lib/layout";
import { clearHistory, finishRun, historyRuns, loadHistory, loadTabs, onHistory, pushHistory, removeHistory, saveTabs, type Run as PastRun, type StoredTab } from "../lib/storage";
import { tabName } from "../lib/tabname";

/** Items shown before the user asks for all of them. */
export const FIRST_ITEMS = 100;

const OUTPUTS: { value: OutputMethod | "auto"; label: string }[] = [
  { value: "auto", label: "Auto" },
  { value: "xml", label: "XML" },
  { value: "json", label: "JSON" },
  { value: "adaptive", label: "Adaptive" },
  { value: "text", label: "Text" },
  { value: "html", label: "HTML" },
  { value: "xhtml", label: "XHTML" },
];

const TIMEOUTS: { value: number; label: string }[] = [
  { value: 0, label: "None" },
  { value: 5_000, label: "5 s" },
  { value: 30_000, label: "30 s" },
  { value: 120_000, label: "2 min" },
  { value: 600_000, label: "10 min" },
];

interface Item {
  text: string;
  kind: CodeKind;
}

interface Message {
  kind: "error" | "info";
  text: string;
  code?: string;
  span?: SourceSpan;
}

type Status = "idle" | "running" | "done" | "failed" | "cancelled";

/** The last run of the query: its items. */
interface Run {
  status: Status;
  items: Item[];
  elapsedMs?: number;
  showAll: boolean;
}

/** The last explanation of the query: its plan. */
interface Explained {
  status: Status;
  plan?: string;
  elapsedMs?: number;
}

interface Tab extends Omit<StoredTab, "text"> {
  run: Run;
  explained: Explained;
  view: "results" | "plan" | "messages";
  messages: Message[];
}

const IDLE: Run = { status: "idle", items: [], showAll: false };
const UNEXPLAINED: Explained = { status: "idle" };

function itemKind(item: ResultItem, output: OutputMethod | "auto"): CodeKind {
  if (output === "json" || output === "text" || output === "adaptive") return "plain";
  return item.kind === "atomic" || item.kind === "map" || item.kind === "array" || item.kind === "function" ? "plain" : "xml";
}

function formatMs(ms: number): string {
  return ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(ms < 10_000 ? 2 : 1)} s`;
}

/** The first line of a query that says what it does: not the version
 * declaration, a comment or a blank line. */
function historyLabel(q: string): string {
  const lines = q.split("\n").map((l) => l.trim());
  return lines.find((l) => l && !/^xquery\s+version\b/.test(l) && !l.startsWith("(:")) ?? lines.find((l) => l) ?? q;
}

/** "8 items · 42 ms · 16:02": how the last run of a query in the history went. */
function runMeta(r: PastRun): string {
  const time = new Date(r.at).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  if (r.items === undefined || r.ms === undefined) return time;
  return `${r.items} ${r.items === 1 ? "item" : "items"} · ${formatMs(r.ms)} · ${time}`;
}

function spanText(s: SourceSpan): string {
  return `line ${s.startLine}, column ${s.startColumn}`;
}

/** A query to open in a new tab, such as "Query this collection" asks for;
 * without text, a context document for the current tab. */
export interface OpenRequest {
  text?: string;
  context: StoredTab["context"];
  /** Changes with every request. */
  n: number;
}

export interface WorkbenchProps {
  client: import("@urdr/client").Client;
  open?: OpenRequest;
  onStatus(text: string): void;
  onCursor(text: string): void;
  onDisconnected(): void;
}

export function Workbench({ client, open, onStatus, onCursor, onDisconnected }: WorkbenchProps) {
  const view = useRef<EditorView | null>(null);
  const handlers = useRef<EditorHandlers>({ onRun() {}, onExplain() {}, onChange() {}, onCursor() {} });
  const extensions = useMemo(() => editorExtensions(handlers), []);
  const states = useRef(new Map<number, EditorState>());
  const aborts = useRef(new Map<number, AbortController>());

  const [tabs, setTabs] = useState<Tab[]>(() =>
    loadTabs().map((t) => {
      states.current.set(t.id, newState(t.text, extensions));
      return { ...t, run: IDLE, explained: UNEXPLAINED, view: "results" as const, messages: [] };
    }),
  );
  const [activeId, setActiveId] = useState(tabs[0]!.id);
  const [history, setHistory] = useState(loadHistory);
  useEffect(() => onHistory(setHistory), []);
  // Each history change comes with a fresh list, so the runs are read again.
  const runs = useMemo(historyRuns, [history]);
  const [contextOpen, setContextOpen] = useState(false);
  const [renaming, setRenaming] = useState<number>();
  const [planAsText, setPlanAsText] = useState(false);
  const [explorerWidth, setExplorerWidth] = useStoredSize(explorerName("query"), EXPLORER, "explorer");
  const [editorHeight, setEditorHeight] = useStoredSize("editor", EDITOR);
  const contextMenu = useContextMenu();
  const contextButton = useRef<HTMLButtonElement>(null);
  const active = tabs.find((t) => t.id === activeId) ?? tabs[0]!;
  const [editorState, setEditorState] = useState(() => states.current.get(active.id)!);

  const patch = useCallback((id: number, f: (t: Tab) => Partial<Tab>) => {
    setTabs((all) => all.map((t) => (t.id === id ? { ...t, ...f(t) } : t)));
  }, []);

  // Keep the tabs in the browser, a moment after the last change.
  const persist = useRef<number | undefined>(undefined);
  const save = useCallback((list: Tab[]) => {
    window.clearTimeout(persist.current);
    persist.current = window.setTimeout(() => {
      saveTabs(
        list.map(({ id, title, named, context, output, timeoutMs }) => ({
          id,
          title,
          named,
          context,
          output,
          timeoutMs,
          text: states.current.get(id)?.doc.toString() ?? "",
        })),
      );
    }, 300);
  }, []);
  useEffect(() => save(tabs), [tabs, save]);

  const switchTo = (id: number) => {
    if (view.current) states.current.set(activeId, view.current.state);
    setActiveId(id);
    setEditorState(states.current.get(id)!);
    setContextOpen(false);
  };

  const addTab = (text = "", context?: StoredTab["context"]) => {
    if (view.current) states.current.set(activeId, view.current.state);
    const id = Math.max(0, ...tabs.map((t) => t.id)) + 1;
    states.current.set(id, newState(text, extensions));
    const used = new Set(tabs.map((t) => t.title));
    let n = tabs.length + 1;
    while (used.has(`Query ${n}`)) n++;
    setTabs((all) => [
      ...all,
      {
        id,
        title: `Query ${n}`,
        context: context === undefined ? active.context : context,
        output: active.output,
        timeoutMs: active.timeoutMs,
        run: IDLE,
        explained: UNEXPLAINED,
        view: "results",
        messages: [],
      },
    ]);
    setActiveId(id);
    setEditorState(states.current.get(id)!);
  };

  const opened = useRef(0);
  useEffect(() => {
    if (open && open.n !== opened.current) {
      opened.current = open.n;
      if (open.text === undefined) patch(active.id, () => ({ context: open.context }));
      else addTab(open.text, open.context);
    }
    // addTab reads the current tabs; only a new request should run this.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const closeTab = (id: number) => {
    aborts.current.get(id)?.abort();
    if (tabs.length === 1) {
      // The last tab is emptied, not closed.
      states.current.set(id, newState("", extensions));
      patch(id, () => ({ run: IDLE, explained: UNEXPLAINED, messages: [] }));
      setEditorState(states.current.get(id)!);
      return;
    }
    const i = tabs.findIndex((t) => t.id === id);
    const rest = tabs.filter((t) => t.id !== id);
    states.current.delete(id);
    setTabs(rest);
    if (id === activeId) {
      const next = rest[Math.min(i, rest.length - 1)]!;
      setActiveId(next.id);
      setEditorState(states.current.get(next.id)!);
    }
  };

  const closeOthers = (id: number) => {
    if (view.current) states.current.set(activeId, view.current.state);
    for (const t of tabs) {
      if (t.id === id) continue;
      aborts.current.get(t.id)?.abort();
      states.current.delete(t.id);
    }
    setTabs((all) => all.filter((t) => t.id === id));
    setActiveId(id);
    setEditorState(states.current.get(id)!);
  };

  const tabText = (id: number) => (id === activeId && view.current ? view.current.state : states.current.get(id))?.doc.toString() ?? "";

  const execute = async (mode: "run" | "explain") => {
    const tab = active;
    const id = tab.id;
    const text = (view.current?.state ?? states.current.get(id)!).doc.toString();
    if (!text.trim()) return;
    aborts.current.get(id)?.abort();
    const abort = new AbortController();
    aborts.current.set(id, abort);
    const options: QueryOptions = { signal: abort.signal };
    if (tab.context) options.context = tab.context;
    if (tab.output !== "auto") options.output = tab.output;
    if (tab.timeoutMs > 0) options.timeoutMs = tab.timeoutMs;
    setHistory(pushHistory(text));
    const title = tab.named ? tab.title : tabName(text) || tab.title;
    if (mode === "explain") patch(id, () => ({ title, explained: { status: "running" }, view: "plan" }));
    else patch(id, () => ({ title, run: { ...IDLE, status: "running" }, view: "results" }));
    onStatus(mode === "explain" ? "Explaining…" : "Running…");
    const started = performance.now();
    try {
      if (mode === "explain") {
        const plan = await client.explain(text, options);
        const elapsedMs = performance.now() - started;
        patch(id, () => ({ explained: { status: "done", plan, elapsedMs } }));
        onStatus(`Plan in ${formatMs(elapsedMs)}`);
      } else {
        // Items arrive in bursts; the list is redrawn once per frame.
        const buffer: Item[] = [];
        let frame = 0;
        let count = 0;
        const flush = () => {
          frame = 0;
          const add = buffer.splice(0);
          patch(id, (t) => ({ run: { ...t.run, items: t.run.items.concat(add) } }));
        };
        for await (const item of client.stream(text, options)) {
          buffer.push({ text: item.text(), kind: itemKind(item, tab.output) });
          count++;
          if (!frame) frame = requestAnimationFrame(flush);
        }
        if (frame) cancelAnimationFrame(frame);
        flush();
        const elapsedMs = performance.now() - started;
        patch(id, (t) => ({ run: { ...t.run, status: "done", elapsedMs } }));
        finishRun(text, count, elapsedMs);
        onStatus(`Done in ${formatMs(elapsedMs)}`);
      }
    } catch (e) {
      const elapsedMs = performance.now() - started;
      if (abort.signal.aborted) {
        patch(id, (t) => ({
          ...(mode === "explain" ? { explained: { status: "cancelled", elapsedMs } } : { run: { ...t.run, status: "cancelled", elapsedMs } }),
          messages: [{ kind: "info", text: `Cancelled after ${formatMs(elapsedMs)}.` }, ...t.messages],
        }));
        onStatus("Cancelled");
        return;
      }
      const err = e instanceof Error ? e : new Error(String(e));
      const m: Message =
        err instanceof UrdrError
          ? { kind: "error", code: err.code, text: err.message.replace(`${err.code}: `, ""), span: err.span }
          : { kind: "error", text: err.message };
      patch(id, (t) => ({
        ...(mode === "explain" ? { explained: { status: "failed", elapsedMs } } : { run: { ...t.run, status: "failed", elapsedMs } }),
        view: "messages",
        messages: [m, ...t.messages],
      }));
      onStatus(m.code ? `Failed: ${m.code}` : "Failed");
      if (m.span && view.current && !m.span.moduleUri) showError(view.current, m.span, m.text);
      if (err.name === "ConnectionClosedError" || (err instanceof UrdrError && err.fatal)) onDisconnected();
    } finally {
      if (aborts.current.get(id) === abort) aborts.current.delete(id);
    }
  };

  const cancel = () => aborts.current.get(active.id)?.abort();

  handlers.current = {
    onRun: () => void execute("run"),
    onExplain: () => void execute("explain"),
    onChange: () => save(tabs),
    onCursor: (line, column) => onCursor(`Ln ${line}, Col ${column}`),
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && aborts.current.has(active.id)) cancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const run = active.run;
  const explained = active.explained;
  const running = run.status === "running" || explained.status === "running";
  const shown = run.showAll ? run.items : run.items.slice(0, FIRST_ITEMS);
  // Several JSON items are one JSON array, as the HTTP API answers them, so
  // a copied or downloaded result is valid JSON.
  const resultText = () => {
    const texts = run.items.map((i) => i.text);
    return active.output === "json" && texts.length > 1 ? `[\n${texts.join(",\n")}\n]` : texts.join("\n");
  };

  const rename = (id: number, value: string) => {
    setRenaming(undefined);
    const name = value.trim();
    if (name) patch(id, () => ({ title: name, named: true }));
    else patch(id, (t) => ({ title: tabName(states.current.get(id)?.doc.toString() ?? "") || t.title, named: false }));
  };
  const download = () => {
    const ext = active.output === "json" ? "json" : active.output === "text" ? "txt" : active.output.startsWith("x") || active.output === "auto" ? "xml" : active.output;
    const url = URL.createObjectURL(new Blob([resultText()], { type: "text/plain" }));
    const a = Object.assign(document.createElement("a"), { href: url, download: `${active.title}.${ext}` });
    a.click();
    URL.revokeObjectURL(url);
  };

  return (
    <>
      <aside className="panel explorer" aria-label="History" style={{ flexBasis: explorerWidth }}>
        <PanelHead label="History">{history.length > 0 && <HeadButton label="Clear" onClick={() => setHistory(clearHistory())} />}</PanelHead>
        {history.length === 0 && <div className="empty">Queries you run appear here.</div>}
        <div style={{ display: "flex", flexDirection: "column", gap: 1 }}>
          {history.map((q, i) => (
            <button
              key={i}
              type="button"
              className="row history"
              title={q}
              onClick={() => addTab(q)}
              onContextMenu={(e) =>
                contextMenu.open(e, historyLabel(q), [
                  { label: "Open in a new query", onSelect: () => addTab(q) },
                  { label: "Copy query", onSelect: () => void navigator.clipboard?.writeText(q) },
                  "-",
                  { label: "Remove from history", onSelect: () => setHistory(removeHistory(q)) },
                ])
              }
            >
              <span className="name mono">{historyLabel(q)}</span>
              {runs[q] && <span className="meta">{runMeta(runs[q])}</span>}
            </button>
          ))}
        </div>
      </aside>
      <Splitter axis="x" label="Resize the history" value={explorerWidth} size={EXPLORER} onChange={setExplorerWidth} />
      <main className="workbench">
        <section className="panel editor-panel" aria-label="Editor" style={{ "--editor-height": `${editorHeight}px` } as CSSProperties}>
          <div className="tabstrip">
            <div className="tabs" role="tablist" aria-label="Queries">
              {tabs.map((t) => (
                <div
                  key={t.id}
                  role="tab"
                  tabIndex={t.id === activeId ? 0 : -1}
                  aria-selected={t.id === activeId}
                  className="tab"
                  onClick={() => switchTo(t.id)}
                  onKeyDown={(e) => e.key === "Enter" && switchTo(t.id)}
                  onAuxClick={(e) => e.button === 1 && closeTab(t.id)}
                  onContextMenu={(e) =>
                    contextMenu.open(e, t.title, [
                      { label: "Rename", onSelect: () => setRenaming(t.id) },
                      { label: "Duplicate", onSelect: () => addTab(tabText(t.id), t.context) },
                      { label: "Copy query", onSelect: () => void navigator.clipboard?.writeText(tabText(t.id)) },
                      "-",
                      { label: "Close", hint: "Middle-click", onSelect: () => closeTab(t.id) },
                      tabs.length > 1 && { label: "Close other tabs", onSelect: () => closeOthers(t.id) },
                    ])
                  }
                >
                  <span className="flare left" />
                  <Icon name="file" size={14} />
                  {renaming === t.id ? (
                    <input
                      className="title rename"
                      aria-label="Tab name"
                      defaultValue={t.title}
                      autoFocus
                      onFocus={(e) => e.target.select()}
                      onClick={(e) => e.stopPropagation()}
                      onBlur={(e) => rename(t.id, e.target.value)}
                      onKeyDown={(e) => {
                        e.stopPropagation();
                        if (e.key === "Enter") rename(t.id, e.currentTarget.value);
                        if (e.key === "Escape") setRenaming(undefined);
                      }}
                    />
                  ) : (
                    <span className="title" title="Double-click to rename" onDoubleClick={() => setRenaming(t.id)}>
                      {t.title}
                    </span>
                  )}
                  {(t.run.status === "running" || t.explained.status === "running") && <span className="dirty" title="Running" />}
                  <span
                    role="button"
                    tabIndex={-1}
                    className="close"
                    aria-label={`Close ${t.title}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      closeTab(t.id);
                    }}
                  >
                    <Icon name="x" size={12} />
                  </span>
                  <span className="flare right" />
                </div>
              ))}
            </div>
            <button type="button" className="btn ghost add icon" aria-label="New query tab" onClick={() => addTab()}>
              <Icon name="plus" size={14} />
            </button>
          </div>
          <div className="pickers">
            <span style={{ position: "relative" }}>
              <button ref={contextButton} type="button" className="quiet" aria-expanded={contextOpen} onClick={() => setContextOpen((o) => !o)}>
                Context <span className="value">{active.context ? `${active.context.database} / ${active.context.path}` : "none"}</span>
                <Icon name="chevd" size={12} />
              </button>
              {contextOpen && (
                <ContextForm
                  trigger={contextButton}
                  value={active.context}
                  onDone={(context) => {
                    if (context !== undefined) patch(active.id, () => ({ context }));
                    setContextOpen(false);
                  }}
                />
              )}
            </span>
            <Select variant="quiet" label="Output" prefix="Output" value={active.output} options={OUTPUTS} onChange={(output) => patch(active.id, () => ({ output }))} />
            <Select
              variant="quiet"
              label="Timeout"
              prefix="Timeout"
              value={active.timeoutMs}
              options={TIMEOUTS.some((t) => t.value === active.timeoutMs) ? TIMEOUTS : [...TIMEOUTS, { value: active.timeoutMs, label: formatMs(active.timeoutMs) }]}
              onChange={(timeoutMs) => patch(active.id, () => ({ timeoutMs }))}
            />
            <span className="tools">
              <button type="button" className="btn" title="Explain (Shift+Ctrl+Enter)" disabled={running} onClick={() => void execute("explain")}>
                Explain
              </button>
              {running ? (
                <button type="button" className="btn" onClick={cancel}>
                  <Icon name="stop" size={14} />
                  Cancel <span className="kbd">Esc</span>
                </button>
              ) : (
                <button type="button" className="btn primary" onClick={() => void execute("run")}>
                  <Icon name="play" size={14} />
                  Run <span className="kbd">{navigator.platform.startsWith("Mac") ? "⌘↵" : "Ctrl ↵"}</span>
                </button>
              )}
            </span>
          </div>
          <QueryEditor state={editorState} onView={(v) => (view.current = v)} />
        </section>
        <Splitter axis="y" label="Resize the editor" value={editorHeight} size={EDITOR} onChange={setEditorHeight} />
        <section className="panel results" aria-label="Results">
          <div className="results-head">
            <div role="tablist" aria-label="Output" style={{ display: "flex", gap: 20 }}>
              {(["results", "plan", "messages"] as const).map((v) => (
                <button key={v} type="button" role="tab" className="ptab" aria-selected={active.view === v} onClick={() => patch(active.id, () => ({ view: v }))}>
                  {v === "results" ? "Results" : v === "plan" ? "Plan" : "Messages"}
                  {v === "results" && run.items.length > 0 && <span className="count">{run.items.length}</span>}
                  {v === "messages" && active.messages.some((m) => m.kind === "error") && <span className="count">{active.messages.length}</span>}
                </button>
              ))}
            </div>
            {active.view === "messages" && active.messages.length > 0 && (
              <span className="info">
                <button type="button" className="btn ghost" onClick={() => patch(active.id, () => ({ messages: [] }))}>
                  Clear
                </button>
              </span>
            )}
            {active.view === "plan" && explained.status === "done" && explained.plan !== undefined && (
              <span className="info">
                {explained.elapsedMs !== undefined && <span>Planned in {formatMs(explained.elapsedMs)}</span>}
                <button type="button" className="btn ghost" aria-pressed={planAsText} onClick={() => setPlanAsText((t) => !t)}>
                  {planAsText ? "Show as tree" : "Show as text"}
                </button>
              </span>
            )}
            {active.view === "results" && run.items.length > 0 && (
              <span className="info">
                <span>
                  {shown.length < run.items.length ? `Showing ${shown.length} of ${run.items.length}` : `${run.items.length} ${run.items.length === 1 ? "item" : "items"}`}
                  {running && " so far"}
                </span>
                {shown.length < run.items.length && (
                  <button type="button" className="btn ghost" onClick={() => patch(active.id, (t) => ({ run: { ...t.run, showAll: true } }))}>
                    Load all
                  </button>
                )}
                <button type="button" className="btn ghost icon" aria-label="Copy results" title="Copy" onClick={() => void navigator.clipboard?.writeText(resultText())}>
                  <Icon name="copy" />
                </button>
                <button type="button" className="btn ghost icon" aria-label="Download results" title="Download" onClick={download}>
                  <Icon name="download" />
                </button>
              </span>
            )}
          </div>
          <div className="results-body" role="tabpanel" aria-label={active.view}>
            {active.view === "results" &&
              (run.items.length === 0 ? (
                <div className="placeholder">
                  {run.status === "running" ? "Running…" : run.status === "done" ? "The query returned an empty sequence." : run.status === "failed" ? "The query failed; see Messages." : "Run a query to see its results."}
                </div>
              ) : (
                <ol style={{ listStyle: "none", margin: 0, padding: 0 }}>
                  {shown.map((item, i) => (
                    <li key={i} className="result">
                      <span className="n">{i + 1}</span>
                      <pre>{highlighted(item.text, item.kind)}</pre>
                    </li>
                  ))}
                </ol>
              ))}
            {active.view === "plan" &&
              (explained.status === "running" ? (
                <div className="placeholder">Explaining…</div>
              ) : explained.plan !== undefined ? (
                planAsText ? (
                  <pre className="plan">{explained.plan}</pre>
                ) : (
                  <PlanTree key={explained.plan} text={explained.plan} />
                )
              ) : (
                <div className="placeholder">{explained.status === "failed" ? "The plan failed; see Messages." : "Explain a query to see the plan it would run with."}</div>
              ))}
            {active.view === "messages" &&
              (active.messages.length === 0 ? (
                <div className="placeholder">No messages.</div>
              ) : (
                active.messages.map((m, i) => (
                  <div key={i} className="message" role={i === 0 && m.kind === "error" ? "alert" : undefined}>
                    {m.code && <span className="code-name">{m.code}</span>}
                    <pre>{m.text}</pre>
                    {m.span &&
                      (m.span.moduleUri ? (
                        <span className="where">
                          in {m.span.moduleUri}, {spanText(m.span)}
                        </span>
                      ) : (
                        <button type="button" className="where" onClick={() => view.current && showError(view.current, m.span!, m.text)}>
                          {spanText(m.span)}
                        </button>
                      ))}
                  </div>
                ))
              ))}
          </div>
          {active.view === "plan" && explained.status === "done" && explained.plan !== undefined && !planAsText && <PlanLegend />}
        </section>
      </main>
      {contextMenu.menu}
    </>
  );
}

/** The context popover's width. */
const POPOVER_WIDTH = 300;

function ContextForm({
  trigger,
  value,
  onDone,
}: {
  trigger: RefObject<HTMLButtonElement | null>;
  value: StoredTab["context"];
  onDone: (v: StoredTab["context"] | undefined) => void;
}) {
  const [database, setDatabase] = useState(value?.database ?? "");
  const [path, setPath] = useState(value?.path ?? "");
  const form = useRef<HTMLFormElement>(null);
  // A press outside or Escape closes it unchanged.
  useDismiss([form, trigger], () => onDone(undefined));
  // Under its button, on the page's body so that its glass blurs.
  const [at] = useState(() => (trigger.current ? below(trigger.current, 6, POPOVER_WIDTH) : undefined));
  return createPortal(
    <form
      ref={form}
      className="popover"
      aria-label="Context document"
      style={at && { left: at.left, top: at.top, width: at.width }}
      onSubmit={(e) => {
        e.preventDefault();
        onDone(database.trim() && path.trim() ? { database: database.trim(), path: path.trim().replace(/^\//, "") } : null);
      }}
    >
      <span style={{ color: "var(--muted)" }}>Run queries against a stored document, so that // searches it.</span>
      <label className="field">
        <span>Database</span>
        <input className="input small" value={database} onChange={(e) => setDatabase(e.target.value)} autoFocus spellCheck={false} />
      </label>
      <label className="field">
        <span>Document path</span>
        <input className="input small mono" value={path} onChange={(e) => setPath(e.target.value)} placeholder="collection/document.xml" spellCheck={false} />
      </label>
      <div className="buttons">
        <button type="button" className="btn ghost" onClick={() => onDone(null)}>
          Clear
        </button>
        <button type="submit" className="btn primary">
          Apply
        </button>
      </div>
    </form>,
    document.body,
  );
}
