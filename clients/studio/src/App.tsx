import { useEffect, useMemo, useState, type CSSProperties, type MouseEvent } from "react";
import type { DocumentRef } from "@urdr/client";
import { Icon } from "./components/Icon";
import { Mark } from "./components/Mark";
import { useContextMenu } from "./components/Menu";
import { Search, SEARCH_KEY, type Command } from "./components/Search";
import { textActions } from "./lib/editmenu";
import { nextTheme, useTheme } from "./lib/theme";
import type { Session } from "./lib/session";
import { loadPermissions, UNKNOWN, type Permissions } from "./lib/perms";
import { Admin } from "./screens/Admin";
import { Browse } from "./screens/Browse";
import { Connect } from "./screens/Connect";
import { Guides } from "./screens/Guides";
import { Home } from "./screens/Home";
import { Logs } from "./screens/Logs";
import { Workbench, type OpenRequest } from "./screens/Workbench";
import { ProjectsPage } from "./screens/ProjectsPage";
import { ProjectMark, useProjects } from "./components/Projects";
import { openProjectId, setOpenProjectId } from "./lib/projects";
import { forgetTabs } from "./lib/storage";

const THEME_ICON = { system: "monitor", light: "sun", dark: "moon" } as const;
const THEME_NAME = { system: "System", light: "Light", dark: "Dark" } as const;

export function App() {
  const [theme, setTheme] = useTheme();
  const [session, setSession] = useState<Session>();
  const [connected, setConnected] = useState(true);
  const [status, setStatus] = useState("Ready");
  const [cursor, setCursor] = useState("Ln 1, Col 1");
  const [language, setLanguage] = useState("XQuery 3.1");
  const [page, setPage] = useState<"home" | "query" | "projects" | "browse" | "admin" | "logs" | "guides">("home");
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
    setBrowsed(false);
    setPerms(UNKNOWN);
    if (session) void loadPermissions(session.client).then(setPerms);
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
    return [
      { label: "New query", words: "tab xquery", icon: "query", badge: "plus", run: () => openQuery("", null) },
      { label: "New stylesheet", words: "xslt transform tab", icon: "transform", badge: "plus", run: () => newStylesheet() },
      go("Go to Home", "home", "home"),
      go("Go to Query", "query", "query", "workbench editor"),
      go("Go to Projects", "projects", "project", "files folders own"),
      { label: "New project", words: "files folders", icon: "project", badge: "plus", run: () => showProjects(true) },
      go("Go to Browse", "browse", "db", "databases collections documents"),
      go("Go to Admin", "admin", "settings", "users roles backups indexes account password"),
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
          session?.client.close();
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

  if (!session) {
    return (
      <div style={{ display: "contents" }} onContextMenu={onContextMenu}>
        {fallbackMenu.menu}
        <Connect
          onConnected={(s) => {
            setSession(s);
            setPage("home");
            setConnected(true);
            setStatus("Ready");
          }}
        />
      </div>
    );
  }

  const leave = () => {
    session.client.close();
    setSession(undefined);
  };

  return (
    <div className="window" onContextMenu={onContextMenu}>
      {fallbackMenu.menu}
      <header className="titlebar">
        <span className="side">
          <span className="app">Urðr</span>
          <span className="server-dot" style={{ background: session.color }} title={session.name} aria-hidden="true" />
          <span className="address" title={session.name}>
            {session.address}
          </span>
          {project && (
            <button type="button" className="title-project" title="Open the Projects page" onClick={() => setPage("projects")}>
              <ProjectMark project={project} size={12} />
              <span>{project.name}</span>
            </button>
          )}
        </span>
        <Search client={session.client} commands={commands} onBrowse={browse} onGuide={openGuide} />
        <span className="side">
          <span className="user">{session.user}</span>
          <span className="avatar" aria-hidden="true">
            {session.user.slice(0, 2)}
          </span>
          <button type="button" className="btn ghost icon" aria-label="Disconnect" title="Disconnect" onClick={leave}>
            <Icon name="logout" />
          </button>
        </span>
      </header>
      <div className="body">
        <nav className="rail" aria-label="Main">
          <button type="button" className="mark" aria-label="Home" title="Home" aria-current={page === "home" ? "page" : undefined} onClick={() => setPage("home")}>
            <Mark size={20} />
          </button>
          <button type="button" className="item" aria-label="Query" title="Query" aria-current={page === "query" ? "page" : undefined} onClick={() => setPage("query")}>
            <Icon name="query" size={18} />
          </button>
          <button type="button" className="item" aria-label="Projects" title="Projects" aria-current={page === "projects" ? "page" : undefined} onClick={() => setPage("projects")}>
            <Icon name="project" size={18} />
          </button>
          <button type="button" className="item" aria-label="Browse" title="Browse" aria-current={page === "browse" ? "page" : undefined} onClick={() => setPage("browse")}>
            <Icon name="db" size={18} />
          </button>
          <button type="button" className="item" aria-label="Admin" title="Admin" aria-current={page === "admin" ? "page" : undefined} onClick={() => setPage("admin")}>
            <Icon name="settings" size={18} />
          </button>
          <button type="button" className="item" aria-label="Logs" title="Logs" aria-current={page === "logs" ? "page" : undefined} onClick={() => setPage("logs")}>
            <Icon name="logs" size={18} />
          </button>
          <button type="button" className="item" aria-label="Guides" title="Guides" aria-current={page === "guides" ? "page" : undefined} onClick={() => setPage("guides")}>
            <Icon name="book" size={18} />
          </button>
          <span className="bottom">{themeButton}</span>
        </nav>
        {page === "home" && (
          <div className="page">
            <Home
              client={session.client}
              user={session.user}
              address={session.address}
              roles={perms.roles}
              canCreateDatabase={perms.canCreateDatabase()}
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
            <div key={key} className="page" hidden={page !== "query" || !current}>
              <Workbench
                client={session.client}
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
                  if (current) setCursor(c);
                }}
                onLanguage={(l) => {
                  if (current) setLanguage(l);
                }}
                onDisconnected={() => setConnected(false)}
              />
            </div>
          );
        })}
        {page === "projects" && (
          <div className="page">
            <ProjectsPage open={projectId} create={creating} onCreating={() => setCreating(0)} onOpen={openProject} onDeleted={projectDeleted} />
          </div>
        )}
        {browsed && (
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
              project={project}
              onOpenFile={(file) => {
                setOpen((o) => ({ file, context: null, n: (o?.n ?? 0) + 1, to: projectId ?? "" }));
                setPage("query");
              }}
            />
          </div>
        )}
        {page === "logs" && (
          <div className="page">
            <Logs client={session.client} canReadServer={perms.isAdmin()} onQuery={openQuery} />
          </div>
        )}
        {read && (
          <div className="page" hidden={page !== "guides"}>
            <Guides goto={guide} onQuery={openQuery} />
          </div>
        )}
        {page === "admin" && (
          <div className="page">
            <Admin client={session.client} perms={perms} onChanged={reloadPermissions} />
          </div>
        )}
      </div>
      <footer className="statusline">
        <span className={connected ? "dot" : "dot off"} style={{ "--server": session.color } as CSSProperties} aria-hidden="true" />
        <span className="first">{connected ? "Connected" : "Disconnected"}</span>
        <span>
          {session.name} · {session.user}
        </span>
        <span role="status">{status}</span>
        {page === "query" && (
          <>
            <span className="right">{language}</span>
            <span>{cursor}</span>
          </>
        )}
      </footer>
    </div>
  );
}
