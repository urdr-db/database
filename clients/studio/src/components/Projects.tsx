// Projects in the query workbench (work package ST-13, decision
// `studio-projects`). The workbench shows one project at a time: its
// folders and XQuery, XPath, XML and XSLT files, kept in the browser or
// in a folder on disk (which may need allowing again after a reload). A
// click opens a file in a tab; right-click, or the panel head's buttons,
// make, rename and delete folders and files. The head names the open
// project with its icon and colour and switches to another; with none
// open, the panel offers to create or open one. The Projects page lists
// them all. A folder, or the whole project, can be published to a
// collection (MOD-03, components/Publish).
import { useEffect, useRef, useState, type CSSProperties, type MouseEvent, type ReactNode, type RefObject } from "react";
import type { Client, Listing } from "@urdr/client";
import { createPortal } from "react-dom";
import { ConfirmDialog, FormDialog, NameDialog } from "./Dialog";
import { FieldRow } from "./Form";
import { Icon, type IconName } from "./Icon";
import { hoverItem, leaveMenu, menuKey, useContextMenu } from "./Menu";
import { HeadButton } from "./PanelHead";
import { iconFor, NameAndKind, useNewName } from "./NewKind";
import { Select } from "./Select";
import { PublishDialog, PublishTargetDialog, targetPlace } from "./Publish";
import { below, useDismiss } from "../lib/dismiss";
import { EDIT_LIMIT } from "../editor/documentEditor";
import { FolderAccessError, foldersSupported } from "../lib/folderStore";
import {
  badName,
  type FileLink,
  createFile,
  createFolder,
  EXTENSION,
  KIND_NAME,
  fileKind,
  allowFolder,
  join,
  listEntries,
  listProjects,
  move,
  nameOf,
  onProjects,
  parentOf,
  PROJECT_COLOURS,
  PROJECT_ICONS,
  remove,
  addBookmark,
  removeBookmark,
  removeTarget,
  sameBookmark,
  setLink,
  updateProject,
  starterFor,
  tree,
  type FileKind,
  type NewKind,
  type FileRef,
  type FileInfo,
  type Project,
  type ProjectIcon,
  type TreeNode,
  type Bookmark,
  type PublishTarget,
} from "../lib/projects";


const ICON_NAMES: Record<ProjectIcon, string> = {
  book: "Book",
  scroll: "Scroll",
  letter: "Letter",
  map: "Map",
  seal: "Seal",
  quill: "Quill",
  globe: "Globe",
  flask: "Flask",
  tree: "Tree",
  star: "Star",
  flag: "Flag",
  archive: "Archive",
  anchor: "Anchor",
  compass: "Compass",
  music: "Music",
  crown: "Crown",
};

const OPEN_KEY = "urdr-studio.projects-open";

/** Where a new project keeps its files. */
export type ProjectPlace = "browser" | "folder";

/** The projects, kept current as any of them changes. */
export function useProjects(): { projects?: Project[]; error?: string } {
  const [projects, setProjects] = useState<Project[]>();
  const [error, setError] = useState<string>();
  useEffect(() => {
    const load = () =>
      listProjects().then(
        (list) => {
          setProjects(list);
          setError(undefined);
        },
        (e: unknown) => setError(`Projects are not available in this browser: ${e instanceof Error ? e.message : String(e)}`),
      );
    void load();
    return onProjects(() => void load());
  }, []);
  return { projects, error };
}

/** A project's icon on its colour. */
export function ProjectMark({ project, size = 16 }: { project: Pick<Project, "icon" | "color">; size?: number }) {
  return (
    <span className="project-mark" style={{ "--project": project.color, width: size + 8, height: size + 8 } as CSSProperties} aria-hidden="true">
      <Icon name={project.icon as IconName} size={size} />
    </span>
  );
}

