// Logs: the requests Studio sent to the server since the page opened, with
// how long each took and how it ended (lib/requests.ts); and, for an
// administrator, the server's own log of every session's requests
// (lib/serverlog.ts) and its metrics (screens/Metrics.tsx).
import { useEffect, useState } from "react";
import type { Client, DocumentRef } from "@urdr/client";
import { Icon } from "../components/Icon";
import { useContextMenu } from "../components/Menu";
import { clearRequests, KEEP, onRequests, requests, type RequestEntry } from "../lib/requests";
import { SERVER_KEEP, useServerLog, type ServerRow } from "../lib/serverlog";
import { Metrics } from "./Metrics";

export interface LogsProps {
  client: Client;
  /** Whether the user may read the server's log: administrators only. */
  canReadServer: boolean;
  onQuery(text: string, context: DocumentRef | null): void;
}

export const formatTime = (d: Date) => d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" });

const took = (ms?: number) => (ms === undefined ? "" : ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(ms < 10_000 ? 2 : 1)} s`);

/** "3 items", and how many documents an update query changed. */
function itemsText(e: RequestEntry | ServerRow): string {
  const items = `${e.items} ${e.items === 1 ? "item" : "items"}`;
  const changed = "changed" in e ? e.changed : undefined;
  return changed ? `${items} · ${changed} ${changed === 1 ? "document" : "documents"} changed` : items;
}

/** One entry as a line of text, for copying and downloading. */
export function entryText(e: RequestEntry | ServerRow): string {
  const result =
    e.outcome === "ok" ? (e.items !== undefined ? itemsText(e) : "ok") : e.outcome === "error" ? [e.code, e.error].filter(Boolean).join(" ") : e.outcome;
  const who = "user" in e ? [e.user, e.address] : [];
  return [e.at.toISOString(), ...who, e.action, e.detail, took(e.ms), result].filter(Boolean).join("\t");
}

export function Logs({ client, canReadServer, onQuery }: LogsProps) {
  const [own, setOwn] = useState(requests);
  const [source, setSource] = useState<"studio" | "server" | "metrics">("studio");
  const [errorsOnly, setErrorsOnly] = useState(false);
  const contextMenu = useContextMenu();
  useEffect(() => onRequests(setOwn), []);
  const onServer = source === "server" && canReadServer;
  const onMetrics = source === "metrics" && canReadServer;
  const server = useServerLog(client, onServer);

  const list: (RequestEntry | ServerRow)[] = onServer ? server.rows : own;
  const shown = errorsOnly ? list.filter((e) => e.outcome === "error") : list;
  const errors = list.filter((e) => e.outcome === "error").length;
  const keep = onServer ? SERVER_KEEP : KEEP;

  const download = () => {
    const text = [...list].reverse().map(entryText).join("\n") + "\n";
    const url = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
    const name = onServer ? "urdr-server-requests.log" : "urdr-studio-requests.log";
    Object.assign(document.createElement("a"), { href: url, download: name }).click();
    URL.revokeObjectURL(url);
  };

  return (
    <main className="browse">
      <section className="panel listing" aria-label="Logs">
        <div className="listing-head">
          <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <h1 className="section-title">Logs</h1>
            {onMetrics ? (
              <span className="meta">What the server has counted since it started</span>
            ) : (
              <span className="meta">
                {onServer ? "Every session's logins and requests, kept by the server" : "Requests Studio sent since this page opened"} · {list.length}{" "}
                {list.length === 1 ? "request" : "requests"}
                {errors > 0 && `, ${errors} failed`}
              </span>
            )}
          </div>
          <span className="actions">
            <span className="segmented" role="radiogroup" aria-label="Show" hidden={onMetrics}>
              <button type="button" role="radio" aria-checked={!errorsOnly} onClick={() => setErrorsOnly(false)}>
                All
              </button>
              <button type="button" role="radio" aria-checked={errorsOnly} onClick={() => setErrorsOnly(true)}>
                Failed
              </button>
            </span>
            <button type="button" className="btn" hidden={onMetrics} disabled={list.length === 0} onClick={download}>
              <Icon name="download" size={14} />
              Download
            </button>
            <button type="button" className="btn" hidden={onMetrics} disabled={list.length === 0} onClick={onServer ? server.clear : clearRequests}>
              Clear
            </button>
            {/* Last, so it keeps its place as the buttons before it come and go. */}
            {canReadServer && (
              <span className="segmented" role="radiogroup" aria-label="Log">
                <button type="button" role="radio" aria-checked={source === "studio"} onClick={() => setSource("studio")}>
                  Studio
                </button>
                <button type="button" role="radio" aria-checked={onServer} onClick={() => setSource("server")}>
                  Server
                </button>
                <button type="button" role="radio" aria-checked={onMetrics} onClick={() => setSource("metrics")}>
                  Metrics
                </button>
              </span>
            )}
          </span>
        </div>
        {onMetrics && (
          <div className="table-wrap">
            <Metrics client={client} />
          </div>
        )}
        <div className="table-wrap" hidden={onMetrics}>
          <table className="table logs">
            <thead>
              <tr>
                <th>Time</th>
                {onServer && <th>User</th>}
                <th>Request</th>
                <th>On</th>
                <th className="num">Took</th>
                <th>Result</th>
              </tr>
            </thead>
            <tbody>
              {shown.map((e) => (
                <tr
                  key={e.id}
                  className={e.query ? "clickable" : undefined}
                  title={e.query}
                  onDoubleClick={() => e.query && onQuery(e.query, e.context ?? null)}
                  onContextMenu={(ev) =>
                    contextMenu.open(ev, e.action, [
                      !!e.query && { label: "Open in a new query", onSelect: () => onQuery(e.query!, e.context ?? null) },
                      { label: "Copy", onSelect: () => void navigator.clipboard?.writeText(e.query ?? entryText(e)) },
                    ])
                  }
                >
                  <td className="time">{formatTime(e.at)}</td>
                  {"user" in e && (
                    <td className="user" title={e.address ? `From ${e.address}` : undefined}>
                      {e.user}
                    </td>
                  )}
                  <td>{e.action}</td>
                  <td className="detail mono">{e.detail}</td>
                  <td className="num">{took(e.ms)}</td>
                  <td className={`result ${e.outcome}`}>
                    <Outcome e={e} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {onServer && server.error && (
            <div className="placeholder" role="alert">
              {server.error}
            </div>
          )}
          {shown.length === 0 && !(onServer && server.error) && (
            <div className="placeholder">{errorsOnly ? "No request failed." : onServer ? "The server's requests appear here." : "Requests Studio sends appear here."}</div>
          )}
          {list.length === keep && <div className="placeholder">Only the last {keep} requests are kept.</div>}
        </div>
      </section>
      {contextMenu.menu}
    </main>
  );
}

/** How a request ended, in a few words. */
export function Outcome({ e }: { e: RequestEntry }) {
  if (e.outcome === "running") return <span>Running…</span>;
  if (e.outcome === "cancelled") return <span>Cancelled</span>;
  if (e.outcome === "disconnected") return <span>Connection closed</span>;
  if (e.outcome === "ok")
    return (
      <span>
        <span className="mark" aria-hidden="true">
          ✓
        </span>
        {e.items !== undefined ? itemsText(e) : "Done"}
      </span>
    );
  return (
    <span title={e.error}>
      <span className="mark" aria-hidden="true">
        ✕
      </span>
      {e.code ?? "Failed"}
      {e.error && <span className="why"> · {e.error}</span>}
    </span>
  );
}
