// The Projects page (work package ST-13, decision `studio-projects`): every
// project kept in this browser, as a card with its icon, colour, name and
// file count. Open shows it in the query workbench, one project at a time;
// right-click or the card's buttons edit and delete it. Nothing here
// talks to the server.
import { useEffect, useState, type CSSProperties } from "react";
import { ConfirmDialog } from "../components/Dialog";
import { Icon } from "../components/Icon";
import { useContextMenu } from "../components/Menu";
import { ProjectDialog, ProjectMark, useProjects } from "../components/Projects";
import { countFiles, createProject, deleteProject, freeProjectColour, onProjects, updateProject, type Project } from "../lib/projects";

export interface ProjectsPageProps {
  /** The project open in the workbench. */
  open?: string;
  /** Above 0, asks for the New project dialog; `onCreating` says it
   * showed, so it shows once. */
  create?: number;
  onCreating(): void;
  onOpen(id: string): void;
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

export function ProjectsPage({ open, create, onCreating, onOpen, onDeleted }: ProjectsPageProps) {
  const { projects, error } = useProjects();
  const [counts, setCounts] = useState(new Map<string, number>());
  const [modal, setModal] = useState<Modal>();
  const menu = useContextMenu();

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

  return (
    <main className="home panel projects-page">
      <div className="home-head">
        <div className="hello">
          <h1>Projects</h1>
          <span className="sub">Your own XQuery, XPath, XML and XSLT files, kept in this browser apart from the database. Open one to work on it in Query.</span>
        </div>
        <span className="actions">
          <button type="button" className="btn primary" onClick={() => setModal({ kind: "new" })}>
            <Icon name="project" badge="plus" size={14} />
            New project
          </button>
        </span>
      </div>
      {error && <div className="notice error">{error}</div>}
      {projects?.length === 0 && (
        <div className="card project-none">
          <span>No projects yet. A project keeps a set of working files together, in folders, so you can come back to them.</span>
        </div>
      )}
      <div className="project-cards" role="list" aria-label="Projects">
        {projects?.map((p) => (
          <div
            key={p.id}
            role="listitem"
            aria-label={p.name}
            className="card project-card"
            aria-current={p.id === open ? "true" : undefined}
            style={{ "--project": p.color } as CSSProperties}
            onContextMenu={(e) =>
              menu.open(e, p.name, [
                { label: "Open", onSelect: () => onOpen(p.id) },
                { label: "Edit…", onSelect: () => setModal({ kind: "edit", project: p }) },
                "-",
                { label: "Delete…", onSelect: () => setModal({ kind: "delete", project: p }) },
              ])
            }
          >
            <button type="button" className="project-open" aria-label={`Open ${p.name}`} onClick={() => onOpen(p.id)}>
              <ProjectMark project={p} size={22} />
              <span className="text">
                <span className="name">{p.name}</span>
                <span className="meta">
                  {files(p.id)} · changed {ago(p.updated)}
                  {p.id === open && " · open"}
                </span>
              </span>
            </button>
            <span className="actions">
              <button type="button" className="btn ghost icon" aria-label={`Edit ${p.name}`} title="Edit" onClick={() => setModal({ kind: "edit", project: p })}>
                <Icon name="edit" size={14} />
              </button>
              <button type="button" className="btn ghost icon" aria-label={`Delete ${p.name}`} title="Delete" onClick={() => setModal({ kind: "delete", project: p })}>
                <Icon name="trash" size={14} />
              </button>
            </span>
          </div>
        ))}
      </div>
      {menu.menu}
      {modal?.kind === "new" && (
        <ProjectDialog
          title="New project"
          action="Create"
          initial={{ name: "", icon: "book", color: freeProjectColour(projects ?? []) }}
          onClose={() => setModal(undefined)}
          onSubmit={async (v) => {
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
          Its {files(modal.project.id)} are deleted from this browser, and its tabs close. Nothing in any database changes.
        </ConfirmDialog>
      )}
    </main>
  );
}