/** Asks for a project's name, icon and colour. */
export function ProjectDialog({
  title,
  action,
  initial,
  askPlace,
  onSubmit,
  onClose,
}: {
  title: string;
  action: string;
  initial: Pick<Project, "name" | "icon" | "color" | "httpSchemas">;
  /** A new project: asks whether it is kept in this browser or in a
   * folder on the computer, where folders can be opened. */
  askPlace?: boolean;
  onSubmit(v: Pick<Project, "name" | "icon" | "color" | "httpSchemas"> & { place: ProjectPlace }): Promise<void>;
  onClose(): void;
}) {
  // A folder on the computer is preferred, where the browser can open one.
  const [place, setPlace] = useState<ProjectPlace>(() => (foldersSupported() ? "folder" : "browser"));
  const [name, setName] = useState(initial.name);
  const [icon, setIcon] = useState(initial.icon);
  const [color, setColor] = useState(initial.color);
  const [http, setHttp] = useState(initial.httpSchemas === "allowed");
  // Shown once the user has answered the question; until then Studio asks.
  const answered = initial.httpSchemas !== undefined;
  const httpSchemas = answered ? (http ? "allowed" : "refused") : undefined;
  return (
    <FormDialog title={title} action={action} valid={!!name.trim()} onClose={onClose} onSubmit={() => onSubmit({ name: name.trim(), icon, color, httpSchemas, place })}>
      <label className="field">
        <span>Name</span>
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} required spellCheck={false} autoCapitalize="off" />
      </label>
      {askPlace && foldersSupported() && (
        <div className="field">
          <span id="project-place">Keep its files</span>
          <span className="segmented wide" role="radiogroup" aria-labelledby="project-place">
            <button type="button" role="radio" aria-checked={place === "folder"} onClick={() => setPlace("folder")}>
              <Icon name="folder" size={14} />
              A folder on this computer
            </button>
            <button type="button" role="radio" aria-checked={place === "browser"} onClick={() => setPlace("browser")}>
              <Icon name="globe" size={14} />
              This browser
            </button>
          </span>
          {place === "folder" && <span className="place-note">Choose an empty folder, or one that already holds your files, next.</span>}
        </div>
      )}
      <div className="field">
        <span id="project-icon">Icon</span>
        <div className="pick-grid fill rows-8" role="radiogroup" aria-labelledby="project-icon">
          {PROJECT_ICONS.map((i) => (
            <button
              key={i}
              type="button"
              role="radio"
              aria-checked={icon === i}
              aria-label={ICON_NAMES[i]}
              title={ICON_NAMES[i]}
              className="pick icon-pick"
              style={{ "--project": color } as CSSProperties}
              onClick={() => setIcon(i)}
            >
              <Icon name={i} size={18} />
            </button>
          ))}
        </div>
      </div>
      <div className="field">
        <span id="project-colour">Colour</span>
        <div className="pick-grid fill rows-8" role="radiogroup" aria-labelledby="project-colour">
          {PROJECT_COLOURS.map((c) => (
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
      {answered && (
        <label className="check" title="A schema downloaded over plain http can be read and changed on the way, and the server's copy is then used by everyone.">
          <input type="checkbox" checked={http} onChange={(e) => setHttp(e.target.checked)} />
          Download schemas over plain http (not protected against tampering)
        </label>
      )}
    </FormDialog>
  );
}

type Modal =
  | { kind: "new-file"; at: string; start?: NewKind }
  | { kind: "new-folder"; at: string }
  | { kind: "rename"; path: string; folder: boolean }
  | { kind: "delete"; path: string; folder: boolean }
  | { kind: "edit-project" }
  | { kind: "add-databases" }
  | { kind: "publish-target"; folder: string; then: boolean }
  | { kind: "publish"; folder: string };

export interface ProjectTreeProps {
  /** The open project, or none. */
  project?: Project;
  /** The file of the active tab, marked in the tree. */
  active?: FileRef;
  onOpen(ref: FileRef): void;
  /** A file or folder moved, so tabs of the files in it follow. */
  onMoved(project: string, from: string, to: string): void;
  /** A file or folder was deleted. */
  onDeleted(project: string, path: string): void;
  /** Opens another project, or closes this one (undefined). */
  onSwitch(id: string | undefined): void;
  /** Goes to the Projects page, to create (`create`) or manage projects. */
  onProjects(create?: boolean): void;
  /** Opens a bookmarked document in a document tab; `binary` for a stored
   * XQuery or XPath file, which opens in a query tab. */
  onOpenDocument(database: string, path: string, binary?: boolean): void;
  /** The server, when logged in: database and collection bookmarks then
   * open, by their chevron, to list what is in them. */
  client?: Client;
  /** Shows a bookmarked database or collection in Browse. */
  onBrowse(database: string, path: string): void;
  /** Saves an XML or XSLT file to the database, to its link or a new place. */
  onSaveToDatabase(ref: FileRef): void;
  /** Shows what was done on the status line. */
  onStatus?(text: string): void;
}

function readOpen(): Set<string> {
  try {
    const v = JSON.parse(localStorage.getItem(OPEN_KEY) ?? "[]") as unknown;
    return new Set(Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

/** The open project's parts of the workbench's explorer, each shown as a
 * section of it: the project's name, which switches projects, with New
 * file and New folder; its files; its bookmarks to the database; and the
 * dialogs and menus they open. */
export interface ProjectParts {
  /** The head of the files' section: the project switcher. */
  title?: ReactNode;
  tools?: ReactNode;
  files: ReactNode;
  /** The bookmarks, while a project is open. */
  bookmarks?: ReactNode;
  /** The head of the bookmarks' section: Add databases, when logged in. */
  bookmarkTools?: ReactNode;
  overlays: ReactNode;
  /** Asks for a new file of the open project, of `kind` to start with, in
   * the folder selected in the tree. */
  newFile?(kind: NewKind): void;
  /** The stored document a file of the open project is linked to. */
  linkOf?(path: string): FileLink | undefined;
}

export function useProjectTree({ project, active, onOpen, onMoved, onDeleted, onSwitch, onProjects: onManage, onOpenDocument, onBrowse, onSaveToDatabase, onStatus, client }: ProjectTreeProps): ProjectParts {
  const [files, setFiles] = useState<FileInfo[]>([]);
  const [folders, setFolders] = useState<string[]>([]);
  /** Where its folders are published (MOD-03). */
  const [targets, setTargets] = useState<PublishTarget[]>([]);
  /** Why the files cannot be listed: the folder needs allowing, or failed. */
  const [blocked, setBlocked] = useState<{ access: boolean; text: string }>();
  const [open, setOpen] = useState(readOpen);
  const [at, setAt] = useState("");
  const [modal, setModal] = useState<Modal>();
  const [switching, setSwitching] = useState(false);
  /** Bookmarked places, and places in them, opened by their chevron. */
  const [openPlaces, setOpenPlaces] = useState<Set<string>>(() => new Set());
  const togglePlace = (k: string) =>
    setOpenPlaces((o) => {
      const n = new Set(o);
      if (!n.delete(k)) n.add(k);
      return n;
    });
  const switchButton = useRef<HTMLButtonElement>(null);
  const menu = useContextMenu();
  const id = project?.id;

  const projectRef = useRef(project);
  projectRef.current = project;
  const inFolder = !!project?.folder;
  useEffect(() => {
    setAt("");
    setBlocked(undefined);
    if (!id) {
      setFiles([]);
      setFolders([]);
      setTargets([]);
      return;
    }
    let live = true;
    const load = () => {
      const p = projectRef.current;
      if (!p) return;
      listEntries(p).then(
        (e) => {
          if (!live) return;
          setFiles(e.files);
          setFolders(e.folders);
          setTargets(e.targets);
          setBlocked(undefined);
        },
        (e: unknown) => {
          if (!live) return;
          setFiles([]);
          setFolders([]);
          setTargets([]);
          setBlocked({ access: e instanceof FolderAccessError, text: e instanceof Error ? e.message : String(e) });
        },
      );
    };
    load();
    const off = onProjects(load);
    // Other programs change a folder on disk; look again on coming back.
    if (inFolder) window.addEventListener("focus", load);
    return () => {
      live = false;
      off();
      window.removeEventListener("focus", load);
    };
  }, [id, inFolder]);

  const key = (path: string) => `${id}\n${path}`;
  const toggle = (path: string, to?: boolean) =>
    setOpen((o) => {
      const next = new Set(o);
      if (to ?? !next.has(key(path))) next.add(key(path));
      else next.delete(key(path));
      localStorage.setItem(OPEN_KEY, JSON.stringify([...next]));
      return next;
    });

  if (!project) {
    return {
      overlays: null,
      files: (
        <div className="empty project-empty">
          <span>No project is open. A project keeps your own XQuery, XPath and XML files in this browser, apart from the database.</span>
          <span className="buttons">
            <button type="button" className="btn primary" onClick={() => onManage(true)}>
              <Icon name="project" badge="plus" size={14} />
              New project
            </button>
            <button type="button" className="btn" onClick={() => onManage()}>
              Open a project
            </button>
          </span>
        </div>
      ),
    };
  }

  const links = new Map(files.flatMap((f) => (f.link ? [[f.path, f.link] as const] : [])));
  const fileMenu = (path: string) => {
    const ref = { project: project.id, path };
    const link = links.get(path);
    return [
      { label: "Open", onSelect: () => onOpen(ref) },
      { label: link ? "Update the database copy" : "Copy to database…", hint: link ? `${link.database}/${link.path}` : undefined, onSelect: () => onSaveToDatabase(ref) },
      link && { label: "Unlink from the database", onSelect: () => void setLink(ref, undefined) },
    ];
  };

  const targetOf = (folder: string) => targets.find((t) => t.folder === folder);
  /** Publishing a folder, or the whole project (""), to a collection;
   * offered while logged in. */
  const publishMenu = (folder: string) => {
    if (!client) return [];
    const t = targetOf(folder);
    if (!t) return ["-" as const, { label: "Publish to a collection…", onSelect: () => setModal({ kind: "publish-target", folder, then: true }) }];
    return [
      "-" as const,
      { label: "Publish", hint: targetPlace(t), onSelect: () => setModal({ kind: "publish", folder }) },
      { label: "Change where it is published…", onSelect: () => setModal({ kind: "publish-target", folder, then: false }) },
      { label: "Stop publishing", onSelect: () => void removeTarget(project.id, folder) },
    ];
  };

  const placeMenu = (path: string) => [
    { label: "New file…", onSelect: () => setModal({ kind: "new-file", at: path }) },
    { label: "New folder…", onSelect: () => setModal({ kind: "new-folder", at: path }) },
    ...publishMenu(path),
  ];

  const node = (n: TreeNode, depth: number) => {
    const isOpen = open.has(key(n.path));
    const current = n.folder ? at === n.path : active?.project === project.id && active.path === n.path;
    return (
      <div key={n.path} role="treeitem" aria-expanded={n.folder ? isOpen : undefined} aria-selected={current}>
        <button
          type="button"
          className="row"
          aria-current={current ? "true" : undefined}
          style={{ paddingLeft: 8 + depth * 14 }}
          title={n.path}
          onClick={() => {
            if (n.folder) {
              setAt(n.path);
              toggle(n.path);
            } else {
              setAt(parentOf(n.path));
              onOpen({ project: project.id, path: n.path });
            }
          }}
          onContextMenu={(e) =>
            menu.open(e, n.name, [
              ...(n.folder ? placeMenu(n.path) : fileMenu(n.path)),
              "-",
              { label: "Rename…", onSelect: () => setModal({ kind: "rename", path: n.path, folder: n.folder }) },
              { label: "Copy path", hint: n.path, onSelect: () => void navigator.clipboard?.writeText(n.path) },
              { label: "Delete…", onSelect: () => setModal({ kind: "delete", path: n.path, folder: n.folder }) },
            ])
          }
        >
          <span className="chev" aria-hidden="true">
            {n.folder && <Icon name={isOpen ? "chevd" : "chev"} size={12} />}
          </span>
          <Icon name={n.folder ? "folder" : iconFor(fileKind(n.path))} size={15} />
          <span className="name">{n.name}</span>
          {n.folder && targetOf(n.path) && (
            <span className="link-mark" title={`Published to ${targetPlace(targetOf(n.path)!)}`} aria-label="Published to a collection">
              <Icon name="upload" size={13} />
            </span>
          )}
          {!n.folder && links.get(n.path) && (
            <span className="link-mark" title={`Linked to ${links.get(n.path)!.database} / ${links.get(n.path)!.path}`} aria-label="Linked to the database">
              <Icon name="db" badge="link" size={13} />
            </span>
          )}
        </button>
        {n.folder && isOpen && n.children.length > 0 && <div role="group">{n.children.map((c) => node(c, depth + 1))}</div>}
      </div>
    );
  };

  const children = tree(folders, files);
  const where = project.folder ? `the folder ${project.folder.name} on disk` : "this browser";

  return {
    linkOf: (path) => links.get(path),
    newFile: (start) => setModal({ kind: "new-file", at, start }),
    title: (
        <span style={{ position: "relative", minWidth: 0, display: "flex" }}>
          <button
            ref={switchButton}
            type="button"
            className="project-switch"
            aria-label={`Project ${project.name}`}
            aria-expanded={switching}
            title="Switch project"
            onClick={() => setSwitching((s) => !s)}
            onContextMenu={(e) =>
              menu.open(e, project.name, [
                { label: "New file…", onSelect: () => setModal({ kind: "new-file", at: "" }) },
                { label: "New folder…", onSelect: () => setModal({ kind: "new-folder", at: "" }) },
                ...publishMenu(""),
                "-",
                { label: "Edit project…", hint: "Name, icon, colour", onSelect: () => setModal({ kind: "edit-project" }) },
                { label: "Close project", onSelect: () => onSwitch(undefined) },
                { label: "All projects…", onSelect: () => onManage() },
              ])
            }
          >
            <ProjectMark project={project} size={14} />
            <span className="name">{project.name}</span>
            <Icon name="chevd" size={12} />
          </button>
          {switching && (
            <Switcher
              trigger={switchButton}
              current={project.id}
              onPick={(pick) => {
                setSwitching(false);
                if (pick === "manage") onManage();
                else if (pick === "edit") setModal({ kind: "edit-project" });
                else if (pick === "close") onSwitch(undefined);
                else if (pick) onSwitch(pick);
              }}
            />
          )}
        </span>
    ),
    tools: (
      <>
          <HeadButton label="New file" icon="file" badge="plus" title="New file" onClick={() => setModal({ kind: "new-file", at })} />
          <HeadButton label="New folder" icon="folder" badge="plus" title="New folder" onClick={() => setModal({ kind: "new-folder", at })} />
      </>
    ),
    files: (
      <div
        role="tree"
        aria-label="Project files"
        className="project-tree"
        onContextMenu={(e) => e.target === e.currentTarget && menu.open(e, project.name, placeMenu(""))}
      >
        {blocked ? (
          <div className="empty project-blocked">
            <span>{blocked.text}</span>
            {blocked.access && project.folder && (
              <button
                type="button"
                className="btn"
                onClick={() =>
                  void allowFolder(project).then(
                    (ok) => !ok && setBlocked({ access: true, text: `Studio was not allowed to open ${project.folder!.name}.` }),
                    () => {},
                  )
                }
              >
                Allow access to {project.folder.name}
              </button>
            )}
          </div>
        ) : children.length > 0 ? (
          children.map((c) => node(c, 0))
        ) : (
          <div className="empty">No files yet. Add one with New file.</div>
        )}
      </div>
    ),
    bookmarks:
      project.bookmarks.length === 0 ? (
        <div className="empty project-empty">
          <span>Add the databases this project works with, to keep them at hand here. A collection or document is added from its right-click menu in Browse.</span>
          {client && (
            <span>
              {/* A link in the sentence, marked by its colour alone. */}
              <button type="button" className="btn link inline" onClick={() => setModal({ kind: "add-databases" })}>
                Add databases…
              </button>
            </span>
          )}
        </div>
      ) : (
          <div role="list" aria-label="Bookmarks" className="bookmarks">
            {project.bookmarks.map((b) => {
              const k = placeKey(b.database, b.path);
              const opens = !!client && b.kind !== "document";
              const isOpen = opens && openPlaces.has(k);
              return (
                <div key={`${b.kind}\n${b.database}\n${b.path}`} role="listitem" className="place">
                  <button
                    type="button"
                    className="row"
                    title={b.path ? `${b.database} / ${b.path}` : b.database}
                    onClick={() => (b.kind === "document" ? onOpenDocument(b.database, b.path) : onBrowse(b.database, b.path))}
                    onContextMenu={(e) =>
                      menu.open(e, bookmarkName(b), [
                        { label: b.kind === "document" ? "Open" : "Show in Browse", onSelect: () => (b.kind === "document" ? onOpenDocument(b.database, b.path) : onBrowse(b.database, b.path)) },
                        opens && { label: isOpen ? "Hide what is in it" : "Show what is in it", onSelect: () => togglePlace(k) },
                        "-",
                        { label: "Remove from project", onSelect: () => void removeBookmark(project.id, b) },
                      ])
                    }
                  >
                    <span className="chev" aria-hidden="true" />
                    <Icon name={b.kind === "database" ? "db" : b.kind === "collection" ? "folder" : "xml"} size={15} />
                    <span className="name">{bookmarkName(b)}</span>
                    <span className="meta">{b.kind === "database" ? "" : b.database}</span>
                  </button>
                  {opens && <PlaceToggle name={bookmarkName(b)} open={isOpen} depth={0} onToggle={() => togglePlace(k)} />}
                  {isOpen && (
                    <PlaceList
                      client={client!}
                      database={b.database}
                      path={b.path}
                      depth={1}
                      openPlaces={openPlaces}
                      onToggle={togglePlace}
                      onOpenDocument={onOpenDocument}
                      onBrowse={onBrowse}
                      onMenu={menu.open}
                    />
                  )}
                </div>
              );
            })}
          </div>
      ),
    bookmarkTools: client && <HeadButton label="Add databases" icon="db" badge="plus" title="Add databases to the project" onClick={() => setModal({ kind: "add-databases" })} />,
    overlays: (
      <>
      {menu.menu}
      {modal?.kind === "edit-project" && (
        <ProjectDialog title="Edit project" action="Save" initial={project} onClose={() => setModal(undefined)} onSubmit={(v) => updateProject(project.id, v)} />
      )}
      {modal?.kind === "add-databases" && client && <DatabasesDialog client={client} project={project} onClose={() => setModal(undefined)} />}
      {modal?.kind === "publish-target" && client && (
        <PublishTargetDialog
          client={client}
          project={project}
          folder={modal.folder}
          current={targetOf(modal.folder)}
          onClose={() => setModal(undefined)}
          // A new target publishes next; the dialog closes after this.
          onSaved={() => modal.then && setTimeout(() => setModal({ kind: "publish", folder: modal.folder }))}
        />
      )}
      {modal?.kind === "publish" && client && targetOf(modal.folder) && (
        <PublishDialog
          key={modal.folder}
          client={client}
          project={project}
          target={targetOf(modal.folder)!}
          onClose={() => setModal(undefined)}
          onPublished={(text) => onStatus?.(text)}
        />
      )}
      {modal?.kind === "new-file" && (
        <NewFileDialog
          project={project}
          at={modal.at}
          kind={modal.start}
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            const ref = { project: project.id, path: join(modal.at, name) };
            await createFile(ref, starterFor(name));
            for (let p = parentOf(ref.path); p; p = parentOf(p)) toggle(p, true);
            onOpen(ref);
          }}
        />
      )}
      {modal?.kind === "new-folder" && (
        <NameDialog
          title="New folder"
          label={`In ${modal.at ? `${project.name} / ${modal.at}` : project.name}`}
          action="Create"
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            const wrong = badName(name);
            if (wrong) throw new Error(wrong);
            const path = join(modal.at, name);
            await createFolder(project.id, path);
            if (modal.at) toggle(modal.at, true);
            setAt(path);
          }}
        />
      )}
      {modal?.kind === "rename" && (
        <NameDialog
          title={modal.folder ? "Rename folder" : "Rename file"}
          label="Name"
          action="Rename"
          initial={nameOf(modal.path)}
          note={(name) => {
            // The kind follows the extension (decision ST-D25).
            if (modal.folder || !name) return undefined;
            const from = fileKind(modal.path);
            const to = fileKind(name);
            return from === to ? undefined : `Studio will open it as ${KIND_NAME[to]}, not ${KIND_NAME[from]}: a file's kind follows its extension. Its text stays as it is.`;
          }}
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            const wrong = badName(name);
            if (wrong) throw new Error(wrong);
            const to = join(parentOf(modal.path), name);
            await move(project.id, modal.path, to);
            onMoved(project.id, modal.path, to);
          }}
        />
      )}
      {modal?.kind === "delete" && (
        <ConfirmDialog
          title={`Delete ${nameOf(modal.path)}?`}
          action={modal.folder ? "Delete folder" : "Delete file"}
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await remove(project.id, modal.path);
            onDeleted(project.id, modal.path);
          }}
        >
          {modal.folder ? "The folder and everything in it are" : "The file is"} deleted from {where}. Nothing in any database changes.
        </ConfirmDialog>
      )}
      </>
    ),
  };
}

