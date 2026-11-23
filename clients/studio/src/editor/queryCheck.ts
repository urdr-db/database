// Live checks of query tabs: the query's syntax and static errors, marked
// in the editor a moment after the user stops typing (decision
// `live-query-check`), and Studio's own hints for mistakes that are not
// errors but rarely mean what they say.
//
// Who reads the query is a `QueryChecker`. Today that is the server: Studio
// asks it to explain the query, which parses and plans it without running
// it, so the errors are exactly the ones Run would give (`serverChecker`).
// The interface is the seam for a checker that runs in the browser, such as
// the server's own parser compiled to WebAssembly in a worker: register one
// with `setLocalChecker` and it is used first, also where no server is
// logged in (the offline app). Nothing else in Studio changes.
//
// Speed on slow machines: a check starts only after a pause in typing, and
// the pause grows with how long checks take; a newer edit cancels the
// check in flight, on the server too; and texts above `CHECK_LIMIT` are
// left to Run.
import { linter, type Diagnostic } from "@codemirror/lint";
import type { EditorState, Extension } from "@codemirror/state";
import { UrdrError, type SourceSpan } from "@urdr/client";

/** One finding of a check, at a span of the query (lines and columns from 1). */
export interface QueryProblem {
  span?: SourceSpan;
  /** An offset range, for findings made in the browser. */
  range?: { from: number; to: number };
  severity: "error" | "warning";
  /** The W3C or Urdr error code, such as `XPST0003`. */
  code?: string;
  message: string;
}

export interface CheckRequest {
  text: string;
  language: "xquery" | "xpath";
  signal: AbortSignal;
}

/** Something that reads a query and reports its problems. */
export interface QueryChecker {
  /** "server", or the name of a local checker, for the tooltip. */
  readonly name: string;
  /** The query's problems; none when it compiles. Rejects only when the
   * check itself could not be done (no connection, cancelled). */
  check(request: CheckRequest): Promise<QueryProblem[]>;
}

/** What `serverChecker` needs of the client: Explain, unlogged. */
export interface Explainer {
  explain(query: string, options: { language?: "xquery" | "xpath"; signal?: AbortSignal }): Promise<string>;
}

/** Checks a query by asking the server to explain it. */
export function serverChecker(client: Explainer): QueryChecker {
  return {
    name: "server",
    async check({ text, language, signal }) {
      try {
        await client.explain(text, language === "xpath" ? { language, signal } : { signal });
        return [];
      } catch (e) {
        if (signal.aborted) throw e;
        // Explain runs nothing, so an error at a place in the text is a
        // compile error. Anything else (a lost connection, a refused
        // permission) says nothing about the text.
        if (e instanceof UrdrError && e.span) {
          return [{ span: e.span, severity: "error", code: e.code.replace(/^err:/, ""), message: e.message.replace(`${e.code}: `, "") }];
        }
        throw e;
      }
    },
  };
}

let local: QueryChecker | undefined;

/** Registers a checker that runs in the browser; it is then used before the
 * server's, and without a login. `undefined` removes it. */
export function setLocalChecker(checker: QueryChecker | undefined): void {
  local = checker;
}

/** The checker to use: the local one if there is one, else the server's. */
export function currentChecker(server: QueryChecker | undefined): QueryChecker | undefined {
  return local ?? server;
}

/** Texts longer than this are not checked as the user types. */
export const CHECK_LIMIT = 200_000;
/** The shortest pause in typing before a check, in milliseconds. */
export const MIN_DELAY = 500;
/** The longest. */
export const MAX_DELAY = 2_000;

/**
 * The pause before the next check: three times the recent check time,
 * between `MIN_DELAY` and `MAX_DELAY`, so that a slow server or a slow
 * machine is asked less often while a fast one feels instant.
 */
export function nextDelay(recentMs: number): number {
  return Math.round(Math.min(MAX_DELAY, Math.max(MIN_DELAY, recentMs * 3)));
}

// ---------- hints found in the browser ----------

/** The end of the argument list that starts at `open` (just after `(`), and
 * where each argument starts; skips strings, comments, brackets and
 * element constructors' braces. */
function splitArguments(text: string, open: number): { starts: number[]; end: number } | undefined {
  const starts = [open];
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    const c = text[i]!;
    if (c === '"' || c === "'") {
      const close = text.indexOf(c, i + 1);
      if (close < 0) return undefined;
      i = close;
    } else if (c === "(" && text[i + 1] === ":") {
      const close = text.indexOf(":)", i + 2);
      if (close < 0) return undefined;
      i = close + 1;
    } else if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") {
      if (depth === 0) return c === ")" ? { starts, end: i } : undefined;
      depth--;
    } else if (c === "," && depth === 0) starts.push(i + 1);
  }
  return undefined;
}

/** Where `$name` is bound by `let` or `declare variable` to what starts with `<`. */
function boundToElement(text: string, name: string): boolean {
  const esc = name.replace(/[.\\-]/g, "\\$&");
  return new RegExp(`(?:\\blet|\\bdeclare\\s+variable)\\s+\\$${esc}(?:\\s+as\\s+[^:]+?)?\\s*:=\\s*<[A-Za-z_]`).test(text);
}

