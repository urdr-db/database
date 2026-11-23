// Home: where Studio opens after login and where its logo leads. It greets
// the user, says which server they are on, and offers the next step: the
// databases they can read, their recent queries, and a hint on querying a
// whole collection.
import { Fragment, useEffect, useMemo, useState } from "react";
import type { Client } from "@urdr/client";
import { Icon } from "../components/Icon";
import { useContextMenu } from "../components/Menu";
import { PAGES } from "../guides/content";
import { onRequests, requests } from "../lib/requests";
import { ago, clearHistory, historyRuns, loadHistory, onHistory } from "../lib/storage";

export interface HomeProps {
  client: Client;
  user: string;
  address: string;
  /** The roles the user signed in with. */
  roles: string[];
  canCreateDatabase: boolean;
  onQuery(text: string): void;
  onBrowse(database?: string): void;
  onNewQuery(): void;
  onLogs(): void;
  /** Opens the guides, at a page if one is given. */
  onGuide(file?: string): void;
}

/** Recent queries shown on Home; the workbench lists all of them. */
const RECENT = 5;
/** Requests shown under Activity; Logs lists all of them. */
const ACTIVITY = 4;

/** Guide pages Home suggests, where they exist. */
const SUGGESTED = ["getting-started.md", "first-database.md", "studio.md", "full-text.md"];

function greeting(hour: number): string {
  if (hour < 5) return "Good evening";
  if (hour < 12) return "Good morning";
  if (hour < 18) return "Good afternoon";
  return "Good evening";
}

/** "4 collections" or "empty": what is at a database's top, where only
 * collections are (a document is always in a collection). */
const contents = (collections: number) => (collections ? `${collections} ${collections === 1 ? "collection" : "collections"}` : "empty");

/** A query that returns every document of a database. */
export const databaseQuery = (database: string) => `collection("${database}")\n`;

