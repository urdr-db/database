// Home: where Studio opens and where its logo leads (decision
// `studio-home`). One page that grows with what Studio has: it always
// offers the last query, the open project, recent queries and the guides,
// which the browser keeps; with no server it lists the projects and the
// saved servers; logged in, it adds a Server band and the databases, and
// for an administrator the server's numbers, sizes, backups and log.
// Everything comes from requests Studio already makes; the server's
// numbers are read when Home opens and with Refresh, never polled.
//
// In Edit (decision `studio-modes`) the server's administration stays
// away: no Server band, no activity, no sizes or backups on the database
// tiles and no New database tile. The latest projects show in both modes,
// up to two rows: above the databases in Edit, below them in Manage.
import { Fragment, useCallback, useEffect, useMemo, useState, type CSSProperties } from "react";
import type { BackupInfo, Client, ServerLogEntry, ServerMetrics } from "@urdr/client";
import { Icon } from "../components/Icon";
import { useContextMenu } from "../components/Menu";
import { ProjectMark } from "../components/Projects";
import { PAGES } from "../guides/content";
import type { Mode } from "../lib/mode";
import type { Permissions } from "../lib/perms";
import { countFiles, type Project } from "../lib/projects";
import { onRequests, requests } from "../lib/requests";
import { requestAction } from "../lib/serverlog";
import { loadServers, type SavedServer } from "../lib/servers";
import { ago, clearHistory, historyRuns, loadHistory, onHistory } from "../lib/storage";
import { bytes, duration, uptime } from "./Metrics";
import { percentile } from "../lib/metrics";

/** The server Studio is logged in to. */
export interface HomeServer {
  client: Client;
  user: string;
  address: string;
  perms: Permissions;
}

export interface HomeProps {
  /** Undefined in the offline app before a login. */
  server?: HomeServer;
  projects?: Project[];
  /** The project open in Query. */
  openProject?: Project;
  onQuery(text: string): void;
  onBrowse(database?: string): void;
  onNewQuery(): void;
  onLogs(): void;
  /** Opens the guides, at a page if one is given. */
  onGuide(file?: string): void;
  onOpenProject(id: string): void;
  /** The Projects page, with its New project dialog if `create`. */
  onProjects(create?: boolean): void;
  /** The login screen, with a saved server picked if one is given. */
  onLogIn(server?: SavedServer): void;
  /** Edit or Manage; Manage when not given. */
  mode?: Mode;
}

/** Recent queries shown on Home; the workbench lists all of them. */
const RECENT = 5;
/** Requests shown under Activity; Logs lists all of them. */
const ACTIVITY = 4;
/** Projects shown: two rows of six with the New tile (the page's CSS
 * shows fewer on a narrower page). */
const PROJECTS = 11;
/** Saved servers shown without a server. */
const SERVERS = 3;

/** Guide pages Home suggests, where they exist. */
const SUGGESTED = ["getting-started.md", "first-database.md", "studio.md", "full-text.md"];
const SUGGESTED_OFFLINE = ["getting-started.md", "studio.md", "xslt.md"];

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

const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

/** Requests that only read what Home and Logs show; not activity. */
const quiet = (request: string) => request.startsWith("List") || request === "ShowPrivileges" || request === "ReadMetrics" || request === "ReadServerLog";

/** One figure of the Server band. */
interface Figure {
  label: string;
  value: string;
  note?: string;
  /** Marked in copper: something to glance at. */
  glance?: boolean;
}

