// The start screen (decision `studio-start`): the art on the left half,
// always, and the work on the right half. Served by a server, the right
// half is the login. In the offline and desktop apps it also lists the
// projects, which open without a login, and folds the login away while no
// saved server answers.
import { useEffect, useLayoutEffect, useRef, useState, type FormEvent, type MouseEvent } from "react";
import { Icon } from "../components/Icon";
import { Switch } from "../components/Access";
import { DESKTOP } from "../lib/app";
import { Marble } from "../components/Marble";
import { CheckingWords } from "../components/Checking";
import { Menu, useContextMenu, type MenuEntry } from "../components/Menu";
import { ProjectMark, useProjects } from "../components/Projects";
import { foldersSupported, pickFolder } from "../lib/folderStore";
import { openFolderProject, type Project } from "../lib/projects";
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
import { describeError, keepSession, openSession, probeServer, type Session } from "../lib/session";
import { ago } from "../lib/storage";

type Notice = { kind: "error" | "ok"; text: string; cert?: string } | undefined;

/** Where the offline app opens without a login: a project, the Projects
 * page, the New project dialog, a new query or a new stylesheet, or Home. */
export type OfflineStart = { project: string } | "projects" | "new-project" | "query" | "stylesheet" | undefined;

/** Projects listed beside the login, in two columns of three. */
const SPLIT_PROJECTS = 6;
/** Projects listed while the login is folded away. */
const FULL_PROJECTS = 10;
/** Whether the user hid the projects for the list of servers. */
const HIDE_KEY = "urdr-studio.start-projects";

export interface ConnectProps {
  onConnected(s: Session): void;
  /** The offline app only (ST-13 part 4, ST-D22): opens Studio without a
   * login. The start screen then lists the projects beside the login. */
  onOffline?(to?: OfflineStart): void;
  /** A saved server to pick instead of the most recent one, as Home's
   * "Your servers" asks. */
  server?: SavedServer;
  /** Studio is still checking a kept login: the words say so and the form
   * waits off to the side, sliding in when the check ends. */
  checking?: boolean;
  /** The user asked to log in, so the login never folds away. */
  asked?: boolean;
}

const keyOf = (s: Pick<SavedServer, "user" | "address" | "ssh">) => `${s.user}@${s.address}${s.ssh ? ` via ${s.ssh}` : ""}`;

/** Where a saved server is, for tooltips and lists. */
const whereOf = (s: SavedServer) => `${s.user} · ${s.address}${s.ssh ? ` through SSH ${s.ssh}` : ""}`;

