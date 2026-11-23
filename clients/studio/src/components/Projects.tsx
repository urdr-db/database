// The workbench's Projects panel (work package ST-13, decision
// `studio-projects`): the user's own projects, each a tree of folders and
// XQuery, XPath, XML and XSLT files kept in the browser. A click opens a
// file in a workbench tab; right-click, or the panel head's buttons, make,
// rename and delete projects, folders and files. Nothing here talks to
// the server.
import { useEffect, useState, type MouseEvent } from "react";
import { ConfirmDialog, FormDialog, NameDialog } from "./Dialog";
import { FieldRow } from "./Form";
import { Icon } from "./Icon";
import { useContextMenu } from "./Menu";
import { HeadButton, PanelHead } from "./PanelHead";
import { Select } from "./Select";
import {
  badName,
  createFile,
  createFolder,
  createProject,
  deleteProject,
  EXTENSION,
  fileKind,
  join,
  listFiles,
  listProjects,
  move,
  nameOf,
  onProjects,
  parentOf,
  remove,
  renameProject,
  starter,
  tree,
  type FileKind,
  type FileRef,
  type Project,
  type ProjectFile,
  type TreeNode,
} from "../lib/projects";

const KINDS: { value: FileKind; label: string }[] = [
  { value: "xquery", label: "XQuery" },
  { value: "xpath", label: "XPath" },
  { value: "xml", label: "XML" },
  { value: "xslt", label: "XSLT stylesheet" },
];

const OPEN_KEY = "urdr-studio.projects-open";

/** A place in a project: the project itself (`path` empty) or a folder. */
interface Place {
  project: string;
  path: string;
}

type Modal =
  | { kind: "new-project" }
  | { kind: "rename-project"; project: Project }
  | { kind: "delete-project"; project: Project }
  | { kind: "new-file"; at: Place }
  | { kind: "new-folder"; at: Place }
  | { kind: "rename"; project: string; path: string; folder: boolean }
  | { kind: "delete"; project: string; path: string; folder: boolean };

export interface ProjectsProps {
  /** The file of the active tab, marked in the tree. */
  active?: FileRef;
  onOpen(ref: FileRef): void;
  /** A file or folder moved, so tabs of the files in it follow. */
  onMoved(project: string, from: string, to: string): void;
  /** A file, folder or project (`path` undefined) was deleted. */
  onDeleted(project: string, path?: string): void;
}

