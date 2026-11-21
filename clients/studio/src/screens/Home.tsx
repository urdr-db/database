// Home: where Studio opens after login and where its logo leads. It greets
// the user, says which server they are on, and offers the next step: the
// databases they can read, their recent queries, and a hint on querying a
// whole collection.
import { useEffect, useState } from "react";
import type { Client } from "@urdr/client";
import { Icon } from "../components/Icon";
import { PAGES } from "../guides/content";
import { clearHistory, loadHistory, onHistory } from "../lib/storage";

export interface HomeProps {
  client: Client;
  user: string;
  address: string;
  canCreateDatabase: boolean;
  onQuery(text: string): void;
  onBrowse(database?: string): void;
  onNewQuery(): void;
  /** Opens the guides, at a page if one is given. */
  onGuide(file?: string): void;
}

/** Recent queries shown on Home; the workbench lists all of them. */
const RECENT = 5;

/** Guide pages Home suggests, where they exist. */
const SUGGESTED = ["getting-started.md", "first-database.md", "studio.md", "full-text.md"];

function greeting(hour: number): string {
  if (hour < 5) return "Good evening";
  if (hour < 12) return "Good morning";
  if (hour < 18) return "Good afternoon";
  return "Good evening";
}

/** A query that returns every document of a database. */
export const databaseQuery = (database: string) => `collection("${database}")\n`;

export function Home({ client, user, address, canCreateDatabase, onQuery, onBrowse, onNewQuery, onGuide }: HomeProps) {
  const [databases, setDatabases] = useState<string[]>();
  const [error, setError] = useState<string>();
  const [history, setHistory] = useState(loadHistory);
  useEffect(() => onHistory(setHistory), []);

  useEffect(() => {
    client.listDatabases().then(
      (d) => setDatabases(d),
      (e: unknown) => setError(e instanceof Error ? e.message : String(e)),
    );
  }, [client]);

  const version = client.welcome?.serverVersion;
  const example = databases?.[0] ? `collection("${databases[0]}")//*` : `collection("library/books")//book`;

  return (
    <main className="home panel">
      <div className="home-head">
        <div className="hello">
          <h1>
            {greeting(new Date().getHours())}, {user}
          </h1>
          <span className="sub">
            Urdr{version ? ` ${version}` : ""} at <span className="mono">{address}</span>
            {databases && ` · ${databases.length} ${databases.length === 1 ? "database" : "databases"} you can read`}
          </span>
        </div>
        <span className="actions">
          <button type="button" className="btn primary" onClick={onNewQuery}>
            <Icon name="plus" size={14} />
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
              <div key={d} className="home-row">
                <Icon name="db" size={16} />
                <span className="name">{d}</span>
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
            <span className="sub">One document is <span className="mono">doc("database/path/file.xml")</span>. In Browse, a document's Query button opens it as the context.</span>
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
