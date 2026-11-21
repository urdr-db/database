// Logs: the requests Studio sent to the server since the page opened, with
// how long each took and how it ended (lib/requests.ts).
import { useEffect, useState } from "react";
import type { DocumentRef } from "@urdr/client";
import { Icon } from "../components/Icon";
import { useContextMenu } from "../components/Menu";
import { clearRequests, KEEP, onRequests, requests, type RequestEntry } from "../lib/requests";

export interface LogsProps {
  onQuery(text: string, context: DocumentRef | null): void;
}

export const formatTime = (d: Date) => d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" });

const took = (ms?: number) => (ms === undefined ? "" : ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(ms < 10_000 ? 2 : 1)} s`);

/** One entry as a line of text, for copying and downloading. */
export function entryText(e: RequestEntry): string {
  const result =
    e.outcome === "ok" ? (e.items !== undefined ? `${e.items} ${e.items === 1 ? "item" : "items"}` : "ok") : e.outcome === "error" ? [e.code, e.error].filter(Boolean).join(" ") : e.outcome;
  return [e.at.toISOString(), e.action, e.detail, took(e.ms), result].filter(Boolean).join("\t");
}

export function Logs({ onQuery }: LogsProps) {
  const [list, setList] = useState(requests);
  const [errorsOnly, setErrorsOnly] = useState(false);
  const contextMenu = useContextMenu();
  useEffect(() => onRequests(setList), []);

  const shown = errorsOnly ? list.filter((e) => e.outcome === "error") : list;
  const errors = list.filter((e) => e.outcome === "error").length;

  const download = () => {
    const text = [...list].reverse().map(entryText).join("\n") + "\n";
    const url = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
    Object.assign(document.createElement("a"), { href: url, download: "urdr-studio-requests.log" }).click();
    URL.revokeObjectURL(url);
  };

  return (
    <main className="browse">
      <section className="panel listing" aria-label="Logs">
        <div className="listing-head">
          <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <h1 className="section-title">Logs</h1>
            <span className="meta">
              Requests Studio sent since this page opened · {list.length} {list.length === 1 ? "request" : "requests"}
              {errors > 0 && `, ${errors} failed`}
            </span>
          </div>
          <span className="actions">
            <span className="segmented" role="radiogroup" aria-label="Show">
              <button type="button" role="radio" aria-checked={!errorsOnly} onClick={() => setErrorsOnly(false)}>
                All
              </button>
              <button type="button" role="radio" aria-checked={errorsOnly} onClick={() => setErrorsOnly(true)}>
                Failed
              </button>
            </span>
            <button type="button" className="btn" disabled={list.length === 0} onClick={download}>
              <Icon name="download" size={14} />
              Download
            </button>
            <button type="button" className="btn" disabled={list.length === 0} onClick={clearRequests}>
              Clear
            </button>
          </span>
        </div>
        <div className="table-wrap">
          <table className="table logs">
            <thead>
              <tr>
                <th>Time</th>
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
          {shown.length === 0 && <div className="placeholder">{errorsOnly ? "No request failed." : "Requests Studio sends appear here."}</div>}
          {list.length === KEEP && <div className="placeholder">Only the last {KEEP} requests are kept.</div>}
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
  if (e.outcome === "ok")
    return (
      <span>
        <span className="mark" aria-hidden="true">
          ✓
        </span>
        {e.items !== undefined ? `${e.items} ${e.items === 1 ? "item" : "items"}` : "Done"}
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