/** Picks which of the server's databases a project lists in its "In the
 * database" section: ticked ones are added, unticked ones removed. Its
 * collection and document bookmarks stay as they are. */
function DatabasesDialog({ client, project, onClose }: { client: Client; project: Project; onClose(): void }) {
  const had = new Set(project.bookmarks.filter((b) => b.kind === "database").map((b) => b.database));
  const [all, setAll] = useState<string[]>();
  const [failed, setFailed] = useState<string>();
  const [picked, setPicked] = useState(had);
  useEffect(() => {
    client.listDatabases().then(
      (d) => setAll([...new Set([...d, ...had])].sort((a, b) => a.localeCompare(b))),
      (e: unknown) => setFailed(e instanceof Error ? e.message : String(e)),
    );
    // Read once, when the dialog opens.
  }, [client]);
  const flip = (d: string) =>
    setPicked((p) => {
      const n = new Set(p);
      if (!n.delete(d)) n.add(d);
      return n;
    });
  return (
    <FormDialog
      title={`Databases in ${project.name}`}
      lead="The databases you tick are listed in the project, to browse and open their documents from the workbench. Nothing in any database changes."
      action="Save"
      valid={!!all}
      onClose={onClose}
      onSubmit={async () => {
        for (const d of all ?? []) {
          const b: Bookmark = { kind: "database", database: d, path: "" };
          if (picked.has(d) && !had.has(d)) await addBookmark(project.id, b);
          if (!picked.has(d) && had.has(d)) await removeBookmark(project.id, b);
        }
      }}
    >
      {failed ? (
        <div className="notice error">{failed}</div>
      ) : !all ? (
        <div className="empty">Reading the databases…</div>
      ) : all.length === 0 ? (
        <div className="empty">The server has no database you can read.</div>
      ) : (
        <div className="check-list" role="group" aria-label="Databases">
          {all.map((d) => (
            <label key={d} className="check">
              <input type="checkbox" checked={picked.has(d)} onChange={() => flip(d)} />
              {d}
            </label>
          ))}
        </div>
      )}
    </FormDialog>
  );
}

