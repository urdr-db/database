// Studio's own request log: every request Studio sends to the server, with
// how long it took and how it ended, kept in memory while the page is open.
// The Logs page lists it; Home shows the latest.
import { UrdrError, type Client, type DocumentRef, type QueryOptions, type QuerySummary, type Transaction } from "@urdr/client";

/** How a request ended; "disconnected" only in the server's log. */
export type Outcome = "running" | "ok" | "error" | "cancelled" | "disconnected";

export interface RequestEntry {
  id: number;
  at: Date;
  /** What Studio asked for, in words: "Run query", "Store document". */
  action: string;
  /** Its subject: a path, a name, or the query's first line. */
  detail: string;
  /** The whole query, for a query or a plan. */
  query?: string;
  context?: DocumentRef | null;
  outcome: Outcome;
  ms?: number;
  /** Items a query returned. */
  items?: number;
  /** Stored documents an update query changed. */
  changed?: number;
  /** The error code, such as `XPST0003`, and its message. */
  code?: string;
  error?: string;
}

/** Entries kept; older ones are dropped. */
export const KEEP = 500;

let entries: RequestEntry[] = [];
let next = 1;
const listeners = new Set<(e: RequestEntry[]) => void>();

const changed = () => {
  for (const f of listeners) f(entries);
};

/** Calls `f` with the log whenever it changes; returns the unsubscribe. */
export function onRequests(f: (e: RequestEntry[]) => void): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

/** The log, newest first. */
export const requests = () => entries;

export function clearRequests(): void {
  entries = [];
  changed();
}

/** Starts an entry; the returned function ends it. */
export function begin(e: Omit<RequestEntry, "id" | "at" | "outcome">): (end: Partial<RequestEntry>) => void {
  const entry: RequestEntry = { ...e, id: next++, at: new Date(), outcome: "running" };
  const started = performance.now();
  entries = [entry, ...entries].slice(0, KEEP);
  changed();
  return (end) => {
    entries = entries.map((x) => (x.id === entry.id ? { ...x, ms: performance.now() - started, ...end } : x));
    changed();
  };
}

/** How a failure ends an entry. */
export function failure(e: unknown, signal?: AbortSignal): Partial<RequestEntry> {
  if (signal?.aborted) return { outcome: "cancelled" };
  if (e instanceof UrdrError) return { outcome: "error", code: e.code, error: e.message.replace(`${e.code}: `, "") };
  return { outcome: "error", error: e instanceof Error ? e.message : String(e) };
}

/** A query's first line that says something, shortened. */
export function firstLine(q: string): string {
  const line = q
    .split("\n")
    .map((l) => l.trim())
    .find((l) => l && !/^xquery\s+version\b/.test(l) && !l.startsWith("(:")) ?? q.trim();
  return line.length > 90 ? `${line.slice(0, 89)}…` : line;
}

const path = (...parts: (string | undefined)[]) => parts.filter(Boolean).join("/");

/** Each client method Studio logs: its words, and its subject from the arguments. */
const DESCRIBE: Record<string, (...a: never[]) => [string, string]> = {
  listDatabases: () => ["List databases", ""],
  listCollection: (d: string, p?: string) => ["List collection", path(d, p)],
  createDatabase: (d: string) => ["Create database", d],
  dropDatabase: (d: string) => ["Drop database", d],
  compactDatabase: (d: string) => ["Compact database", d],
  backupDatabase: (d: string) => ["Back up database", d],
  createCollection: (d: string, p: string) => ["Create collection", path(d, p)],
  dropCollection: (d: string, p: string) => ["Drop collection", path(d, p)],
  storeDocument: (d: string, p: string) => ["Store document", path(d, p)],
  retrieveDocument: (d: string, p: string) => ["Read document", path(d, p)],
  retrieveDocumentText: (d: string, p: string) => ["Read document", path(d, p)],
  retrieveDocumentVersioned: (d: string, p: string) => ["Read document", path(d, p)],
  retrieveDocumentTextVersioned: (d: string, p: string) => ["Read document", path(d, p)],
  deleteDocument: (d: string, p: string) => ["Delete document", path(d, p)],
  listIndexes: (d: string, c?: string) => ["List indexes", path(d, c)],
  createFullTextIndex: (d: string, c: string, n: string) => ["Create full-text index", `${path(d, c)} · ${n}`],
  dropFullTextIndex: (d: string, c: string, n: string) => ["Drop full-text index", `${path(d, c)} · ${n}`],
  createRangeIndex: (d: string, c: string, n: string) => ["Create range index", `${path(d, c)} · ${n}`],
  dropRangeIndex: (d: string, c: string, n: string) => ["Drop range index", `${path(d, c)} · ${n}`],
  setValueIndex: (d: string, c: string, on: boolean) => [on ? "Turn on value index" : "Turn off value index", path(d, c)],
  deferValueIndex: (d: string, c: string) => ["Defer value index", path(d, c)],
  buildValueIndexes: (d: string, c: string) => ["Build value indexes", path(d, c)],
  listUsers: () => ["List users", ""],
  listRoles: () => ["List roles", ""],
  createUser: (n: string) => ["Create user", n],
  dropUser: (n: string) => ["Drop user", n],
  setPassword: (n: string) => ["Change password", n],
  createRole: (n: string) => ["Create role", n],
  dropRole: (n: string) => ["Drop role", n],
  addRole: (u: string, r: string) => ["Add role", `${r} to ${u}`],
  removeRole: (u: string, r: string) => ["Remove role", `${r} from ${u}`],
  grant: (h: { user?: string; role?: string }, g: { privilege: string; database?: string; collection?: string }) => [
    "Grant",
    `${g.privilege}${g.database ? ` on ${path(g.database, g.collection)}` : ""} to ${h.user ?? h.role ?? ""}`,
  ],
  revoke: (h: { user?: string; role?: string }, g: { privilege: string; database?: string; collection?: string }) => [
    "Revoke",
    `${g.privilege}${g.database ? ` on ${path(g.database, g.collection)}` : ""} from ${h.user ?? h.role ?? ""}`,
  ],
  showPrivileges: () => ["Show privileges", ""],
  // Never the token itself: it logs in as the user.
  createToken: () => ["Create login token", ""],
  revokeToken: () => ["Revoke login token", ""],
  listBackups: (d?: string) => ["List backups", d ?? ""],
  restoreDatabase: (d: string, id: string, n: string) => ["Restore backup", `${d} ${id} as ${n}`],
  deleteBackup: (d: string, id: string) => ["Delete backup", `${d} ${id}`],
  // A copy's pieces are not logged, as in the server's log: a big backup
  // would push everything else out.
  backupFiles: (d: string, id: string) => ["List backup files", `${d} ${id}`],
  startBackupUpload: (d: string) => ["Start backup upload", d],
  finishBackupUpload: (d: string) => ["Finish backup upload", d],
  cancelBackupUpload: (d: string) => ["Cancel backup upload", d],
};

