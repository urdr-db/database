import { useState, type FormEvent } from "react";
import { FieldRow } from "../components/Form";
import { Icon } from "../components/Icon";
import { Marble } from "../components/Marble";
import { CheckingWords } from "../components/Checking";
import { ProjectMark, useProjects } from "../components/Projects";
import {
  defaultAddress,
  forgetServer,
  freeColour,
  loadServers,
  rememberServer,
  serverPage,
  SERVER_COLOURS,
  type SavedServer,
} from "../lib/servers";
import { describeError, keepSession, openSession, type Session } from "../lib/session";

type Notice = { kind: "error" | "ok"; text: string; cert?: string } | undefined;

/** Saved servers listed before "Show more". */
const SHOWN_SERVERS = 3;

export interface ConnectProps {
  onConnected(s: Session): void;
  /** The offline app only (ST-13 part 4, ST-D22): opens Studio without a
   * login, at a project or at the Projects page. The start screen then
   * lists the projects beside the login. */
  onOffline?(project?: string): void;
  /** A saved server to pick instead of the most recent one, as Home's
   * "Your servers" asks. */
  server?: SavedServer;
  /** Studio is still checking a kept login: the words say so and the form
   * waits off to the side, sliding in when the check ends. */
  checking?: boolean;
}

export function Connect({ onConnected, onOffline, server, checking = false }: ConnectProps) {
  const [servers, setServers] = useState<SavedServer[]>(loadServers);
  const first = server ?? servers[0];
  const [address, setAddress] = useState(first?.address ?? defaultAddress());
  const [user, setUser] = useState(first?.user ?? "admin");
  const [name, setName] = useState(first?.name ?? "");
  const [password, setPassword] = useState("");
  const [color, setColor] = useState(first?.color ?? freeColour(servers));
  const [allServers, setAllServers] = useState(false);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<Notice>();

  const pick = (s: SavedServer) => {
    setAddress(s.address);
    setUser(s.user);
    setName(s.name);
    setColor(s.color);
    setPassword("");
    setNotice(undefined);
  };

  const fresh = () => {
    setAddress("");
    setUser("admin");
    setName("");
    setColor(freeColour(servers));
    setPassword("");
    setNotice(undefined);
  };

  const attempt = async (test: boolean) => {
    setBusy(true);
    setNotice(undefined);
    const label = name.trim() || address.trim();
    try {
      const s = await openSession(label, address, user, { password }, color);
      if (test) {
        const version = s.client.welcome?.serverVersion;
        s.client.close();
        setNotice({ kind: "ok", text: `Connected to urdr${version ? " " + version : ""} as ${user}.` });
      } else {
        setServers(rememberServer({ name: label, address: address.trim(), user, color }));
        // A token for this tab, so that a reload stays logged in.
        void keepSession(s);
        onConnected(s);
      }
    } catch (e) {
      const text = describeError(e);
      // A browser refuses a certificate it does not trust without saying so;
      // the WebSocket just fails to open.
      const cert = /cannot open WebSocket/.test(text) ? serverPage(address) : undefined;
      setNotice({ kind: "error", text, cert });
    } finally {
      setBusy(false);
    }
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    void attempt(false);
  };

  return (
    <div className={checking ? "connect checking" : "connect"}>
      {/* The ink fills the window behind the words and the form, so it
          stays put as the form slides in. */}
      <div className="connect-ink">
        <Marble />
      </div>
      <section className="hero" aria-label="Urðr">
        <div className="brand">Urðr Studio</div>
        {checking ? (
          <CheckingWords />
        ) : (
          <div className="words">
            <span className="wordmark">Urðr</span>
            <span className="tagline">Pour in XML. Draw up answers.</span>
            <span className="ribbon">XQuery 3.1 · XPath 3.1</span>
          </div>
        )}
      </section>
      <main inert={checking || undefined} aria-hidden={checking || undefined}>
        <div className="start">
        <form onSubmit={submit} aria-label="Connect to a server">
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h1>Connect to a server</h1>
            <span className="sub">Lower the bucket. The well of Urðr remembers everything you stored.</span>
          </div>
          <label className="field">
            <span>Address</span>
            <input className="input mono" value={address} placeholder="host or host:port" onChange={(e) => setAddress(e.target.value)} required spellCheck={false} autoCapitalize="off" />
          </label>
          <FieldRow>
            <label className="field">
              <span>User</span>
              <input className="input" value={user} onChange={(e) => setUser(e.target.value)} required autoComplete="username" autoCapitalize="off" />
            </label>
            <label className="field">
              <span>
                Server label <span className="hint">· optional</span>
              </span>
              <input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="Local dev" />
            </label>
          </FieldRow>
          <label className="field">
            <span>Password</span>
            <input className="input" type="password" value={password} onChange={(e) => setPassword(e.target.value)} required autoComplete="current-password" />
          </label>
          <div className="field">
            <span id="server-colour">Colour</span>
            <div className="pick-grid fill" role="radiogroup" aria-labelledby="server-colour">
              {SERVER_COLOURS.map((c) => (
                <button
                  key={c.value}
                  type="button"
                  role="radio"
                  aria-checked={color === c.value}
                  aria-label={c.name}
                  title={c.name}
                  className="pick"
                  style={{ background: c.value }}
                  onClick={() => setColor(c.value)}
                >
                  {color === c.value && <Icon name="check" size={16} />}
                </button>
              ))}
            </div>
          </div>
          {notice && (
            <div className={`notice ${notice.kind}`} role={notice.kind === "error" ? "alert" : "status"}>
              {notice.text}
              {notice.cert && (
                <>
                  {" "}
                  If the server uses a self-signed certificate, open{" "}
                  <a href={notice.cert} target="_blank" rel="noreferrer">
                    {notice.cert}
                  </a>{" "}
                  once and accept it, then try again.
                </>
              )}
            </div>
          )}
          <div className="actions">
            <button type="button" className="btn form" disabled={busy} onClick={() => void attempt(true)}>
              Test
            </button>
            <button type="submit" className="btn form primary" disabled={busy}>
              {busy ? "Connecting…" : "Connect"}
            </button>
          </div>
          {servers.length > 0 && (
            <>
              <div className="rule" />
              <div className="servers-head">
                <span className="label">Your servers</span>
                <button type="button" className="btn ghost" onClick={fresh}>
                  Add server
                </button>
              </div>
              <div className="saved">
                {(allServers ? servers : servers.slice(0, SHOWN_SERVERS)).map((s, i) => (
                  <div key={`${s.user}@${s.address}`} style={{ display: "flex", alignItems: "center" }}>
                    <button type="button" className="saved-row" onClick={() => pick(s)}>
                      <span className="badge" style={{ background: s.color }}>
                        <Icon name="server" size={15} />
                      </span>
                      <span className="who">
                        <span>{s.name}</span>
                        <span>
                          {s.user} · {s.address}
                        </span>
                      </span>
                      {i === 0 && <span className="last">Last used</span>}
                    </button>
                    <button
                      type="button"
                      className="btn ghost icon"
                      aria-label={`Forget ${s.name}`}
                      title="Forget"
                      onClick={() => setServers(forgetServer(s))}
                    >
                      <Icon name="x" size={14} />
                    </button>
                  </div>
                ))}
              </div>
              {!allServers && servers.length > SHOWN_SERVERS && (
                <button type="button" className="btn ghost more" onClick={() => setAllServers(true)}>
                  Show {servers.length - SHOWN_SERVERS} more
                  <Icon name="chevd" size={12} />
                </button>
              )}
            </>
          )}
        </form>
        {onOffline && <OfflineProjects onOpen={onOffline} />}
        </div>
      </main>
    </div>
  );
}

/** Projects listed on the offline app's start screen: they open without
 * a login, and running waits until one. */
function OfflineProjects({ onOpen }: { onOpen(project?: string): void }) {
  const { projects } = useProjects();
  const recent = [...(projects ?? [])].sort((a, b) => b.updated - a.updated).slice(0, 5);
  return (
    <section className="offline-projects" aria-label="Your projects">
      <div className="rule" />
      <div className="servers-head">
        <span className="label">Your projects</span>
        <button type="button" className="btn ghost" onClick={() => onOpen()}>
          All projects
        </button>
      </div>
      <span className="sub">They open without a server. Running queries waits until you log in.</span>
      {recent.length > 0 ? (
        <div className="saved">
          {recent.map((p) => (
            <button key={p.id} type="button" className="saved-row" aria-label={`Open ${p.name}`} onClick={() => onOpen(p.id)}>
              <ProjectMark project={p} size={15} />
              <span className="who">
                <span>{p.name}</span>
                <span>{p.folder ? `folder ${p.folder.name}` : "in this browser"}</span>
              </span>
            </button>
          ))}
        </div>
      ) : (
        projects && (
          <button type="button" className="btn form" onClick={() => onOpen()}>
            Start without a server
          </button>
        )
      )}
    </section>
  );
}