/** Adds a database, collection or document to a project the user picks,
 * the open one first. */
export function AddToProjectDialog({ place, open, onClose, onAdded }: { place: Bookmark; open?: string; onClose(): void; onAdded(project: Project): void }) {
  const { projects } = useProjects();
  const [chosen, setChosen] = useState<string>();
  const id = chosen ?? (projects?.some((p) => p.id === open) ? open : projects?.[0]?.id);
  const target = projects?.find((p) => p.id === id);
  const already = !!target?.bookmarks.some((b) => sameBookmark(b, place));
  return (
    <FormDialog
      title={`Add ${bookmarkName(place)} to a project`}
      lead={`The project lists the ${place.kind} in its "In the database" section, to open it from the workbench. Nothing in the database changes.`}
      action="Add"
      valid={!!target && !already}
      onClose={onClose}
      onSubmit={async () => {
        if (!target) return;
        await addBookmark(target.id, place);
        onAdded(target);
      }}
    >
      {projects?.length === 0 ? (
        <div className="empty">There is no project yet. Make one on the Projects page first.</div>
      ) : (
        <label className="field">
          <span>Project</span>
          <Select label="Project" value={id ?? ""} options={(projects ?? []).map((p) => ({ value: p.id, label: p.name }))} onChange={setChosen} />
        </label>
      )}
      {already && <div className="dialog-note">{target!.name} lists it already.</div>}
    </FormDialog>
  );
}