const UNLOGGED = Symbol("unlogged");

/**
 * The client behind `logged`, whose requests are not written to the log.
 * Only for checks Studio makes in the background as the user types (the
 * live query check, like the document tabs' schema check): one per pause
 * in typing would push the user's own requests out of the log.
 */
export function unlogged(client: Client): Client {
  return ((client as unknown as Record<symbol, Client | undefined>)[UNLOGGED]) ?? client;
}

/** The client, with every request it sends written to the log. */
export function logged(client: Client): Client {
  return new Proxy(client, {
    get(target, prop, receiver) {
      if (prop === UNLOGGED) return target;
      const value = Reflect.get(target, prop, receiver) as unknown;
      if (typeof value !== "function" || typeof prop !== "string") return value;
      const fn = value as (...a: unknown[]) => unknown;
      if (prop === "stream") {
        return (query: string, options: QueryOptions = {}) => logStream(fn.call(target, query, options) as AsyncGenerator<unknown, QuerySummary>, query, options);
      }
      if (prop === "begin") {
        return async (database: string) => {
          const end = begin({ action: "Begin transaction", detail: database });
          try {
            const tx = (await fn.call(target, database)) as Transaction;
            end({ outcome: "ok" });
            return loggedTransaction(tx);
          } catch (e) {
            end(failure(e));
            throw e;
          }
        };
      }
      if (prop === "explain" || prop === "query" || prop === "queryJson") {
        return async (query: string, options: QueryOptions = {}) => {
          const end = begin({ action: prop === "explain" ? "Explain query" : "Run query", detail: firstLine(query), query, context: options.context ?? null });
          try {
            const r = await fn.call(target, query, options);
            end({ outcome: "ok" });
            return r;
          } catch (e) {
            end(failure(e, options.signal));
            throw e;
          }
        };
      }
      const describe = DESCRIBE[prop] as ((...a: unknown[]) => [string, string]) | undefined;
      if (!describe) return fn.bind(target);
      return async (...args: unknown[]) => {
        const [action, detail] = describe(...args);
        const end = begin({ action, detail });
        try {
          const r = await fn.apply(target, args);
          end({ outcome: "ok" });
          return r;
        } catch (e) {
          end(failure(e));
          throw e;
        }
      };
    },
  });
}

/** A transaction whose runs, commit and rollback are written to the log. */
function loggedTransaction(tx: Transaction): Transaction {
  const where = tx.database;
  return new Proxy(tx, {
    get(target, prop, receiver) {
      const value = Reflect.get(target, prop, receiver) as unknown;
      if (typeof value !== "function") return value;
      const fn = value as (...a: unknown[]) => unknown;
      if (prop === "stream") {
        return (query: string, options: QueryOptions = {}) =>
          logStream(fn.call(target, query, options) as AsyncGenerator<unknown, QuerySummary>, query, options, "Run query in transaction");
      }
      if (prop === "commit" || prop === "rollback") {
        return async () => {
          const end = begin({ action: prop === "commit" ? "Commit transaction" : "Roll back transaction", detail: where });
          try {
            await fn.call(target);
            end({ outcome: "ok" });
          } catch (e) {
            end(failure(e));
            throw e;
          }
        };
      }
      return fn.bind(target);
    },
  });
}

async function* logStream<T>(
  items: AsyncGenerator<T, QuerySummary>,
  query: string,
  options: QueryOptions,
  action = "Run query",
): AsyncGenerator<T, QuerySummary> {
  const end = begin({ action, detail: firstLine(query), query, context: options.context ?? null });
  let n = 0;
  let done = false;
  try {
    // Read by hand, not with for-await, to keep the summary it returns.
    let next = await items.next();
    for (; !next.done; next = await items.next()) {
      n++;
      yield next.value;
    }
    done = true;
    end({ outcome: "ok", items: n, ...(next.value.documentsChanged ? { changed: next.value.documentsChanged } : {}) });
    return next.value;
  } catch (e) {
    done = true;
    end({ ...failure(e, options.signal), items: n });
    throw e;
  } finally {
    // A loop that stops early ends the request without an error.
    if (!done) end({ outcome: options.signal?.aborted ? "cancelled" : "ok", items: n });
  }
}
