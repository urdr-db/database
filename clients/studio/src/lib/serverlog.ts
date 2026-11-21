// The server's own request log (decision `server-log`), read with
// `readServerLog` and shown on the Logs page beside Studio's own. Only a
// user with `manage-users` may read it. Reading it is not logged, by the
// server or by Studio, so the page can poll.
import { useEffect, useRef, useState } from "react";
import type { Client, ServerLogEntry } from "@urdr/client";
import { firstLine, type RequestEntry } from "./requests";

/** Entries the page keeps; older ones are dropped. */
export const SERVER_KEEP = 1000;

/** How often the page asks for new entries while it is open, in ms. */
export const POLL = 3000;

/** A server log entry as a row of the Logs table. */
export interface ServerRow extends RequestEntry {
  user: string;
  address: string;
}

/** `CreateDatabase` as "Create database". */
function words(request: string): string {
  const w = request.replace(/([a-z])([A-Z])/g, "$1 $2").toLowerCase();
  return w.charAt(0).toUpperCase() + w.slice(1);
}

/** What the request was, in Studio's words. */
export function requestAction(e: ServerLogEntry): string {
  const action = ownAction(e);
  return e.httpRoute ? `${action} (HTTP)` : action;
}

function ownAction(e: ServerLogEntry): string {
  if (e.request === "Login") return "Log in";
  if (e.request === "Unspecified" && e.httpRoute) return e.httpRoute;
  if (e.request === "Execute") return e.explain ? "Explain query" : "Run query";
  if (e.request === "RetrieveDocument") return "Read document";
  return words(e.request);
}

export function serverRow(e: ServerLogEntry): ServerRow {
  const at = [e.database, e.path].filter(Boolean).join("/");
  const detail =
    e.request === "Execute"
      ? firstLine(e.query)
      : e.request === "Login" && !e.httpRoute
        ? e.address && `from ${e.address}`
        : [at, e.detail].filter(Boolean).join(" · ");
  return {
    id: e.id,
    at: e.started,
    action: requestAction(e),
    detail,
    ...(e.request === "Execute"
      ? { query: e.query, context: e.database && e.path ? { database: e.database, path: e.path } : null }
      : {}),
    outcome: e.outcome,
    ms: e.ms,
    ...(e.request === "Execute" && e.outcome === "ok" && !e.explain ? { items: e.items } : {}),
    ...(e.code ? { code: e.code } : {}),
    ...(e.error ? { error: e.error } : {}),
    user: e.user,
    address: e.address,
  };
}

/** The server log, newest first, polled while `active`. */
export function useServerLog(client: Client, active: boolean) {
  const [rows, setRows] = useState<ServerRow[]>([]);
  const [error, setError] = useState<string>();
  const last = useRef(0);

  useEffect(() => {
    if (!active) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        let log = await client.readServerLog(last.current, SERVER_KEEP);
        let fresh = false;
        if (log.lastId < last.current) {
          // The server restarted: its ids start again from 1.
          log = await client.readServerLog(0, SERVER_KEEP);
          fresh = true;
        }
        if (stopped) return;
        last.current = log.lastId;
        const added = log.entries.map(serverRow).reverse();
        if (fresh || added.length) setRows((r) => [...added, ...(fresh ? [] : r)].slice(0, SERVER_KEEP));
        setError(undefined);
      } catch (e) {
        if (!stopped) setError(e instanceof Error ? e.message : String(e));
      }
      if (!stopped) timer = setTimeout(() => void poll(), POLL);
    };
    void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [client, active]);

  return { rows, error, clear: () => setRows([]) };
}