/** The list under the project's name: the other projects, then Close and
 * All projects. */
function Switcher({ trigger, current, onPick }: { trigger: RefObject<HTMLButtonElement | null>; current: string; onPick(pick: string | undefined): void }) {
  const { projects } = useProjects();
  const box = useRef<HTMLDivElement>(null);
  useDismiss([box, trigger], () => onPick(undefined));
  const [at] = useState(() => (trigger.current ? below(trigger.current, 6, 240) : { left: 0, top: 0, width: 240 }));
  // Opened, nothing is highlighted until the pointer or a key moves; the
  // open project is marked by its check alone.
  useEffect(() => {
    box.current?.focus();
  }, []);
  return createPortal(
    <div
      ref={box}
      className="menu"
      role="menu"
      aria-label="Switch project"
      tabIndex={-1}
      style={{ left: at.left, top: at.top, minWidth: at.width }}
      onMouseLeave={leaveMenu}
      onKeyDown={(e) => {
        if (menuKey(e.currentTarget, e)) return;
        if (e.key === "Escape" || e.key === "Tab") onPick(undefined);
      }}
    >
      {projects?.map((p) => (
        <button key={p.id} type="button" role="menuitem" tabIndex={-1} className="menu-item" aria-current={p.id === current || undefined} onMouseMove={hoverItem} onClick={() => onPick(p.id)}>
          <ProjectMark project={p} size={12} />
          <span className="text">{p.name}</span>
          {p.id === current && <Icon name="check" size={14} />}
        </button>
      ))}
      <div className="sep" role="separator" />
      <button type="button" role="menuitem" tabIndex={-1} className="menu-item" onMouseMove={hoverItem} onClick={() => onPick("edit")}>
        <span className="text">Edit project…</span>
      </button>
      <button type="button" role="menuitem" tabIndex={-1} className="menu-item" onMouseMove={hoverItem} onClick={() => onPick("close")}>
        <span className="text">Close project</span>
      </button>
      <button type="button" role="menuitem" tabIndex={-1} className="menu-item" onMouseMove={hoverItem} onClick={() => onPick("manage")}>
        <span className="text">All projects…</span>
      </button>
    </div>,
    document.body,
  );
}

