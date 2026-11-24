// The Projects page (work package ST-13, decision `studio-projects`): every
// project kept in this browser, as a row with its icon, colour, name and
// file count on one line. Open shows it in the query workbench, one project at a time;
// right-click or the card's buttons edit, export and delete it. Import
// makes a project from a zip, and Open folder makes one of a folder on
// disk where the browser allows it (ST-13 part 3). Nothing here talks to
// the server.
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { ConfirmDialog } from "../components/Dialog";
import { Icon } from "../components/Icon";
import { useContextMenu } from "../components/Menu";
import { ProjectDialog, ProjectMark, useProjects } from "../components/Projects";
import { countFiles, createProject, deleteProject, freeProjectColour, moveToFolder, onProjects, openFolderProject, updateProject, type Project } from "../lib/projects";
import { foldersSupported, holdsProject, pickFolder } from "../lib/folderStore";
import { exportProject, importProject, zipName } from "../lib/projectZip";

export interface ProjectsPageProps {
  /** The project open in the workbench. */
  open?: string;
  /** Above 0, asks for the New project dialog; `onCreating` says it
   * showed, so it shows once. */
  create?: number;
  onCreating(): void;
  onOpen(id: string): void;
  /** Closes the open project; the page stays. */
  onClose(): void;
  /** A project was deleted, so its tabs go. */
  onDeleted(id: string): void;
}

type Modal = { kind: "new" } | { kind: "edit"; project: Project } | { kind: "delete"; project: Project };

function ago(t: number): string {
  const days = Math.floor((Date.now() - t) / 86_400_000);
  if (days < 1) return "today";
  if (days === 1) return "yesterday";
  if (days < 30) return `${days} days ago`;
  return new Date(t).toLocaleDateString();
}