const FT_SEARCH = /\b(?:ft):search\s*\(/g;

/**
 * Studio's hints: mistakes the server accepts but that rarely mean what
 * they say. Today one: an element given to `ft:search` as its query, as
 * eXist's `<query>` syntax does. Urdr's query is a string, so the element
 * is turned into its text and its structure is ignored.
 */
export function queryHints(text: string): QueryProblem[] {
  const out: QueryProblem[] = [];
  for (const m of text.matchAll(FT_SEARCH)) {
    const args = splitArguments(text, m.index + m[0].length);
    if (!args || args.starts.length < 2) continue;
    const start = args.starts[1]!;
    const stop = args.starts[2] !== undefined ? args.starts[2] - 1 : args.end;
    const arg = text.slice(start, stop);
    const lead = arg.length - arg.trimStart().length;
    const trimmed = arg.trim();
    const variable = /^\$([\w.-]+(?::[\w.-]+)?)$/.exec(trimmed);
    if (/^<[A-Za-z_]/.test(trimmed) || (variable && boundToElement(text, variable[1]!))) {
      out.push({
        range: { from: start + lead, to: start + lead + trimmed.length },
        severity: "warning",
        message:
          "ft:search takes its query as a string, such as \"vod*\" for words starting with vod, or '\"exact phrase\"'. " +
          "An element here is turned into its text, so <wildcard>, <near> and the like are ignored. See Guides › Full-text search.",
      });
    }
  }
  return out;
}

/** Plain words added to a server message for common slips. */
export function explain(problem: QueryProblem): string | undefined {
  const m = problem.message;
  if (problem.code === "XPST0003" && /expected ':=', found '='/.test(m)) return "A let or declare variable binds with := ; a single = compares two values.";
  if (problem.code === "XPST0008") return "Bind the variable with let, for or declare variable before it is used, or check its spelling.";
  if (problem.code === "XPST0017") return "The function does not exist with this many arguments. Type its name to see the ones Urdr has.";
  return undefined;
}

// ---------- the editor extension ----------

/** Character offsets of a server span (lines and columns count from 1). */
export function spanRange(state: EditorState, span: SourceSpan): { from: number; to: number } {
  const doc = state.doc;
  const at = (line: number, column: number) => {
    const l = doc.line(Math.min(Math.max(line, 1), doc.lines));
    return Math.min(l.from + Math.max(column, 1) - 1, l.to);
  };
  let from = at(span.startLine, span.startColumn);
  let to = at(span.endLine || span.startLine, span.endColumn || span.startColumn);
  // An empty span is drawn over one character; at the very end of the
  // text (a query cut short) over the last one, so that it shows.
  if (to <= from) {
    if (from < doc.length) to = from + 1;
    else [from, to] = [Math.max(0, doc.length - 1), doc.length];
  }
  return { from, to };
}

export function toDiagnostic(state: EditorState, p: QueryProblem): Diagnostic {
  const { from, to } = p.range ?? (p.span ? spanRange(state, p.span) : { from: 0, to: Math.min(1, state.doc.length) });
  const plain = explain(p);
  return {
    from: Math.min(from, state.doc.length),
    to: Math.min(to, state.doc.length),
    severity: p.severity,
    source: p.code,
    message: plain ? `${p.message}. ${plain}` : p.message,
  };
}

export interface LiveCheckHandlers {
  /** The checker to use now, or none (no server and no local checker). */
  checker(): QueryChecker | undefined;
  /** The language of the tab being edited. */
  language(): "xquery" | "xpath";
  /** Told how long each check took, for Logs-free measuring in tests. */
  onChecked?(ms: number, problems: number): void;
}

/** Marks the query's problems a moment after each edit. */
export function liveCheck(handlers: { current: LiveCheckHandlers }): Extension {
  let inFlight: AbortController | undefined;
  // Recent check times, smoothed, for the pause before the next one.
  let recent = 0;
  let delay = MIN_DELAY;
  return linter(
    async (view) => {
      const state = view.state;
      // CodeMirror waits `MIN_DELAY`; a slow check waits longer still.
      if (delay > MIN_DELAY) {
        await new Promise((r) => setTimeout(r, delay - MIN_DELAY));
        if (view.state.doc !== state.doc) return [];
      }
      const text = state.doc.toString();
      inFlight?.abort();
      if (!text.trim() || text.length > CHECK_LIMIT) return [];
      const hints = queryHints(text);
      const checker = handlers.current.checker();
      if (!checker) return hints.map((p) => toDiagnostic(state, p));
      const abort = new AbortController();
      inFlight = abort;
      const started = performance.now();
      let found: QueryProblem[];
      try {
        found = await checker.check({ text, language: handlers.current.language(), signal: abort.signal });
      } catch {
        // Cancelled by a newer edit, or the check could not be done: the
        // marks of an older check would be wrong, so show only the hints.
        if (abort.signal.aborted) return [];
        found = [];
      } finally {
        if (inFlight === abort) inFlight = undefined;
      }
      const ms = performance.now() - started;
      recent = recent ? recent * 0.7 + ms * 0.3 : ms;
      delay = nextDelay(recent);
      handlers.current.onChecked?.(ms, found.length + hints.length);
      // An edit since the check started has its own check coming.
      if (view.state.doc !== state.doc) return [];
      return [...found, ...hints].map((p) => toDiagnostic(state, p));
    },
    { delay: MIN_DELAY },
  );
}