function placeKey(database: string, path: string): string {
  return `${database}\n${path}`;
}

/** How many documents a place lists in the panel; Browse shows the rest. */
const PLACE_LIMIT = 200;

/** The chevron that opens a bookmarked database or collection, or a
 * collection in one, over its row's chevron space. */
function PlaceToggle({ name, open, depth, onToggle }: { name: string; open: boolean; depth: number; onToggle(): void }) {
  return (
    <button
      type="button"
      className="place-toggle"
      aria-label={open ? `Hide what is in ${name}` : `Show what is in ${name}`}
      aria-expanded={open}
      style={{ left: 8 + depth * 14 }}
      onClick={onToggle}
    >
      <Icon name={open ? "chevd" : "chev"} size={12} />
    </button>
  );
}

/** What is in a database or collection, read live when it opens (ST-D19):
 * its collections, which open the same way, then its documents, which
 * open in tabs. Nothing is kept in the project. */
function PlaceList({
  client,
  database,
  path,
  depth,
  openPlaces,
  onToggle,
  onOpenDocument,
  onBrowse,
  onMenu,
}: {
  client: Client;
  database: string;
  path: string;
  depth: number;
  openPlaces: Set<string>;
  onToggle(key: string): void;
  onOpenDocument(database: string, path: string, binary?: boolean): void;
  onBrowse(database: string, path: string): void;
  onMenu(e: MouseEvent, label: string, items: Parameters<ReturnType<typeof useContextMenu>["open"]>[2]): void;
}) {
  const [listing, setListing] = useState<Listing | { error: string }>();
  useEffect(() => {
    let live = true;
    setListing(undefined);
    client.listCollection(database, path).then(
      (l) => live && setListing(l),
      (e: unknown) => live && setListing({ error: e instanceof Error ? e.message : String(e) }),
    );
    return () => {
      live = false;
    };
  }, [client, database, path]);
  const indent = { paddingLeft: 8 + depth * 14 };
  if (!listing) {
    return (
      <div className="empty place-note" style={indent}>
        Reading…
      </div>
    );
  }
  if ("error" in listing) {
    return (
      <div className="empty error place-note" style={indent}>
        {listing.error}
      </div>
    );
  }
  const where = path ? `${database} / ${path}` : database;
  const shown = listing.resources.slice(0, PLACE_LIMIT);
  return (
    <div role="group" aria-label={`In ${where}`}>
      {listing.collections.length === 0 && listing.resources.length === 0 && (
        <div className="empty place-note" style={indent}>
          Nothing in it yet.
        </div>
      )}
      {listing.collections.map((c) => {
        const k = placeKey(database, c);
        const isOpen = openPlaces.has(k);
        return (
          <div key={c} className="place">
            <button
              type="button"
              className="row"
              style={indent}
              title={`${database} / ${c}`}
              onClick={() => onBrowse(database, c)}
              onContextMenu={(e) =>
                onMenu(e, nameOf(c), [
                  { label: "Show in Browse", onSelect: () => onBrowse(database, c) },
                  { label: isOpen ? "Hide what is in it" : "Show what is in it", onSelect: () => onToggle(k) },
                  { label: "Copy path", hint: c, onSelect: () => void navigator.clipboard?.writeText(c) },
                ])
              }
            >
              <span className="chev" aria-hidden="true" />
              <Icon name="folder" size={15} />
              <span className="name">{nameOf(c)}</span>
            </button>
            <PlaceToggle name={nameOf(c)} open={isOpen} depth={depth} onToggle={() => onToggle(k)} />
            {isOpen && (
              <PlaceList
                client={client}
                database={database}
                path={c}
                depth={depth + 1}
                openPlaces={openPlaces}
                onToggle={onToggle}
                onOpenDocument={onOpenDocument}
                onBrowse={onBrowse}
                onMenu={onMenu}
              />
            )}
          </div>
        );
      })}
      {shown.map((r) => {
        const full = path ? `${path}/${r.name}` : r.name;
        const query = r.kind === "binary" && (fileKind(r.name) === "xquery" || fileKind(r.name) === "xpath");
        // XML documents and stored query files open in tabs; anything
        // else, or anything too big to edit, shows in Browse.
        const opens = (r.kind === "xml" || query) && r.size <= EDIT_LIMIT;
        const open = () => (opens ? onOpenDocument(database, full, query || undefined) : onBrowse(database, path));
        return (
          <button
            key={r.name}
            type="button"
            className="row"
            style={indent}
            title={`${database} / ${full}`}
            onClick={open}
            onContextMenu={(e) =>
              onMenu(e, r.name, [
                opens && { label: "Open", onSelect: open },
                { label: "Show in Browse", onSelect: () => onBrowse(database, path) },
                { label: "Copy path", hint: full, onSelect: () => void navigator.clipboard?.writeText(full) },
              ])
            }
          >
            <span className="chev" aria-hidden="true" />
            <Icon name={r.kind === "xml" ? "xml" : query ? "query" : "file"} size={15} />
            <span className="name">{r.name}</span>
          </button>
        );
      })}
      {listing.resources.length > shown.length && (
        <button type="button" className="row more" style={indent} onClick={() => onBrowse(database, path)}>
          <span className="chev" aria-hidden="true" />
          <span className="name">{listing.resources.length - shown.length} more, in Browse</span>
        </button>
      )}
    </div>
  );
}

