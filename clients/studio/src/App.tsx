import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type MouseEvent } from "react";
import type { DocumentRef } from "@urdr/client";
import { Icon } from "./components/Icon";
import { Mark } from "./components/Mark";
import { useContextMenu } from "./components/Menu";
import { Search, SEARCH_KEY, type Command } from "./components/Search";
import { textActions } from "./lib/editmenu";
import { nextTheme, useTheme } from "./lib/theme";
import { hasKeptSession, logOut, renewToken, resumeSession, RENEW_EVERY_MS, type Session } from "./lib/session";
import { loadPermissions, UNKNOWN, type Permissions } from "./lib/perms";
import { Admin } from "./screens/Admin";
import { Browse } from "./screens/Browse";
import { Connect } from "./screens/Connect";
import { Guides } from "./screens/Guides";
import { Home } from "./screens/Home";
import type { SavedServer } from "./lib/servers";
import { Logs } from "./screens/Logs";
import { TAB_LANGUAGES, Workbench, type LanguagePick, type OpenRequest } from "./screens/Workbench";
import { Select } from "./components/Select";
import { ProjectsPage } from "./screens/ProjectsPage";
import { ProjectMark, useProjects } from "./components/Projects";
import { openProjectId, setOpenProjectId } from "./lib/projects";
import { forgetTabs } from "./lib/storage";
import { DESIGN, OFFLINE_APP } from "./lib/app";
import { fromHash, sameExceptDocument, toHash, type Route } from "./lib/route";

/** The place the address named when Studio opened, shown after the
 * first login. */
let start = fromHash(window.location.hash);

/**
 * The cursor's line and column for the status line. It changes on every
 * key, so it lives outside App's state: only the status line's own span
 * draws again, not every page.
 */
const cursor = (() => {
  let value = "Ln 1, Col 1";
  const listeners = new Set<() => void>();
  return {
    get: () => value,
    set(v: string) {
      if (v === value) return;
      value = v;
      for (const f of listeners) f();
    },
    subscribe(f: () => void) {
      listeners.add(f);
      return () => void listeners.delete(f);
    },
  };
})();

function CursorPosition() {
  return <span>{useSyncExternalStore(cursor.subscribe, cursor.get)}</span>;
}

const THEME_ICON = { system: "monitor", light: "sun", dark: "moon" } as const;
const THEME_NAME = { system: "System", light: "Light", dark: "Dark" } as const;

const DESIGN_CHECKING = DESIGN && new URLSearchParams(globalThis.location?.search ?? "").has("checking");