export function Connect({ onConnected, onOffline, server, checking = false, asked = false }: ConnectProps) {
  const [servers, setServers] = useState<SavedServer[]>(loadServers);
  const first = server ?? servers[0];
  const [address, setAddress] = useState(first?.address ?? defaultAddress());
  const [user, setUser] = useState(first?.user ?? "admin");
  const [name, setName] = useState(first?.name ?? "");
  const [password, setPassword] = useState("");
  const [color, setColor] = useState(first?.color ?? freeColour(servers));
  // The desktop app only: the SSH host to connect through.
  const [viaSsh, setViaSsh] = useState(DESKTOP && !!first?.ssh);
  const [ssh, setSsh] = useState(first?.ssh ?? "");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<Notice>();
  const menu = useContextMenu();

  // The offline app asks each saved server whether it answers.
  const [answers, setAnswers] = useState(new Map<string, boolean>());
  useEffect(() => {
    if (!onOffline) return;
    let live = true;
    for (const s of servers) {
      // A server behind SSH is not asked: each question would be an SSH
      // login, and could show a host-key dialog before the user asked.
      if (answers.has(keyOf(s)) || s.ssh) continue;
      void probeServer(s.address).then((ok) => {
        if (live) setAnswers((a) => new Map(a).set(keyOf(s), ok));
      });
    }
    return () => {
      live = false;
    };
    // Each server is asked once; `answers` only says which were.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [servers, onOffline]);
  const answering = servers.some((s) => (DESKTOP && s.ssh) || answers.get(keyOf(s)));

  const { projects } = useProjects();
  const [hidden, setHidden] = useState(() => localStorage.getItem(HIDE_KEY) === "hidden");
  const hide = (h: boolean) => {
    setHidden(h);
    if (h) localStorage.setItem(HIDE_KEY, "hidden");
    else localStorage.removeItem(HIDE_KEY);
  };
  const [opened, setOpened] = useState(false);
  // No saved server answers and there are projects: the projects take the
  // half, and the login waits behind a toggle.
  const folded = !!onOffline && !asked && !hidden && !opened && !answering && !!projects?.length;

  const pick = (s: SavedServer) => {
    setAddress(s.address);
    setUser(s.user);
    setName(s.name);
    setColor(s.color);
    setViaSsh(DESKTOP && !!s.ssh);
    setSsh(s.ssh ?? "");
    setPassword("");
    setNotice(undefined);
  };

  const fresh = () => {
    setAddress("");
    setUser("admin");
    setName("");
    setColor(freeColour(servers));
    setViaSsh(false);
    setSsh("");
    setPassword("");
    setNotice(undefined);
  };

  const route = viaSsh ? ssh.trim() || undefined : undefined;

  const toggleSsh = (on: boolean) => {
    setViaSsh(on);
    // Urdr is usually published on the SSH host's own loopback address.
    if (on && !address.trim()) setAddress("localhost:7878");
  };

  const forget = (s: SavedServer) => {
    const left = forgetServer(s);
    setServers(left);
    if (keyOf(s) === keyOf({ user, address, ssh: route })) fresh();
  };

  const attempt = async (test: boolean) => {
    setBusy(true);
    setNotice(undefined);
    const label = name.trim() || address.trim();
    try {
      const s = await openSession(label, address, user, { password }, color, route);
      if (test) {
        const version = s.client.welcome?.serverVersion;
        s.client.close();
        setNotice({ kind: "ok", text: `Connected to urdr${version ? " " + version : ""} as ${user}.` });
      } else {
        setServers(rememberServer({ name: label, address: address.trim(), user, color, ...(route ? { ssh: route } : {}) }));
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

  const serverMenu = (e: MouseEvent, s: SavedServer) => menu.open(e, s.name, [{ label: `Forget ${s.name}`, onSelect: () => forget(s) }]);
  const current = keyOf({ user, address, ssh: route });

  const form = (
    <form onSubmit={submit} aria-label="Connect to a server">
      <h2>Connect to a server</h2>
      {servers.length > 0 && !hidden && <ServerTabs servers={servers} current={current} onPick={pick} onNew={fresh} onMenu={serverMenu} />}
      {DESKTOP && (
        <div className="ssh-route">
          <div className="ssh-switch">
            <Switch label="Connect through SSH" checked={viaSsh} onChange={toggleSsh} />
            <span aria-hidden="true" onClick={() => toggleSsh(!viaSsh)}>
              Connect through SSH
            </span>
            <span className="hint">· Urðr can stay closed to the internet</span>
          </div>
          {viaSsh && (
            <label className="field">
              <span>SSH host</span>
              <input
                className="input mono"
                value={ssh}
                placeholder="you@server, or a Host from ~/.ssh/config"
                onChange={(e) => setSsh(e.target.value)}
                required
                spellCheck={false}
                autoCapitalize="off"
                autoCorrect="off"
              />
              <span className="hint">Logs in with your own ssh setup and keys, from ssh-agent. No password is asked for or kept.</span>
            </label>
          )}
        </div>
      )}
      <div className="pair">
        <label className="field">
          <span>{viaSsh ? "Address on the SSH host" : "Address"}</span>
          <input className="input mono" value={address} placeholder={viaSsh ? "localhost:7878" : "host or host:port"} onChange={(e) => setAddress(e.target.value)} required spellCheck={false} autoCapitalize="off" />
        </label>
        <label className="field">
          <span>
            Server label <span className="hint">· optional</span>
          </span>
          <input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="Local dev" />
        </label>
      </div>
      <div className="pair">
        <label className="field">
          <span>User</span>
          <input className="input" value={user} onChange={(e) => setUser(e.target.value)} required autoComplete="username" autoCapitalize="off" />
        </label>
        <label className="field">
          <span>Password</span>
          <input className="input" type="password" value={password} onChange={(e) => setPassword(e.target.value)} required autoComplete="current-password" />
        </label>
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
      <div className="colour-actions">
        <div className="field">
          <span id="server-colour">Colour</span>
          <div className="swatches" role="radiogroup" aria-labelledby="server-colour">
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
        <div className="actions">
          <button type="button" className="btn form" disabled={busy} onClick={() => void attempt(true)}>
            Test
          </button>
          <button type="submit" className="btn form primary" disabled={busy}>
            {busy ? "Connecting…" : "Connect"}
          </button>
        </div>
      </div>
    </form>
  );

  return (
    <div className={checking ? "connect checking" : "connect"}>
      {menu.menu}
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
          </div>
        )}
      </section>
      <main inert={checking || undefined} aria-hidden={checking || undefined}>
        <div className={onOffline ? "start with-projects" : "start"}>
          {onOffline && hidden && (
            <>
              <button type="button" className="fold" aria-expanded={false} onClick={() => hide(false)}>
                <Icon name="chev" size={14} />
                <span className="what">Your projects</span>
                {projects && <span className="faint">{count(projects.length, "project")}</span>}
              </button>
              <ServerList servers={servers} answers={answers} current={current} onPick={pick} onNew={fresh} onForget={forget} />
            </>
          )}
          {onOffline && !hidden && <OfflineProjects projects={projects} full={folded} onOpen={onOffline} onHide={servers.length > 0 ? () => hide(true) : undefined} />}
          {folded ? (
            <button type="button" className="fold" aria-expanded={false} onClick={() => setOpened(true)}>
              <Icon name="chev" size={14} />
              <span className="what">Connect to a server</span>
              <span className="faint">{servers.length ? `No saved server answered · ${servers.length} saved` : "No saved servers"}</span>
            </button>
          ) : (
            <>
              {onOffline && !hidden && <div className="rule" />}
              {form}
            </>
          )}
        </div>
      </main>
    </div>
  );
}

const count = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"}`;

/** The saved servers as one line of tabs: as many as fit, the rest in a
 * menu, and New server at the end. A right-click forgets one. */
function ServerTabs({
  servers,
  current,
  onPick,
  onNew,
  onMenu,
}: {
  servers: SavedServer[];
  current: string;
  onPick(s: SavedServer): void;
  onNew(): void;
  onMenu(e: MouseEvent, s: SavedServer): void;
}) {
  const row = useRef<HTMLDivElement>(null);
  const measure = useRef<HTMLDivElement>(null);
  const [fit, setFit] = useState(servers.length);
  const [more, setMore] = useState<{ x: number; y: number }>();
  useLayoutEffect(() => {
    const box = row.current;
    const ruler = measure.current;
    if (!box || !ruler) return;
    const count = () => {
      const tabs = Array.from(ruler.children) as HTMLElement[];
      // The last two are "N more" and New server.
      const widths = tabs.slice(0, servers.length).map((t) => t.offsetWidth);
      const moreWidth = tabs[servers.length]!.offsetWidth;
      const newWidth = tabs[servers.length + 1]!.offsetWidth;
      const gap = 4;
      let room = box.clientWidth - newWidth - gap * 2;
      const all = widths.reduce((a, w) => a + w + gap, 0);
      if (all <= room) return setFit(servers.length);
      room -= moreWidth + gap;
      let n = 0;
      for (const w of widths) {
        if (room < w) break;
        room -= w + gap;
        n++;
      }
      setFit(n);
    };
    count();
    const watch = new ResizeObserver(count);
    watch.observe(box);
    return () => watch.disconnect();
  }, [servers]);
  // The picked server stays in sight: it takes the last visible place.
  const at = servers.findIndex((s) => keyOf(s) === current);
  const shown = at >= fit && fit > 0 ? [...servers.slice(0, fit - 1), servers[at]!] : servers.slice(0, fit);
  const rest = servers.filter((s) => !shown.includes(s));
  const tab = (s: SavedServer) => (
    <button
      key={keyOf(s)}
      type="button"
      className="server-tab"
      aria-pressed={keyOf(s) === current}
      title={whereOf(s)}
      onClick={() => onPick(s)}
      onContextMenu={(e) => onMenu(e, s)}
    >
      <span className="dot" style={{ background: s.color }} />
      {s.name}
    </button>
  );
  const items: MenuEntry[] = rest.map((s) => ({ label: s.name, hint: whereOf(s), onSelect: () => onPick(s) }));
  return (
    <div className="server-tabs" role="group" aria-label="Saved servers" ref={row}>
      <div className="ruler" aria-hidden="true" ref={measure}>
        {servers.map((s) => (
          <span key={keyOf(s)} className="server-tab">
            <span className="dot" />
            {s.name}
          </span>
        ))}
        <span className="server-tab">
          {servers.length} more
          <Icon name="chevd" size={12} />
        </span>
        <span className="server-tab">
          <Icon name="plus" size={13} />
          New server
        </span>
      </div>
      {shown.map(tab)}
      {rest.length > 0 && (
        <button
          type="button"
          className="server-tab"
          aria-haspopup="menu"
          aria-expanded={!!more}
          onClick={(e) => {
            const r = e.currentTarget.getBoundingClientRect();
            setMore({ x: r.left, y: r.bottom + 4 });
          }}
        >
          {rest.length} more
          <Icon name="chevd" size={12} />
        </button>
      )}
      <span className="grow" />
      <button type="button" className="server-tab" onClick={onNew}>
        <Icon name="plus" size={13} />
        New server
      </button>
      {more && <Menu label="More servers" items={items} x={more.x} y={more.y} onClose={() => setMore(undefined)} />}
    </div>
  );
}

/** The saved servers in detail, shown when the projects are hidden: who,
 * where, when last used and whether each answers. */
function ServerList({
  servers,
  answers,
  current,
  onPick,
  onNew,
  onForget,
}: {
  servers: SavedServer[];
  answers: Map<string, boolean>;
  current: string;
  onPick(s: SavedServer): void;
  onNew(): void;
  onForget(s: SavedServer): void;
}) {
  return (
    <section className="server-list" aria-label="Your servers">
      <div className="start-head">
        <h1>Your servers</h1>
        <button type="button" className="btn link" onClick={onNew}>
          New server
        </button>
      </div>
      <div className="saved">
        {servers.map((s) => {
          const answer = answers.get(keyOf(s));
          return (
            <div key={keyOf(s)} className="saved-line">
              <button type="button" className="saved-row" aria-pressed={keyOf(s) === current} onClick={() => onPick(s)}>
                <span className="badge" style={{ background: s.color }}>
                  <Icon name="server" size={15} />
                </span>
                <span className="who">
                  <span>{s.name}</span>
                  <span>
                    <span className="mono">{s.address}</span> · {s.user}
                    {s.ssh && (
                      <>
                        {" · through "}
                        <span className="mono">{s.ssh}</span>
                      </>
                    )}
                    {s.lastUsed ? ` · used ${ago(s.lastUsed)}` : ""}
                  </span>
                </span>
                <span className={answer ? "answer yes" : "answer"}>{s.ssh ? "through SSH" : answer === undefined ? "asking…" : answer ? "answering" : "not answering"}</span>
              </button>
              <button type="button" className="btn ghost icon" aria-label={`Forget ${s.name}`} title="Forget" onClick={() => onForget(s)}>
                <Icon name="x" size={14} />
              </button>
            </div>
          );
        })}
      </div>
    </section>
  );
}

/** Projects listed on the offline app's start screen: they open without
 * a login, and running waits until one. */
function OfflineProjects({
  projects,
  full,
  onOpen,
  onHide,
}: {
  projects?: Project[];
  /** The login is folded away: more projects, each in more detail. */
  full: boolean;
  onOpen(to?: OfflineStart): void;
  onHide?(): void;
}) {
  const recent = [...(projects ?? [])].sort((a, b) => b.updated - a.updated).slice(0, full ? FULL_PROJECTS : SPLIT_PROJECTS);
  const openFolder = async () => {
    try {
      const p = await openFolderProject(await pickFolder());
      onOpen({ project: p.id });
    } catch {
      // The picker was closed, or the folder could not be read: the
      // Projects page says why when opened from there.
    }
  };
  return (
    <section className={full ? "offline-projects full" : "offline-projects"} aria-label="Your projects">
      <div className="start-head">
        <h1>Your projects</h1>
        <span className="links">
          <button type="button" className="btn link" onClick={() => onOpen("new-project")}>
            New project
          </button>
          {foldersSupported() && (
            <button type="button" className="btn link" onClick={() => void openFolder()}>
              Open a folder
            </button>
          )}
          {!!projects?.length && (
            <button type="button" className="btn link" onClick={() => onOpen("projects")}>
              All projects ({projects.length})
            </button>
          )}
          {onHide && (
            <button type="button" className="btn link" onClick={onHide}>
              Hide
            </button>
          )}
        </span>
      </div>
      {recent.length > 0 ? (
        <div className="project-grid">
          {recent.map((p) => (
            <button key={p.id} type="button" className="project-card" aria-label={`Open ${p.name}`} onClick={() => onOpen({ project: p.id })}>
              <ProjectMark project={p} size={17} />
              <span className="who">
                <span>{p.name}</span>
                <span>
                  changed {ago(p.updated)}
                  {full && p.folder ? ` · folder ${p.folder.name}` : ""}
                </span>
              </span>
              {!full && p.folder && (
                <span className="chip">
                  <Icon name="folder" size={11} />
                  folder
                </span>
              )}
            </button>
          ))}
        </div>
      ) : (
        projects && (
          <div className="empty-projects">
            <span className="faint">Projects open without a server. Running a query waits until you log in.</span>
            <button type="button" className="btn form" onClick={() => onOpen()}>
              Start without a server
            </button>
          </div>
        )
      )}
      <div className="new-files">
        <button type="button" className="btn small" onClick={() => onOpen("query")}>
          <Icon name="query" size={14} />
          New query
        </button>
        <button type="button" className="btn small" onClick={() => onOpen("stylesheet")}>
          <Icon name="transform" size={14} />
          New stylesheet
        </button>
      </div>
    </section>
  );
}