function bookmarkName(b: Bookmark): string {
  return b.path ? nameOf(b.path) : b.database;
}

export { iconFor };

/** "Saved as" and the file's name, under the name field: a long name is
 * cut in the middle, so its end and extension stay in sight. */
export function SavedAs({ name }: { name: string }) {
  const dot = name.lastIndexOf(".");
  // The last few letters of the name stay with the extension.
  const cut = Math.max(0, (dot > 0 ? dot : name.length) - 6);
  return (
    <span className="saved-as" title={name}>
      Saved as{" "}
      <span className="mono name">
        <span className="start">{name.slice(0, cut)}</span>
        <span className="end">{name.slice(cut)}</span>
      </span>
    </span>
  );
}

export function NewFileDialog({
  project,
  at,
  kind = "xquery",
  onClose,
  onSubmit,
}: {
  project: Project;
  at: string;
  /** The kind picked to start with, such as the one the tab bar's + chose. */
  kind?: NewKind;
  onClose(): void;
  onSubmit(name: string): Promise<void>;
}) {
  const state = useNewName(kind);
  const { full } = state;
  return (
    <FormDialog
      title="New file"
      lead={
        // Where it goes: the project, as its mark shows it, and the folder.
        <span className="dialog-place">
          <ProjectMark project={project} size={12} />
          <span>{project.name}</span>
          {at && <span className="folder">/ {at}</span>}
        </span>
      }
      action="Create"
      valid={!!state.name.trim()}
      aside={full && <SavedAs name={full} />}
      onClose={onClose}
      onSubmit={async () => {
        const wrong = badName(full);
        if (wrong) throw new Error(wrong);
        await onSubmit(full);
      }}
    >
      <NameAndKind state={state} />
    </FormDialog>
  );
}