export function App() {
  const [theme, setTheme] = useTheme();
  const [session, setSession] = useState<Session>();
  // A reload logs in again with the token this tab kept (decision
  // `login-tokens`); the login screen waits for that.
  // Design mode shows the check for a few seconds with `?checking`, then
  // the login, to look at both.
  const [holdCheck, setHoldCheck] = useState(DESIGN_CHECKING);
  useEffect(() => {
    if (!holdCheck) return;
    const timer = setTimeout(() => setHoldCheck(false), 5000);
    return () => clearTimeout(timer);
  }, [holdCheck]);
  const [resuming, setResuming] = useState(() => hasKeptSession() && !DESIGN_CHECKING);
  useEffect(() => {
    if (!resuming) return;
    void resumeSession().then((s) => {
      if (s) {
        setSession(s);
        // A reload reopens the place its address names.
        if (start) goRef.current(start);
        start = undefined;
      }
      setResuming(false);
    });
    // Runs once, on the first render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  // The kept token lasts an hour: swap it for a fresh one while logged in.
  useEffect(() => {
    if (!session) return;
    const timer = setInterval(() => void renewToken(session), RENEW_EVERY_MS);
    return () => clearInterval(timer);
  }, [session]);
  // The offline app (ST-13 part 4, ST-D22): Studio opened without a
  // login, and the login screen shown over it.
  const [offline, setOffline] = useState(false);
  const [loggingIn, setLoggingIn] = useState(false);
  // The saved server Home's "Your servers" asked to log in to.
  const [loginServer, setLoginServer] = useState<SavedServer>();
  const [connected, setConnected] = useState(true);
  const [status, setStatus] = useState("Ready");
  const [language, setLanguage] = useState<{ label: string; pick?: LanguagePick }>({ label: "XQuery 3.1" });
  const [page, setPage] = useState<Route["page"]>("home");
  // The project open in Query (ST-13): one at a time. Each project keeps
  // its own tabs, so every project opened this visit keeps its workbench
  // mounted, with its runs and transactions; "" is the scratch space.
  const { projects } = useProjects();
  const [projectId, setProjectId] = useState(openProjectId);
  const [workbenches, setWorkbenches] = useState<string[]>(() => [projectId ?? ""]);
  const [creating, setCreating] = useState(0);
  const project = projects?.find((p) => p.id === projectId);
  const openProject = (id: string | undefined) => {
    setProjectId(id);
    setOpenProjectId(id);
    setWorkbenches((w) => (w.includes(id ?? "") ? w : [...w, id ?? ""]));
    setPage("query");
  };
  /** Back to the scratch space; the page shown stays. */
  const closeProject = () => {
    setProjectId(undefined);
    setOpenProjectId(undefined);
    setWorkbenches((w) => (w.includes("") ? w : [...w, ""]));
  };
  const projectDeleted = (id: string) => {
    forgetTabs(id);
    setWorkbenches((w) => w.filter((k) => k !== id));
    if (projectId === id) {
      setProjectId(undefined);
      setOpenProjectId(undefined);
      setWorkbenches((w) => (w.includes("") ? w : [...w, ""]));
    }
  };
  // A project deleted elsewhere, or never there, is not open. Checked
  // when the list is read again, not when a project opens: a new project
  // opens before the list that has it arrives.
  useEffect(() => {
    if (projects && projectId && !projects.some((p) => p.id === projectId)) projectDeleted(projectId);
    // projectDeleted only sets state; projectId is read as it is now.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projects]);
  const showProjects = (create?: boolean) => {
    if (create) setCreating((n) => n + 1);
    setPage("projects");
  };
  const [guide, setGuide] = useState<{ file: string; n: number }>();
  // Guides keep their place once opened.
  const [read, setRead] = useState(false);
  const [goto, setGoto] = useState<{ database: string; path?: string; document?: string; n: number }>();
  // Where Browse and Guides are, for the address.
  const [browseAt, setBrowseAt] = useState<{ database: string; path: string; document?: string }>();
  const [guideAt, setGuideAt] = useState<string>();
  // The browser loads on its first visit and then keeps its place.
  const [browsed, setBrowsed] = useState(false);
  useEffect(() => {
    if (page === "browse") setBrowsed(true);
    if (page === "guides") setRead(true);
  }, [page]);
  const reloadPermissions = () => {
    if (session) void loadPermissions(session.client).then(setPerms);
  };
  const [perms, setPerms] = useState<Permissions>(UNKNOWN);
  // A request for the workbench of the project open when it was made.
  const [open, setOpen] = useState<OpenRequest & { to: string }>();

  useEffect(() => {
    // A new login starts Browse afresh, unless it opens on Browse (an
    // address that named a place there).
    setBrowsed(page === "browse");
    setPerms(UNKNOWN);
    if (session) void loadPermissions(session.client).then(setPerms);
    // Only a new session resets Browse; `page` is read as it is now.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session]);

  const openQuery = (text: string, context: DocumentRef | null) => {
    setOpen((o) => ({ text, context, n: (o?.n ?? 0) + 1, to: projectId ?? "" }));
    setPage("query");
  };
  const newStylesheet = () => {
    setOpen((o) => ({ stylesheet: true, context: null, n: (o?.n ?? 0) + 1, to: projectId ?? "" }));
    setPage("query");
  };
  const browse = (database: string, path = "", document?: string) => {
    if (!session) {
      setStatus("Log in to a server to browse its databases");
      return;
    }
    setGoto((g) => ({ database, path, document, n: (g?.n ?? 0) + 1 }));
    setPage("browse");
  };
  const openGuide = (file: string) => {
    setGuide((g) => ({ file, n: (g?.n ?? 0) + 1 }));
    setPage("guides");
  };

  // Studio's menu where nothing under the pointer has one of its own:
  // the text actions, then the page's.
  const fallbackMenu = useContextMenu();
  const onContextMenu = (e: MouseEvent) => {
    const text = textActions(e.target);
    const page = session
      ? [
          { label: "Search Studio", hint: SEARCH_KEY, onSelect: () => document.querySelector<HTMLElement>('[aria-label="Search Studio"]')?.focus() },
          { label: "New query", onSelect: () => openQuery("", null) },
        ]
      : [];
    fallbackMenu.open(e, text.length ? "Edit" : "Studio", [...text, "-", ...page]);
  };

  const commands = useMemo((): Command[] => {
    const go = (label: string, to: typeof page, icon: Command["icon"], words?: string): Command => ({ label, words, icon, run: () => setPage(to) });
    if (!session) {
      // The offline app before a login: what works without a server.
      return [
        { label: "New query", words: "tab xquery", icon: "query", badge: "plus", run: () => openQuery("", null) },
        { label: "New stylesheet", words: "xslt transform tab", icon: "transform", badge: "plus", run: () => newStylesheet() },
        go("Go to Home", "home", "home"),
        go("Go to Query", "query", "query", "workbench editor"),
        go("Go to Projects", "projects", "project", "files folders own"),
        { label: "New project", words: "files folders", icon: "project", badge: "plus", run: () => showProjects(true) },
        go("Go to Guides", "guides", "book", "help documentation user guide"),
        { label: "Theme: follow the system", words: "appearance", icon: "monitor", run: () => setTheme("system") },
        { label: "Theme: light", words: "appearance", icon: "sun", run: () => setTheme("light") },
        { label: "Theme: dark", words: "appearance", icon: "moon", run: () => setTheme("dark") },
        { label: "Log in", words: "connect server sign in", icon: "server", run: () => setLoggingIn(true) },
      ];
    }
    return [
      { label: "New query", words: "tab xquery", icon: "query", badge: "plus", run: () => openQuery("", null) },
      { label: "New stylesheet", words: "xslt transform tab", icon: "transform", badge: "plus", run: () => newStylesheet() },
      go("Go to Home", "home", "home"),
      go("Go to Query", "query", "query", "workbench editor"),
      go("Go to Projects", "projects", "project", "files folders own"),
      { label: "New project", words: "files folders", icon: "project", badge: "plus", run: () => showProjects(true) },
      go("Go to Browse", "browse", "db", "databases collections documents"),
      go("Go to Settings", "admin", "settings", "admin users roles backups indexes account password theme servers preferences"),
      go("Go to Logs", "logs", "logs", "requests history"),
      go("Go to Guides", "guides", "book", "help documentation user guide"),
      { label: "Theme: follow the system", words: "appearance", icon: "monitor", run: () => setTheme("system") },
      { label: "Theme: light", words: "appearance", icon: "sun", run: () => setTheme("light") },
      { label: "Theme: dark", words: "appearance", icon: "moon", run: () => setTheme("dark") },
      {
        label: "Disconnect",
        words: "log out sign out leave",
        icon: "logout",
        run: () => {
          void logOut(session);
          setSession(undefined);
        },
      },
    ];
    // The other functions only call state setters, which never change.
  }, [session, setTheme]);

  const themeButton = (
    <button
      type="button"
      className="item"
      aria-label={`Theme: ${THEME_NAME[theme]}`}
      title={`Theme: ${THEME_NAME[theme]}`}
      onClick={() => setTheme(nextTheme(theme))}
    >
      <Icon name={THEME_ICON[theme]} size={18} />
    </button>
  );

  // Back and Forward (decision `studio-history`): each page, Browse's
  // database and collection, and the guide page shown are kept in the
  // address's hash. A new place adds a history entry; one that only adds
  // detail to the last (the document previewed, the guide page a bare
  // Guides opened on) replaces it.
  const hash = toHash({
    page,
    ...(page === "browse" && browseAt ? browseAt : {}),
    ...(page === "guides" && guideAt ? { guide: guideAt } : {}),
  });
  // While Studio gets to the place Back or Forward chose, it passes through
  // others (a collection before its previewed document), so the address
  // is left alone until the user does something, or for a few seconds.
  const restoring = useRef<number | undefined>(undefined);
  // Bumped when restoring ends, so that the address is brought up to date;
  // `gaveUp` when Studio could not get there in time.
  const [settled, setSettled] = useState({ n: 0, gaveUp: false });
  const settle = useCallback((gaveUp: boolean) => {
    if (restoring.current === undefined) return;
    window.clearTimeout(restoring.current);
    restoring.current = undefined;
    setSettled((s) => ({ n: s.n + 1, gaveUp }));
  }, []);
  const inStudio = !!session || offline;
  useEffect(() => {
    // The login screen leaves the address alone, to open it afterwards.
    if (!inStudio || restoring.current !== undefined) return;
    const now = window.location.hash;
    if (hash === now) return;
    // A bare page ("#/guides") that now names its place, another document
    // previewed in the same collection, or a place Studio could not get
    // back to replaces the entry.
    const refines = !now || settled.gaveUp || (/^#\/[a-z]+$/.test(now) && hash.startsWith(`${now}/`)) || sameExceptDocument(now, hash);
    if (refines) window.history.replaceState(null, "", hash);
    else window.history.pushState(null, "", hash);
  }, [hash, inStudio, settled]);
  useEffect(() => {
    const onInput = () => settle(false);
    window.addEventListener("pointerdown", onInput, true);
    window.addEventListener("keydown", onInput, true);
    return () => {
      window.removeEventListener("pointerdown", onInput, true);
      window.removeEventListener("keydown", onInput, true);
    };
  }, [settle]);
  /** Goes to `r`, which the address already names. */
  const go = (r: Route) => {
    window.clearTimeout(restoring.current);
    restoring.current = window.setTimeout(() => settle(true), 3000);
    setPage(r.page);
    if (r.page === "browse" && r.database) setGoto((g) => ({ database: r.database!, path: r.path ?? "", document: r.document, n: (g?.n ?? 0) + 1 }));
    if (r.page === "guides" && r.guide) setGuide((g) => ({ file: r.guide!, n: (g?.n ?? 0) + 1 }));
  };
  const goRef = useRef(go);
  goRef.current = go;
  useEffect(() => {
    const onPop = () => {
      const r = fromHash(window.location.hash);
      if (!r) return;
      goRef.current(r);
    };
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, []);

  const login = (
    <Connect
      server={loginServer}
      checking={resuming || holdCheck}
      onConnected={(s) => {
        setLoginServer(undefined);
        setSession(s);
        setLoggingIn(false);
        // Logging in from the offline app keeps the page that was open; a
        // login from an address that names a place goes there.
        if (start && !offline) go(start);
        else if (!offline) setPage("home");
        start = undefined;
        setConnected(true);
        setStatus("Ready");
      }}
      onOffline={
        OFFLINE_APP
          ? (id) => {
              setOffline(true);
              setLoggingIn(false);
              if (id) openProject(id);
              else setPage("home");
            }
          : undefined
      }
    />
  );
  // While a kept login is checked the login screen shows, its form aside;
  // the same screen stays if the check fails, so its ink does not restart.
  if (resuming || holdCheck || (!session && !offline)) {
    return (
      <div style={{ display: "contents" }} onContextMenu={onContextMenu}>
        {fallbackMenu.menu}
        {login}
      </div>
    );
  }

  const leave = () => {
    void logOut(session);
    setSession(undefined);
    setOffline(false);
  };
  // Without a server only the pages that work offline show.
  const shown = !session && (page === "browse" || page === "admin" || page === "logs") ? "projects" : page;

  return (
    <>
    {loggingIn && !session && <div style={{ display: "contents" }}>{login}</div>}
    <div className="window" style={loggingIn && !session ? { display: "none" } : undefined} onContextMenu={onContextMenu}>
      {fallbackMenu.menu}
      <header className="titlebar">
        <span className="side">
          <span className="app">Urðr</span>
          {session ? (
            <>
              <span className="server-dot" style={{ background: session.color }} title={session.name} aria-hidden="true" />
              <span className="address" title={session.name}>
                {session.address}
              </span>
            </>
          ) : (
            <span className="address">No server</span>
          )}
          {project && (
            <button
              type="button"
              className="title-project"
              title="Open the Projects page"
              onClick={() => setPage("projects")}
              onContextMenu={(e) =>
                fallbackMenu.open(e, project.name, [
                  { label: "Open in Query", onSelect: () => setPage("query") },
                  { label: "All projects…", onSelect: () => setPage("projects") },
                  "-",
                  { label: "Close project", onSelect: closeProject },
                ])
              }
            >
              <ProjectMark project={project} size={12} />
              <span>{project.name}</span>
            </button>
          )}
        </span>
        <Search client={session?.client} commands={commands} onBrowse={browse} onGuide={openGuide} />
        {session ? (
          <span className="side">
            <span className="user">{session.user}</span>
            <span className="avatar" aria-hidden="true">
              {session.user.slice(0, 2)}
            </span>
            <button type="button" className="btn ghost icon" aria-label="Disconnect" title="Disconnect" onClick={leave}>
              <Icon name="logout" />
            </button>
          </span>
        ) : (
          <span className="side">
            <button type="button" className="btn" onClick={() => setLoggingIn(true)}>
              Log in
            </button>
          </span>
        )}
      </header>
      <div className="body">
        <nav className="rail" aria-label="Main">
          <button type="button" className="mark" aria-label="Home" title="Home" aria-current={shown === "home" ? "page" : undefined} onClick={() => setPage("home")}>
            <Mark size={20} />
          </button>
          <button type="button" className="item" aria-label="Query" title="Query" aria-current={shown === "query" ? "page" : undefined} onClick={() => setPage("query")}>
            <Icon name="query" size={18} />
          </button>
          <button type="button" className="item" aria-label="Projects" title="Projects" aria-current={shown === "projects" ? "page" : undefined} onClick={() => setPage("projects")}>
            <Icon name="project" size={18} />
          </button>
          {session && (
            <>
              <button type="button" className="item" aria-label="Browse" title="Browse" aria-current={page === "browse" ? "page" : undefined} onClick={() => setPage("browse")}>
                <Icon name="db" size={18} />
              </button>
              <button type="button" className="item" aria-label="Settings" title="Settings" aria-current={page === "admin" ? "page" : undefined} onClick={() => setPage("admin")}>
                <Icon name="settings" size={18} />
              </button>
              <button type="button" className="item" aria-label="Logs" title="Logs" aria-current={page === "logs" ? "page" : undefined} onClick={() => setPage("logs")}>
                <Icon name="logs" size={18} />
              </button>
            </>
          )}
          <button type="button" className="item" aria-label="Guides" title="Guides" aria-current={shown === "guides" ? "page" : undefined} onClick={() => setPage("guides")}>
            <Icon name="book" size={18} />
          </button>
          <span className="bottom">{themeButton}</span>
        </nav>
        {shown === "home" && (
          <div className="page">
            <Home
              server={session && { client: session.client, user: session.user, address: session.address, perms }}
              projects={projects}
              openProject={project}
              onOpenProject={openProject}
              onProjects={showProjects}
              onLogIn={(server) => {
                setLoginServer(server);
                setLoggingIn(true);
              }}
              onQuery={(text) => openQuery(text, null)}
              onNewQuery={() => openQuery("", null)}
              onLogs={() => setPage("logs")}
              onGuide={(file) => (file ? openGuide(file) : setPage("guides"))}
              onBrowse={(database) => (database ? browse(database) : setPage("browse"))}
            />
          </div>
        )}
        {/* Query and Browse stay mounted, so they keep their state. */}
        {workbenches.map((key) => {
          const current = key === (projectId ?? "");
          const own = key ? projects?.find((p) => p.id === key) : undefined;
          // A project's workbench waits for the project to be read.
          if (key && !own) return null;
          return (
            <div key={key} className="page" hidden={shown !== "query" || !current}>
              <Workbench
                client={session?.client}
                project={own}
                onSwitchProject={openProject}
                onProjects={showProjects}
                onBrowse={(database, path) => browse(database, path)}
                open={open?.to === key ? open : undefined}
                canWrite={(database, path) => perms.canWrite(database, path)}
                onReveal={(ref) => {
                  const cut = ref.path.lastIndexOf("/");
                  browse(ref.database, cut < 0 ? "" : ref.path.slice(0, cut), ref.path.slice(cut + 1));
                }}
                onStatus={(s) => {
                  if (current) setStatus(s);
                }}
                onCursor={(c) => {
                  if (current) cursor.set(c);
                }}
                onLanguage={(label, pick) => {
                  // The same object when nothing changed, or each render would
                  // set it again.
                  if (current) setLanguage((was) => (was.label === label && was.pick === pick ? was : { label, pick }));
                }}
                onDisconnected={() => setConnected(false)}
              />
            </div>
          );
        })}
        {shown === "projects" && (
          <div className="page">
            <ProjectsPage open={projectId} create={creating} onCreating={() => setCreating(0)} onOpen={openProject} onClose={closeProject} onDeleted={projectDeleted} />
          </div>
        )}
        {session && browsed && (
          <div className="page" hidden={page !== "browse"}>
            <Browse
              client={session.client}
              perms={perms}
              onQuery={openQuery}
              onEdit={(edit) => {
                setOpen((o) => ({ edit, context: null, n: (o?.n ?? 0) + 1, to: projectId ?? "" }));
                setPage("query");
              }}
              onTransform={(context) => {
                setOpen((o) => ({ stylesheet: true, context, n: (o?.n ?? 0) + 1, to: projectId ?? "" }));
                setPage("query");
              }}
              onContext={(context) => {
                setOpen((o) => ({ context, n: (o?.n ?? 0) + 1, to: projectId ?? "" }));
                setPage("query");
              }}
              goto={goto}
              onLocation={setBrowseAt}
              project={project}
              onOpenFile={(file) => {
                setOpen((o) => ({ file, context: null, n: (o?.n ?? 0) + 1, to: projectId ?? "" }));
                setPage("query");
              }}
            />
          </div>
        )}
        {session && page === "logs" && (
          <div className="page">
            <Logs client={session.client} canReadServer={perms.isAdmin()} onQuery={openQuery} />
          </div>
        )}
        {read && (
          <div className="page" hidden={shown !== "guides"}>
            <Guides goto={guide} onQuery={openQuery} onPage={setGuideAt} />
          </div>
        )}
        {session && page === "admin" && (
          <div className="page">
            <Admin
              client={session.client}
              session={session}
              perms={perms}
              theme={theme}
              onTheme={setTheme}
              onChanged={reloadPermissions}
              onLogOut={leave}
            />
          </div>
        )}
      </div>
      <footer className="statusline">
        {session ? (
          <>
            <span className={connected ? "dot" : "dot off"} style={{ "--server": session.color } as CSSProperties} aria-hidden="true" />
            <span className="first">{connected ? "Connected" : "Disconnected"}</span>
            <span>
              {session.name} · {session.user}
            </span>
          </>
        ) : (
          <>
            <span className="dot off" aria-hidden="true" />
            <span className="first">Not logged in</span>
          </>
        )}
        <span role="status">{status}</span>
        {shown === "query" && (
          <>
            {language.pick ? (
              <span className="right">
                <Select variant="quiet" label="Language" value={language.pick.value} options={TAB_LANGUAGES} onChange={(v) => language.pick?.set(v)} />
              </span>
            ) : (
              <span className="right">{language.label}</span>
            )}
            <CursorPosition />
          </>
        )}
      </footer>
    </div>
    </>
  );
}