export function ProjectsPage({ open, create, onCreating, onOpen, onClose, onDeleted }: ProjectsPageProps) {
  const { projects, error } = useProjects();
  const [counts, setCounts] = useState(new Map<string, number>());
  const [modal, setModal] = useState<Modal>();
  const [notice, setNotice] = useState<{ kind: "ok" | "error"; text: string }>();
  const picker = useRef<HTMLInputElement>(null);
  const menu = useContextMenu();

  const exportZip = async (p: Project) => {
    try {
      const url = URL.createObjectURL(await exportProject(p));
      Object.assign(document.createElement("a"), { href: url, download: zipName(p) }).click();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    } catch (e) {
      setNotice({ kind: "error", text: `${p.name} was not exported: ${e instanceof Error ? e.message : String(e)}` });
    }
  };

  const importZip = async (file: File) => {
    try {
      const done = await importProject(file);
      const n = done.files;
      const left = done.skipped.length
        ? ` Left out: ${done.skipped
            .slice(0, 5)
            .map((s) => `${s.path} (${s.why})`)
            .join(", ")}${done.skipped.length > 5 ? ` and ${done.skipped.length - 5} more` : ""}.`
        : "";
      setNotice({ kind: "ok", text: `Imported ${done.project.name}, with ${n} ${n === 1 ? "file" : "files"}.${left}` });
    } catch (e) {
      setNotice({ kind: "error", text: `${file.name} was not imported: ${e instanceof Error ? e.message : String(e)}` });
    }
  };

  useEffect(() => {
    const load = () => void countFiles().then(setCounts, () => {});
    load();
    return onProjects(load);
  }, []);
  useEffect(() => {
    if (!create) return;
    setModal({ kind: "new" });
    onCreating();
    // Only a new ask opens the dialog.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [create]);

  const files = (id: string) => {
    const n = counts.get(id) ?? 0;
    return `${n} ${n === 1 ? "file" : "files"}`;
  };
  const failed = (what: string, e: unknown) => {
    // Closing the folder picker is not a failure.
    if (e instanceof DOMException && e.name === "AbortError") return;
    setNotice({ kind: "error", text: `${what}: ${e instanceof Error ? e.message : String(e)}` });
  };
  const openFolder = async () => {
    try {
      const p = await openFolderProject(await pickFolder());
      onOpen(p.id);
    } catch (e) {
      failed("The folder was not opened", e);
    }
  };
  const toFolder = async (p: Project) => {
    try {
      const handle = await pickFolder();
      await moveToFolder(p.id, handle);
      setNotice({ kind: "ok", text: `${p.name} is now kept in the folder ${handle.name} on disk.` });
    } catch (e) {
      failed(`${p.name} was not moved`, e);
    }
  };

  return (
    <main className="home panel projects-page">
      <div className="home-inner">
      <div className="home-head">
        <div className="hello">
          <h1>Projects</h1>
          <span className="sub">Your own XQuery, XPath, XML and XSLT files, kept in this browser or in a folder on your computer, apart from the database. Open one to work on it in Query.</span>
        </div>
        <span className="actions">
          {foldersSupported() && (
            <button type="button" className="btn" title="Open a folder on disk as a project" onClick={() => void openFolder()}>
              <Icon name="folder" size={14} />
              Open folder…
            </button>
          )}
          <button type="button" className="btn" onClick={() => picker.current?.click()}>
            <Icon name="upload" size={14} />
            Import…
          </button>
          <input
            ref={picker}
            type="file"
            accept=".zip,application/zip"
            aria-label="Project archive to import"
            hidden
            onChange={(e) => {
              const file = e.target.files?.[0];
              e.target.value = "";
              if (file) void importZip(file);
            }}
          />
          <button type="button" className="btn primary" onClick={() => setModal({ kind: "new" })}>
            <Icon name="project" badge="plus" size={14} />
            New project
          </button>
        </span>
      </div>
      {error && <div className="notice error">{error}</div>}
      {notice && (
        <div className={`notice ${notice.kind}`} role="status">
          {notice.text}
        </div>
      )}
      {projects?.length === 0 && (
        <div className="card project-none">
          <span>No projects yet. A project keeps a set of working files together, in folders, so you can come back to them.</span>
        </div>
      )}
      <div className="project-rows" role="list" aria-label="Projects">
        {projects?.map((p) => (
          <div
            key={p.id}
            role="listitem"
            aria-label={p.name}
            className="project-row"
            aria-current={p.id === open ? "true" : undefined}
            style={{ "--project": p.color } as CSSProperties}
            onContextMenu={(e) =>
              menu.open(e, p.name, [
                p.id === open ? { label: "Close", onSelect: onClose } : { label: "Open", onSelect: () => onOpen(p.id) },
                { label: "Edit…", onSelect: () => setModal({ kind: "edit", project: p }) },
                { label: "Export as zip", onSelect: () => void exportZip(p) },
                !p.folder && foldersSupported() && { label: "Keep in a folder on disk…", onSelect: () => void toFolder(p) },
                "-",
                { label: "Delete…", onSelect: () => setModal({ kind: "delete", project: p }) },
              ])
            }
          >
            <button type="button" className="project-open" aria-label={`Open ${p.name}`} onClick={() => onOpen(p.id)}>
              <ProjectMark project={p} size={20} />
              <span className="name">{p.name}</span>
              <span className="meta">
                {p.folder ? `folder ${p.folder.name}` : files(p.id)} · changed {ago(p.updated)}
                {p.id === open && " · open"}
              </span>
            </button>
            <span className="actions">
              <button type="button" className="btn ghost small" aria-label={`Edit ${p.name}`} onClick={() => setModal({ kind: "edit", project: p })}>
                <Icon name="edit" size={14} />
                Edit
              </button>
              <button type="button" className="btn ghost small" aria-label={`Export ${p.name}`} title="Export as zip" onClick={() => void exportZip(p)}>
                <Icon name="download" size={14} />
                Export
              </button>
              <button type="button" className="btn ghost small" aria-label={`Delete ${p.name}`} onClick={() => setModal({ kind: "delete", project: p })}>
                <Icon name="trash" size={14} />
                Delete
              </button>
            </span>
          </div>
        ))}
      </div>
      </div>
      {menu.menu}
      {modal?.kind === "new" && (
        <ProjectDialog
          title="New project"
          action="Create"
          initial={{ name: "", icon: "book", color: freeProjectColour(projects ?? []) }}
          askPlace
          onClose={() => setModal(undefined)}
          onSubmit={async (v) => {
            if (v.place === "folder") {
              // The folder is asked for first, while the click still
              // counts as the user's: browsers refuse a picker later.
              let handle: FileSystemDirectoryHandle;
              try {
                handle = await pickFolder();
              } catch (e) {
                if (e instanceof DOMException && e.name === "AbortError") throw new Error("Pick a folder to keep the project in, or keep it in this browser.");
                throw e;
              }
              // A folder that is a project already opens as it is.
              if (await holdsProject(handle)) {
                onOpen((await openFolderProject(handle)).id);
                return;
              }
              const p = await createProject(v.name, v.icon, v.color);
              try {
                await moveToFolder(p.id, handle);
              } catch (e) {
                await deleteProject(p.id).catch(() => {});
                throw e;
              }
              onOpen(p.id);
              return;
            }
            const p = await createProject(v.name, v.icon, v.color);
            onOpen(p.id);
          }}
        />
      )}
      {modal?.kind === "edit" && (
        <ProjectDialog title="Edit project" action="Save" initial={modal.project} onClose={() => setModal(undefined)} onSubmit={(v) => updateProject(modal.project.id, v)} />
      )}
      {modal?.kind === "delete" && (
        <ConfirmDialog
          title={`Delete ${modal.project.name}?`}
          action="Delete project"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await deleteProject(modal.project.id);
            onDeleted(modal.project.id);
          }}
        >
          {modal.project.folder ? (
            <>Studio forgets it, and its tabs close. Its files stay in the folder {modal.project.folder.name} on disk, which you can open again. Nothing in any database changes.</>
          ) : (
            <>Its {files(modal.project.id)} are deleted from this browser, and its tabs close. Nothing in any database changes. Export it as a zip first to keep a copy.</>
          )}
        </ConfirmDialog>
      )}
    </main>
  );
}