export function Home({ client, user, address, roles, canCreateDatabase, onQuery, onBrowse, onNewQuery, onGuide, onLogs }: HomeProps) {
  const [log, setLog] = useState(requests);
  useEffect(() => onRequests(setLog), []);
  // Reading Home's own lists is not activity worth showing.
  const activity = log.filter((e) => e.outcome !== "running" && !e.action.startsWith("List") && e.action !== "Show privileges").slice(0, ACTIVITY);
  const [databases, setDatabases] = useState<string[]>();
  const menu = useContextMenu();
  const [error, setError] = useState<string>();
  const [history, setHistory] = useState(loadHistory);
  useEffect(() => onHistory(setHistory), []);
  const runs = useMemo(historyRuns, [history]);
  // What is at the top of each database, said in a few words.
  const [info, setInfo] = useState<Map<string, string>>(new Map());

  useEffect(() => {
    let stop = false;
    client.listDatabases().then(
      (d) => {
        if (stop) return;
        setDatabases(d);
        for (const database of d.slice(0, 50)) {
          client.listCollection(database, "").then(
            (l) => !stop && setInfo((m) => new Map(m).set(database, contents(l.collections.length))),
            () => {},
          );
        }
      },
      (e: unknown) => !stop && setError(e instanceof Error ? e.message : String(e)),
    );
    return () => {
      stop = true;
    };
  }, [client]);

  const version = client.welcome?.serverVersion;
  const example = databases?.[0] ? `collection("${databases[0]}")//*` : `collection("library/books")//book`;

  return (
    <main className="home panel">
      {menu.menu}
      <div className="home-head">
        <div className="hello">
          <h1>
            {greeting(new Date().getHours())}, {user}
          </h1>
          <span className="sub">
            Urdr{version ? ` ${version}` : ""} at <span className="mono">{address}</span>
            {databases && ` · ${databases.length} ${databases.length === 1 ? "database" : "databases"} you can read`}
            {roles.length > 0 && (
              <>
                {" · signed in with the "}
                {roles.map((role, i) => (
                  <Fragment key={role}>
                    {i > 0 && (i === roles.length - 1 ? " and " : ", ")}
                    <b>{role}</b>
                  </Fragment>
                ))}
                {roles.length === 1 ? " role" : " roles"}
              </>
            )}
          </span>
        </div>
        <span className="actions">
          <button type="button" className="btn primary" onClick={onNewQuery}>
            <Icon name="query" badge="plus" size={14} />
            New query
          </button>
          <button type="button" className="btn" onClick={() => onBrowse()}>
            Browse data
          </button>
          <button type="button" className="btn" onClick={() => onGuide()}>
            Read the guides
          </button>
        </span>
      </div>
      <div className="home-grid">
        <div className="home-col">
          <section className="card" aria-label="Databases">
            <div className="card-head">
              <span className="label">Databases</span>
              {canCreateDatabase && (
                <button type="button" className="btn ghost link" onClick={() => onBrowse()}>
                  New database
                </button>
              )}
            </div>
            {error && <div className="notice error">{error}</div>}
            {databases?.length === 0 && <div className="empty">No databases yet.</div>}
            {databases?.map((d) => (
              <div
                key={d}
                className="home-row"
                onContextMenu={(e) =>
                  menu.open(e, d, [
                    { label: "Show in Browse", onSelect: () => onBrowse(d) },
                    { label: "Query this database", onSelect: () => onQuery(databaseQuery(d)) },
                    "-",
                    { label: "Copy name", onSelect: () => void navigator.clipboard?.writeText(d) },
                    { label: <>Copy as <span className="mono">collection()</span></>, onSelect: () => void navigator.clipboard?.writeText(databaseQuery(d).trim()) },
                  ])
                }
              >
                <Icon name="db" size={16} />
                <span className="name">{d}</span>
                {info.get(d) && <span className="info">{info.get(d)}</span>}
                <span className="actions">
                  <button type="button" className="btn small" aria-label={`Browse ${d}`} onClick={() => onBrowse(d)}>
                    Browse
                  </button>
                  <button type="button" className="btn small" aria-label={`Query ${d}`} onClick={() => onQuery(databaseQuery(d))}>
                    Query
                  </button>
                </span>
              </div>
            ))}
          </section>
          <section className="card" aria-label="Recent queries">
            <div className="card-head">
              <span className="label">Recent queries</span>
              {history.length > 0 && (
                <button type="button" className="btn ghost link" onClick={() => clearHistory()}>
                  Clear history
                </button>
              )}
            </div>
            {history.length === 0 && <div className="empty">Queries you run appear here.</div>}
            {history.slice(0, RECENT).map((q, i) => (
              <button key={i} type="button" className="home-row query" title={q} onClick={() => onQuery(q)}>
                <span className="mono">{q.replace(/\s+/g, " ").trim()}</span>
                {runs[q] && <span className="when">{ago(runs[q].at)}</span>}
              </button>
            ))}
          </section>
        </div>
        <div className="home-col narrow">
          <section className="card" aria-label="Try this">
            <span className="label">Try this</span>
            <span>Query a whole collection, sub-collections included:</span>
            <button type="button" className="code-chip mono" title="Open in a new query" onClick={() => onQuery(`${example}\n`)}>
              {example}
            </button>
            <span className="sub">
              Or right-click a document in Browse to query it, use it as the context, or bind it to <span className="mono">$doc</span>.
            </span>
          </section>
          <section className="card" aria-label="Activity">
            <div className="card-head">
              <span className="label">Activity</span>
              <button type="button" className="btn ghost link" onClick={onLogs}>
                Open logs
              </button>
            </div>
            {activity.length === 0 && <div className="empty">What Studio asks the server appears here.</div>}
            {activity.map((e) => (
              <div key={e.id} className={`activity-row ${e.outcome}`}>
                <span className="mark" aria-hidden="true">
                  {e.outcome === "ok" ? "✓" : e.outcome === "error" ? "✕" : "–"}
                </span>
                <span className="text" title={e.error ?? e.query ?? e.detail}>
                  {e.outcome === "error" && e.code ? `${e.code} · ` : ""}
                  {e.action}
                  {e.items !== undefined ? ` · ${e.items} ${e.items === 1 ? "item" : "items"}` : e.detail ? ` · ${e.detail}` : ""}
                </span>
                <span className="when">{e.at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })}</span>
              </div>
            ))}
          </section>
          <section className="card" aria-label="Guides">
            <div className="card-head">
              <span className="label">Guides</span>
            </div>
            {SUGGESTED.flatMap((f) => {
              const p = PAGES.get(f);
              return p
                ? [
                    <button key={f} type="button" className="home-row guide" onClick={() => onGuide(f)}>
                      <span className="name">{p.title}</span>
                      <Icon name="chev" size={14} />
                    </button>,
                  ]
                : [];
            })}
          </section>
        </div>
      </div>
    </main>
  );
}