/** The administrator's figures, from the server's metrics. */
function serverFigures(m: ServerMetrics): Figure[] {
  const open = m.connections.reduce((n, c) => n + c.open, 0);
  const total = m.connections.reduce((n, c) => n + c.total, 0);
  const count = m.requests.reduce((n, r) => n + r.count, 0) + m.http.count;
  const failed = m.requests.reduce((n, r) => n + r.error, 0);
  const all = { count, totalMs: 0, buckets: m.requests.reduce<number[]>((b, r) => r.buckets.map((v, i) => v + (b[i] ?? 0)), []) };
  const median = percentile(all, m.bucketBoundsMs, 0.5);
  const disk = m.databases.reduce((n, d) => n + d.bytes, 0);
  const started = new Date(m.read.getTime() - m.uptimeMs);
  return [
    { label: "Up", value: uptime(m.uptimeMs), note: `since ${started.toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })}` },
    { label: "Connections", value: `${open} open`, note: `${total.toLocaleString()} since start` },
    { label: "Requests", value: count.toLocaleString(), note: median === undefined ? "since start" : `${duration(median)} median or less` },
    { label: "Failed", value: failed.toLocaleString(), note: count ? `${((failed / count) * 100).toFixed(2)} % of requests` : "none yet", glance: failed > 0 },
    { label: "Disk", value: bytes(disk), note: plural(m.databases.length, "database") },
  ];
}