/** Saves an editor tab's text as a new file of the open project: a query
 * as .xq, a stylesheet as .xsl, a document by its own name, in the folder
 * picked. A name without an extension gets the tab's. */
export function SaveToProjectDialog({
  project,
  initial,
  kind,
  copy,
  onClose,
  onSubmit,
}: {
  project: Project;
  /** The tab's title, as the name to start from. */
  initial: string;
  /** What the tab holds. */
  kind: FileKind;
  /** A stored document's tab: a copy is kept, and opens in its own tab. */
  copy?: boolean;
  onClose(): void;
  onSubmit(ref: FileRef): Promise<void>;
}) {
  const [name, setName] = useState(initial);
  const [folder, setFolder] = useState("");
  const [folders, setFolders] = useState<string[]>([]);
  useEffect(() => {
    let live = true;
    void listEntries(project)
      .then(({ files, folders }) => {
        const all = new Set(folders);
        for (const f of files) for (let p = parentOf(f.path); p; p = parentOf(p)) all.add(p);
        if (live) setFolders([...all].sort());
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [project]);
  const full = name.trim() && !name.trim().includes(".") ? `${name.trim()}.${EXTENSION[kind]}` : name.trim();
  // A query kept as .xml, say, opens as XML from then on.
  const fits = (k: FileKind) => k === kind || (kind === "xquery" && k === "xpath");
  return (
    <FormDialog
      title="Save to project"
      lead={
        copy
          ? `A copy in ${project.name}, opened in a tab of its own. The stored document does not change.`
          : `A new file in ${project.name}. From then on the tab edits the file, and its changes are kept there.`
      }
      action="Save"
      valid={!!name.trim()}
      onClose={onClose}
      onSubmit={async () => {
        const wrong = badName(full);
        if (wrong) throw new Error(wrong);
        await onSubmit({ project: project.id, path: join(folder, full) });
      }}
    >
      <FieldRow>
        <label className="field">
          <span>Name</span>
          <input className="input" value={name} onChange={(e) => setName(e.target.value)} required spellCheck={false} autoCapitalize="off" />
        </label>
        {folders.length > 0 && (
          <label className="field">
            <span>Folder</span>
            <Select label="Folder" value={folder} options={[{ value: "", label: project.name }, ...folders.map((f) => ({ value: f, label: f }))]} onChange={setFolder} />
          </label>
        )}
      </FieldRow>
      {full && full !== name.trim() && <div className="dialog-note">Saved as <span className="mono">{full}</span></div>}
      {full && !fits(fileKind(full)) && (
        <div className="dialog-note">
          Studio will open it as {KIND_NAME[fileKind(full)]}, not {KIND_NAME[kind]}: a file's kind follows its extension.
        </div>
      )}
    </FormDialog>
  );
}