function readOpen(): Set<string> {
  try {
    const v = JSON.parse(localStorage.getItem(OPEN_KEY) ?? "[]") as unknown;
    return new Set(Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

const key = (p: Place) => `${p.project}\n${p.path}`;

export function Projects({ active, onOpen, onMoved, onDeleted }: ProjectsProps) {
  const [projects, setProjects] = useState<Project[]>();
  const [files, setFiles] = useState(new Map<string, ProjectFile[]>());
  const [error, setError] = useState<string>();
  const [open, setOpen] = useState(readOpen);
  const [at, setAt] = useState<Place>();
  const [modal, setModal] = useState<Modal>();
  const menu = useContextMenu();

  const load = async () => {
    try {
      const list = await listProjects();
      const all = new Map<string, ProjectFile[]>();
      for (const p of list) all.set(p.id, await listFiles(p.id));
      setProjects(list);
      setFiles(all);
      setError(undefined);
    } catch (e) {
      setError(`Projects are not available in this browser: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  useEffect(() => {
    void load();
    return onProjects(() => void load());
  }, []);

  const toggle = (p: Place, to?: boolean) =>
    setOpen((o) => {
      const next = new Set(o);
      if (to ?? !next.has(key(p))) next.add(key(p));
      else next.delete(key(p));
      localStorage.setItem(OPEN_KEY, JSON.stringify([...next]));
      return next;
    });

  const projectOf = (id: string) => projects?.find((p) => p.id === id);
  // New files and folders go where the user last clicked, else into the
  // only project.
  const target = at && projectOf(at.project) ? at : projects?.length === 1 ? { project: projects[0]!.id, path: "" } : undefined;

  const placeMenu = (place: Place) => [
    { label: "New file…", onSelect: () => setModal({ kind: "new-file", at: place }) },
    { label: "New folder…", onSelect: () => setModal({ kind: "new-folder", at: place }) },
  ];

  const projectMenu = (e: MouseEvent, p: Project) =>
    menu.open(e, p.name, [
      ...placeMenu({ project: p.id, path: "" }),
      "-",
      { label: "Rename…", onSelect: () => setModal({ kind: "rename-project", project: p }) },
      { label: "Delete…", onSelect: () => setModal({ kind: "delete-project", project: p }) },
    ]);

  const nodeMenu = (e: MouseEvent, project: string, n: TreeNode) =>
    menu.open(e, n.name, [
      ...(n.folder ? placeMenu({ project, path: n.path }) : [{ label: "Open", onSelect: () => onOpen({ project, path: n.path }) }]),
      "-",
      { label: "Rename…", onSelect: () => setModal({ kind: "rename", project, path: n.path, folder: n.folder }) },
      { label: "Copy path", hint: n.path, onSelect: () => void navigator.clipboard?.writeText(n.path) },
      { label: "Delete…", onSelect: () => setModal({ kind: "delete", project, path: n.path, folder: n.folder }) },
    ]);

  const node = (project: string, n: TreeNode, depth: number) => {
    const place = { project, path: n.path };
    const isOpen = open.has(key(place));
    const current = n.folder ? !!at && at.project === project && at.path === n.path : active?.project === project && active.path === n.path;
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
              setAt(place);
              toggle(place);
            } else {
              setAt({ project, path: parentOf(n.path) });
              onOpen({ project, path: n.path });
            }
          }}
          onContextMenu={(e) => nodeMenu(e, project, n)}
        >
          {n.folder ? (
            <span className="chev" aria-hidden="true">
              <Icon name={isOpen ? "chevd" : "chev"} size={12} />
            </span>
          ) : (
            <span className="chev" aria-hidden="true" />
          )}
          <Icon name={n.folder ? "folder" : iconFor(fileKind(n.path))} size={15} />
          <span className="name">{n.name}</span>
        </button>
        {n.folder && isOpen && n.children.length > 0 && <div role="group">{n.children.map((c) => node(project, c, depth + 1))}</div>}
      </div>
    );
  };

  return (
    <aside aria-label="Projects" className="explorer-part">
      <PanelHead label="Projects">
        {target && <HeadButton label="New file" icon="file" title="New file" onClick={() => setModal({ kind: "new-file", at: target })} />}
        {target && <HeadButton label="New folder" icon="folder" title="New folder" onClick={() => setModal({ kind: "new-folder", at: target })} />}
        <HeadButton label="New project" icon="plus" title="New project" onClick={() => setModal({ kind: "new-project" })} />
      </PanelHead>
      {error && <div className="empty error">{error}</div>}
      {projects && projects.length === 0 && <div className="empty">Your own XQuery, XPath and XML files, kept in this browser. Make a project to start.</div>}
      <div role="tree" aria-label="Projects" style={{ display: "flex", flexDirection: "column", gap: 1 }}>
        {projects?.map((p) => {
          const place = { project: p.id, path: "" };
          const isOpen = open.has(key(place));
          const children = tree(p, files.get(p.id) ?? []);
          const current = !!at && at.project === p.id && at.path === "";
          return (
            <div key={p.id} role="treeitem" aria-expanded={isOpen} aria-selected={current}>
              <button
                type="button"
                className="row"
                aria-current={current ? "true" : undefined}
                onClick={() => {
                  setAt(place);
                  toggle(place);
                }}
                onContextMenu={(e) => projectMenu(e, p)}
              >
                <span className="chev" aria-hidden="true">
                  <Icon name={isOpen ? "chevd" : "chev"} size={12} />
                </span>
                <Icon name="book" size={15} />
                <span className="name">{p.name}</span>
              </button>
              {isOpen &&
                (children.length > 0 ? (
                  <div role="group">{children.map((c) => node(p.id, c, 1))}</div>
                ) : (
                  <div className="empty" style={{ paddingLeft: 36 }}>
                    Empty. Right-click to add a file.
                  </div>
                ))}
            </div>
          );
        })}
      </div>
      {menu.menu}
      {modal?.kind === "new-project" && (
        <NameDialog
          title="New project"
          label="Name"
          action="Create"
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            const p = await createProject(name);
            setAt({ project: p.id, path: "" });
            toggle({ project: p.id, path: "" }, true);
          }}
        />
      )}
      {modal?.kind === "rename-project" && (
        <NameDialog title="Rename project" label="Name" action="Rename" initial={modal.project.name} onClose={() => setModal(undefined)} onSubmit={(name) => renameProject(modal.project.id, name)} />
      )}
      {modal?.kind === "delete-project" && (
        <ConfirmDialog
          title={`Delete ${modal.project.name}?`}
          action="Delete project"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await deleteProject(modal.project.id);
            onDeleted(modal.project.id);
          }}
        >
          Its {files.get(modal.project.id)?.length ?? 0} files are deleted from this browser. Nothing in any database changes.
        </ConfirmDialog>
      )}
      {modal?.kind === "new-file" && (
        <NewFileDialog
          at={modal.at}
          where={placeName(projectOf(modal.at.project), modal.at.path)}
          onClose={() => setModal(undefined)}
          onCreated={(ref) => {
            toggle({ project: ref.project, path: "" }, true);
            for (let p = parentOf(ref.path); p; p = parentOf(p)) toggle({ project: ref.project, path: p }, true);
            onOpen(ref);
          }}
        />
      )}
      {modal?.kind === "new-folder" && (
        <NameDialog
          title="New folder"
          label={`In ${placeName(projectOf(modal.at.project), modal.at.path)}`}
          action="Create"
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            const wrong = badName(name);
            if (wrong) throw new Error(wrong);
            const path = join(modal.at.path, name);
            await createFolder(modal.at.project, path);
            toggle(modal.at, true);
            setAt({ project: modal.at.project, path });
          }}
        />
      )}
      {modal?.kind === "rename" && (
        <NameDialog
          title={modal.folder ? "Rename folder" : "Rename file"}
          label="Name"
          action="Rename"
          initial={nameOf(modal.path)}
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            const wrong = badName(name);
            if (wrong) throw new Error(wrong);
            const to = join(parentOf(modal.path), name);
            await move(modal.project, modal.path, to);
            onMoved(modal.project, modal.path, to);
          }}
        />
      )}
      {modal?.kind === "delete" && (
        <ConfirmDialog
          title={`Delete ${nameOf(modal.path)}?`}
          action={modal.folder ? "Delete folder" : "Delete file"}
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await remove(modal.project, modal.path);
            onDeleted(modal.project, modal.path);
          }}
        >
          {modal.folder ? "The folder and everything in it are" : "The file is"} deleted from this browser. Nothing in any database changes.
        </ConfirmDialog>
      )}
    </aside>
  );
}

function placeName(project: Project | undefined, path: string): string {
  return path ? `${project?.name ?? "the project"} / ${path}` : (project?.name ?? "the project");
}

export function iconFor(kind: FileKind) {
  return kind === "xslt" ? ("transform" as const) : kind === "xml" ? ("xml" as const) : ("query" as const);
}

function NewFileDialog({ at, where, onClose, onCreated }: { at: Place; where: string; onClose(): void; onCreated(ref: FileRef): void }) {
  const [name, setName] = useState("");
  const [kind, setKind] = useState<FileKind>("xquery");
  // A name without an extension gets the kind's.
  const full = name.trim() && !name.trim().includes(".") ? `${name.trim()}.${EXTENSION[kind]}` : name.trim();
  return (
    <FormDialog
      title="New file"
      action="Create"
      valid={!!name.trim()}
      onClose={onClose}
      onSubmit={async () => {
        const wrong = badName(full);
        if (wrong) throw new Error(wrong);
        const ref = { project: at.project, path: join(at.path, full) };
        await createFile(ref, starter(fileKind(full)));
        onCreated(ref);
      }}
    >
      <div className="hint" style={{ color: "var(--muted)" }}>
        In {where}
      </div>
      <FieldRow>
        <label className="field">
          <span>Name</span>
          <input
            className="input"
            value={name}
            onChange={(e) => {
              setName(e.target.value);
              const dot = e.target.value.lastIndexOf(".");
              if (dot > 0) setKind(fileKind(e.target.value));
            }}
            required
            spellCheck={false}
            autoCapitalize="off"
          />
        </label>
        <label className="field">
          <span>Kind</span>
          <Select label="Kind" value={kind} options={KINDS} onChange={setKind} />
        </label>
      </FieldRow>
      {full && full !== name.trim() && <div className="mono" style={{ color: "var(--muted)" }}>{full}</div>}
    </FormDialog>
  );
}