export function Home({ server, projects, openProject, onQuery, onBrowse, onNewQuery, onGuide, onLogs, onOpenProject, onProjects, onLogIn, mode = "manage" }: HomeProps) {
  const client = server?.client;
  const admin = !!server && server.perms.known && server.perms.isAdmin();
  const manage = mode === "manage";
  const menu = useContextMenu();
  const [history, setHistory] = useState(loadHistory);
  useEffect(() => onHistory(setHistory), []);
  const runs = useMemo(historyRuns, [history]);
  const [files, setFiles] = useState<Map<string, number>>();
  useEffect(() => {
    countFiles().then(setFiles, () => {});
  }, [projects]);

  // Studio's own requests, since the page opened.
  const [log, setLog] = useState(requests);
  useEffect(() => onRequests(setLog), []);

  // The databases, and what is at the top of each.
  const [databases, setDatabases] = useState<string[]>();
  const [error, setError] = useState<string>();
  const [info, setInfo] = useState<Map<string, string>>(new Map());
  useEffect(() => {
    if (!client) return;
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

  // The administrator's view of the server: read on open and with Refresh.
  const [metrics, setMetrics] = useState<ServerMetrics>();
  const [serverLog, setServerLog] = useState<ServerLogEntry[]>();
  const [backups, setBackups] = useState<BackupInfo[]>();
  const [reading, setReading] = useState(false);
  const readServer = useCallback(() => {
    if (!client || !manage) return;
    setReading(true);
    const jobs: Promise<unknown>[] = [client.listBackups().then(setBackups, () => setBackups(undefined))];
    if (admin) {
      jobs.push(client.readMetrics().then(setMetrics, () => setMetrics(undefined)));
      jobs.push(client.readServerLog(0, 50).then((l) => setServerLog(l.entries.filter((e) => !quiet(e.request)).reverse().slice(0, ACTIVITY)), () => setServerLog(undefined)));
    }
    void Promise.allSettled(jobs).then(() => setReading(false));
  }, [client, admin, manage]);
  useEffect(readServer, [readServer]);

  const sizes = useMemo(() => new Map(metrics?.databases.map((d) => [d.database, d.bytes])), [metrics]);
  /** The newest backup of each database. */
  const lastBackup = useMemo(() => {
    const m = new Map<string, Date>();
    for (const b of backups ?? []) if (!m.has(b.database) || m.get(b.database)! < b.created) m.set(b.database, b.created);
    return m;
  }, [backups]);

  const version = client?.welcome?.serverVersion;
  const example = databases?.[0] ? `collection("${databases[0]}")//*` : `collection("library/books")//book`;
  const last = history[0];
  const lastRun = last ? runs[last] : undefined;
  const roles = server?.perms.roles ?? [];

  const figures: Figure[] | undefined = !server
    ? undefined
    : metrics
      ? serverFigures(metrics)
      : [
          { label: "Version", value: version ? `Urdr ${version}` : "Urdr", note: server.address },
          {
            label: "Databases",
            value: databases ? databases.length.toLocaleString() : "…",
            note: databases && server.perms.known ? `you can read · ${databases.filter((d) => server.perms.canWrite(d, "")).length} you can write` : "you can read",
          },
          { label: roles.length === 1 ? "Your role" : "Your roles", value: roles.length ? roles.join(", ") : "none", note: "details in My account" },
          (() => {
            const done = log.filter((e) => e.outcome !== "running");
            const failed = done.filter((e) => e.outcome === "error").length;
            return { label: "This session", value: plural(done.length, "request"), note: failed ? `${failed} failed` : "none failed", glance: failed > 0 };
          })(),
        ];

  const activity = admin && serverLog
    ? serverLog.map((e) => ({ id: e.id, outcome: e.outcome, code: e.code, text: requestAction(e) + (e.database ? ` · ${[e.database, e.path].filter(Boolean).join("/")}` : ""), user: e.user, at: e.started, title: e.error || e.query || undefined }))
    : log
        .filter((e) => e.outcome !== "running" && !e.action.startsWith("List") && e.action !== "Show privileges")
        .slice(0, ACTIVITY)
        .map((e) => ({
          id: e.id,
          outcome: e.outcome,
          code: e.code,
          text: e.action + (e.items !== undefined ? ` · ${plural(e.items, "item")}` : e.detail ? ` · ${e.detail}` : ""),
          user: undefined as string | undefined,
          at: e.at,
          title: e.error ?? e.query ?? e.detail,
        }));

  const recentProjects = [...(projects ?? [])].sort((a, b) => b.updated - a.updated).slice(0, PROJECTS);
  const servers = loadServers()
    .sort((a, b) => (b.lastUsed ?? 0) - (a.lastUsed ?? 0))
    .slice(0, SERVERS);
  const guides = (server ? SUGGESTED : SUGGESTED_OFFLINE).filter((f) => PAGES.has(f)).slice(0, 3);

  const projectTiles = (
      <section className="home-tiles-section" aria-label="Projects">
        <div className="card-head">
          <span className="label">Latest projects</span>
          <button type="button" className="btn ghost link" onClick={() => onProjects()}>
            All projects
          </button>
        </div>
        <div className="home-tiles two-rows with-new">
          {recentProjects.map((p) => (
            <div key={p.id} className="card db-tile">
              <div className="tile-top">
                <ProjectMark project={p} size={18} />
                <span className="tile-text">
                  <span className="name">{p.name}</span>
                  <span className="info">
                    {files?.has(p.id) ? `${plural(files.get(p.id)!, "file")} · ` : ""}changed {ago(p.updated)}
                  </span>
                </span>
              </div>
              <span className="actions">
                <button type="button" className="btn small" aria-label={`Open ${p.name}`} onClick={() => onOpenProject(p.id)}>
                  Open
                </button>
              </span>
            </div>
          ))}
          <button type="button" className="new-tile" onClick={() => onProjects(true)}>
            <Icon name="project" badge="plus" size={18} />
            New project
          </button>
        </div>
      </section>
  );

  return (
    <main className="home panel">
      {menu.menu}
      <div className="home-inner">
        <div className="home-head">
          <div className="hello">
            <h1>
              {greeting(new Date().getHours())}
              {server ? `, ${server.user}` : ""}
            </h1>
            <span className="sub">
              {server ? (
                <>
                  Connected to Urdr{version ? ` ${version}` : ""} at <span className="mono">{server.address}</span>
                  {manage && roles.length > 0 && (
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
                </>
              ) : (
                "Working without a server. Projects and queries are kept in this browser; running a query waits until you log in."
              )}
            </span>
          </div>
          <span className="actions">
            <button type="button" className="btn primary" onClick={onNewQuery}>
              <Icon name="query" badge="plus" size={14} />
              New query
            </button>
            {server ? (
              <button type="button" className="btn" onClick={() => onBrowse()}>
                Browse data
              </button>
            ) : (
              <button type="button" className="btn" onClick={() => onLogIn()}>
                Log in
              </button>
            )}
          </span>
        </div>

        {(last || openProject) && (
          <section className="home-split" aria-label="Continue">
            {last ? (
              <div className="card continue">
                <span className="lead" aria-hidden="true">
                  <Icon name="history" size={20} />
                </span>
                <span className="what">
                  <span className="label">Continue where you left off</span>
                  <span className="mono line" title={last}>
                    {last.replace(/\s+/g, " ").trim()}
                  </span>
                  {lastRun && (
                    <span className="meta">
                      {[lastRun.items !== undefined && plural(lastRun.items, "item"), lastRun.ms !== undefined && `${Math.round(lastRun.ms)} ms`, ago(lastRun.at)].filter(Boolean).join(" · ")}
                    </span>
                  )}
                </span>
                <button type="button" className="btn" onClick={() => onQuery(last)}>
                  <Icon name="query" size={14} />
                  Open again
                </button>
              </div>
            ) : (
              <div />
            )}
            {openProject ? (
              <div className="card continue">
                <ProjectMark project={openProject} size={18} />
                <span className="what">
                  <span className="label">Open project</span>
                  <span className="name">{openProject.name}</span>
                  <span className="meta">
                    {files?.has(openProject.id) ? `${plural(files.get(openProject.id)!, "file")} · ` : ""}changed {ago(openProject.updated)}
                  </span>
                </span>
                <button type="button" className="btn small" onClick={() => onOpenProject(openProject.id)}>
                  Open
                </button>
              </div>
            ) : (
              <div />
            )}
          </section>
        )}

        {server && figures && manage && (
          <section className="card server-band" aria-label="Server">
            <div className="card-head">
              <span className="band-title">
                <span className="label">Server</span>
                <span className="mono address">{server.address}</span>
              </span>
              <span className="card-actions">
                {admin && (
                  <button type="button" className="btn ghost link" onClick={readServer} disabled={reading}>
                    {reading ? "Reading…" : "Refresh"}
                  </button>
                )}
                {admin && (
                  <button type="button" className="btn ghost link" onClick={onLogs}>
                    Open logs
                  </button>
                )}
              </span>
            </div>
            <div className="figures" style={{ "--figures": figures.length } as CSSProperties}>
              {figures.map((f) => (
                <div key={f.label} className="figure">
                  <span className="label">{f.label}</span>
                  <span className={f.glance ? "value glance" : "value"}>{f.value}</span>
                  {f.note && <span className="note">{f.note}</span>}
                </div>
              ))}
            </div>
          </section>
        )}

        {server && !manage && projectTiles}
        {server ? (
          <section className="home-tiles-section" aria-label="Databases">
            <div className="card-head">
              <span className="label">Databases</span>
              {databases && databases.length > 0 && (
                <span className="card-actions">
                  <span className="count">{databases.length} you can read</span>
                  <button type="button" className="btn ghost link" onClick={() => onBrowse()}>
                    Browse all
                  </button>
                </span>
              )}
            </div>
            {error && <div className="notice error">{error}</div>}
            {databases?.length === 0 && <div className="empty">No databases yet.</div>}
            <div className={manage && server.perms.canCreateDatabase() && databases ? "home-tiles with-new" : "home-tiles"}>
              {databases?.map((d) => {
                const size = sizes.get(d);
                const backup = lastBackup.get(d);
                const manages = admin || server.perms.canManage(d);
                const about = [info.get(d), manage && size !== undefined && bytes(size)].filter((x): x is string => !!x);
                return (
                  <div
                    key={d}
                    className="card db-tile"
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
                    <div className="tile-top">
                      <span className="tile-mark" aria-hidden="true">
                        <Icon name="db" size={18} />
                      </span>
                      <span className="tile-text">
                        <span className="name">{d}</span>
                        <span className="info">
                          {about.map((a, i) => (
                            <span key={i}>{i < about.length - 1 ? `${a} ·` : a}</span>
                          ))}
                        </span>
                      </span>
                    </div>
                    {manage && backups && manages ? (
                      <span className={backup ? "tile-note" : "tile-note glance"}>{backup ? `backed up ${ago(backup.getTime())}` : "never backed up"}</span>
                    ) : server.perms.known && !admin ? (
                      <span className="tile-note">{server.perms.canWrite(d, "") ? "read and write" : "read only"}</span>
                    ) : null}
                    <span className="actions">
                      <button type="button" className="btn small" aria-label={`Browse ${d}`} onClick={() => onBrowse(d)}>
                        Browse
                      </button>
                      <button type="button" className="btn small" aria-label={`Query ${d}`} onClick={() => onQuery(databaseQuery(d))}>
                        Query
                      </button>
                    </span>
                  </div>
                );
              })}
              {manage && server.perms.canCreateDatabase() && databases && (
                <button type="button" className="new-tile" onClick={() => onBrowse()}>
                  <Icon name="db" badge="plus" size={18} />
                  New database
                </button>
              )}
            </div>
          </section>
        ) : null}
        {(!server || manage) && projectTiles}

        <div className="home-grid">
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
            {history.slice(0, RECENT).map((q, i) => {
              const run = runs[q];
              return (
                <button key={i} type="button" className="home-row query" title={q} onClick={() => onQuery(q)}>
                  <Icon name="query" size={14} />
                  <span className="lines">
                    <span className="mono">{q.replace(/\s+/g, " ").trim()}</span>
                    {run && (run.items !== undefined || run.ms !== undefined) && (
                      <span className="meta">{[run.items !== undefined && plural(run.items, "item"), run.ms !== undefined && `${Math.round(run.ms)} ms`].filter(Boolean).join(" · ")}</span>
                    )}
                  </span>
                  {run && <span className="when">{ago(run.at)}</span>}
                </button>
              );
            })}
          </section>
          <div className="home-col">
            {server ? (
              manage && (
              <section className="card" aria-label="Activity">
                <div className="card-head">
                  <span className="label">{admin && serverLog ? "Server activity" : "Activity"}</span>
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
                    <span className="text" title={e.title}>
                      {e.outcome === "error" && e.code ? `${e.code} · ` : ""}
                      {e.text}
                    </span>
                    {e.user && <span className="chip">{e.user}</span>}
                    <span className="when">{e.at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })}</span>
                  </div>
                ))}
              </section>
              )
            ) : (
              <section className="card" aria-label="Your servers">
                <div className="card-head">
                  <span className="label">Your servers</span>
                  <button type="button" className="btn ghost link" onClick={() => onLogIn()}>
                    Add a server
                  </button>
                </div>
                <span className="sub">Log in to browse databases and see how the server is doing. Studio never saves a password.</span>
                {servers.length === 0 && <div className="empty">Servers you log in to appear here.</div>}
                {servers.map((s) => (
                  <div key={`${s.address} ${s.user}`} className="home-row">
                    <span className="server-badge" style={{ background: s.color }} aria-hidden="true">
                      <Icon name="server" size={15} />
                    </span>
                    <span className="lines">
                      <span className="name">{s.name}</span>
                      <span className="meta">
                        <span className="mono">{s.address}</span> · {s.user}
                        {s.lastUsed ? ` · ${ago(s.lastUsed)}` : ""}
                      </span>
                    </span>
                    <button type="button" className="btn small" aria-label={`Log in to ${s.name}`} onClick={() => onLogIn(s)}>
                      Log in
                    </button>
                  </div>
                ))}
              </section>
            )}
            <section className="card" aria-label="Learn">
              <div className="card-head">
                <span className="label">Learn</span>
                <button type="button" className="btn ghost link" onClick={() => onGuide()}>
                  All guides
                </button>
              </div>
              <span>{server ? "Query a whole collection, sub-collections included:" : "Write and save queries now; they run once you log in:"}</span>
              <button type="button" className="code-chip mono" title="Open in a new query" onClick={() => onQuery(`${example}\n`)}>
                {example}
              </button>
              {guides.map((f) => (
                <button key={f} type="button" className="home-row guide" onClick={() => onGuide(f)}>
                  <span className="name">{PAGES.get(f)!.title}</span>
                  <Icon name="chev" size={14} />
                </button>
              ))}
            </section>
          </div>
        </div>
      </div>
    </main>
  );
}
