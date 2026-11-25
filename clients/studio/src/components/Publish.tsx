// Publishing a project folder to a collection (work package MOD-03,
// decision `module-imports`): a folder of the open project, or the whole
// project, is mapped to a collection once, then published with one click.
// The publish dialog first lists what changes, new and changed files and
// conflicts, then stores them, each checked against the version its last
// publish left (lib/publish). The mapping is kept with the project, in
// its `.urdr-project.json` for a folder project, so it travels with the
// folder, an export and an import.
import { useCallback, useEffect, useState } from "react";
import type { Client } from "@urdr/client";
import { FormDialog } from "./Dialog";
import { Select } from "./Select";
import { listTargets, setTarget, type Project, type PublishTarget } from "../lib/projects";
import { planPublish, publish, type ConflictReason, type Plan, type PlannedFile } from "../lib/publish";

/** A folder as dialogs name it: its path, or the project for the whole. */
export function folderLabel(project: Pick<Project, "name">, folder: string): string {
  return folder ? `${project.name} / ${folder}` : project.name;
}

/** A target's place in the database, as menus and dialogs show it. */
export function targetPlace(t: Pick<PublishTarget, "database" | "collection">): string {
  return t.collection ? `${t.database} / ${t.collection}` : t.database;
}

/** Asks which collection a folder is published to, and keeps it. */
export function PublishTargetDialog({
  client,
  project,
  folder,
  current,
  onClose,
  onSaved,
}: {
  client: Client;
  project: Project;
  folder: string;
  current?: PublishTarget;
  onClose(): void;
  /** The target was kept; publishing comes next. */
  onSaved(): void;
}) {
  const [databases, setDatabases] = useState<string[]>();
  const [database, setDatabase] = useState(current?.database ?? "");
  const [collection, setCollection] = useState(current?.collection ?? folder.slice(folder.lastIndexOf("/") + 1));
  useEffect(() => {
    void client.listDatabases().then(
      (list) => {
        setDatabases(list);
        setDatabase((d) => (list.includes(d) ? d : (list[0] ?? "")));
      },
      () => setDatabases([]),
    );
  }, [client]);
  return (
    <FormDialog
      title={current ? "Change where it is published" : "Publish to a collection"}
      lead={`Each file in ${folderLabel(project, folder)} is stored at its path below the collection. Later publishes send only new and changed files.`}
      action={current ? "Save" : "Next"}
      valid={!!database}
      onClose={onClose}
      onSubmit={async () => {
        await setTarget(project.id, { folder, database, collection: collection.trim() });
        onSaved();
      }}
    >
      <label className="field">
        <span>Database</span>
        {databases && databases.length === 0 ? (
          <span className="notice error">No databases you may see.</span>
        ) : (
          <Select label="Database" value={database} options={(databases ?? []).map((d) => ({ value: d, label: d }))} placeholder="Loading…" onChange={setDatabase} />
        )}
      </label>
      <label className="field">
        <span>Collection</span>
        <input
          className="input mono"
          value={collection}
          placeholder="The database's top level"
          onChange={(e) => setCollection(e.target.value)}
          spellCheck={false}
          autoCapitalize="off"
        />
      </label>
      {current && Object.keys(current.published).length > 0 && (current.database !== database || current.collection !== collection.trim().replace(/^\/+|\/+$/g, "")) && (
        <div className="notice">Publishing to another place starts over there: every file counts as new. Nothing already stored is deleted.</div>
      )}
    </FormDialog>
  );
}

const WHY: Record<ConflictReason, string> = {
  exists: "already in the database, not published from here",
  changed: "changed in the database since your last publish",
  deleted: "deleted from the database since your last publish",
};

function stateText(f: PlannedFile): string {
  if (f.state === "conflict") return `Conflict: ${WHY[f.why ?? "changed"]}`;
  return f.state === "new" ? "New" : "Changed";
}

/** Lists what publishing a folder changes, then publishes it. */
export function PublishDialog({
  client,
  project,
  target,
  onClose,
  onPublished,
}: {
  client: Client;
  project: Project;
  target: PublishTarget;
  onClose(): void;
  /** What was published, in a sentence, for the status line. */
  onPublished(text: string): void;
}) {
  const [plan, setPlan] = useState<Plan>();
  const [failed, setFailed] = useState<string>();
  const [replace, setReplace] = useState(false);

  const compare = useCallback(
    async (t: PublishTarget) => {
      setFailed(undefined);
      try {
        setPlan(await planPublish(client, project.id, t));
      } catch (e) {
        setFailed(e instanceof Error ? e.message : String(e));
      }
    },
    [client, project.id],
  );
  useEffect(() => {
    void compare(target);
    // Compared once, when the dialog opens; a publish compares again.
  }, [compare]);

  const listed = plan?.files.filter((f) => f.state !== "unchanged") ?? [];
  const conflicts = listed.filter((f) => f.state === "conflict");
  const sending = listed.length - (replace ? 0 : conflicts.length);
  const unchanged = (plan?.files.length ?? 0) - listed.length;
  const place = targetPlace(target);

  return (
    <FormDialog
      title={`Publish ${folderLabel(project, target.folder)}`}
      lead={
        <>
          To <span className="mono">{place}</span>. New files are created; a changed file replaces what your last publish stored, only if nobody changed it since.
        </>
      }
      action={sending > 0 ? `Publish ${sending} ${sending === 1 ? "file" : "files"}` : "Publish"}
      valid={!!plan && sending > 0}
      aside={plan && listed.length === 0 ? "Nothing to publish" : undefined}
      onClose={onClose}
      onSubmit={async () => {
        if (!plan) return;
        const done = await publish(client, project.id, plan, { replace });
        const n = done.stored.length;
        const stored = `Published ${n} ${n === 1 ? "file" : "files"} to ${place}`;
        if (done.conflicts.length === 0 && done.failed.length === 0) {
          const left = replace ? 0 : conflicts.length;
          onPublished(left ? `${stored}; left ${left} ${left === 1 ? "conflict" : "conflicts"} as ${left === 1 ? "it is" : "they are"}` : stored);
          return;
        }
        // Compared again, so the list shows what is left; the dialog stays.
        setReplace(false);
        const now = (await listTargets(project.id)).find((t) => t.folder === target.folder);
        if (now) await compare(now);
        const parts = [`${stored}.`];
        if (done.conflicts.length) parts.push(`${done.conflicts.length} changed in the database meanwhile and ${done.conflicts.length === 1 ? "was" : "were"} left alone: ${done.conflicts.map((f) => f.path).join(", ")}.`);
        if (done.failed.length) parts.push(`Not published: ${done.failed.map((f) => `${f.file.path} (${f.error})`).join("; ")}.`);
        throw new Error(parts.join(" "));
      }}
    >
      {failed ? (
        <div className="notice error">{failed}</div>
      ) : !plan ? (
        <div className="empty">Comparing with the database…</div>
      ) : (
        <>
          {listed.length > 0 ? (
            <ul className="publish-list" aria-label="Changes">
              {listed.map((f) => (
                <li key={f.path} className={f.state === "conflict" ? "conflict" : undefined}>
                  <span className="mono">{f.path}</span>
                  <span className="state">{stateText(f)}</span>
                </li>
              ))}
            </ul>
          ) : (
            <div className="empty">{plan.files.length ? "Every file is as you last published it." : `${folderLabel(project, target.folder)} holds no file to publish.`}</div>
          )}
          {(unchanged > 0 || plan.leftOut.length > 0 || plan.missing.length > 0) && (
            <p className="publish-notes">
              {unchanged > 0 && `${unchanged} ${unchanged === 1 ? "file is" : "files are"} unchanged. `}
              {plan.missing.length > 0 && `Creates ${plan.missing.length === 1 ? "the collection" : "the collections"} ${plan.missing.join(", ")}. `}
              {plan.leftOut.length > 0 && `Left out, as not XML, a schema, a stylesheet or a query: ${plan.leftOut.join(", ")}.`}
            </p>
          )}
          {conflicts.length > 0 && (
            <label className="check">
              <input type="checkbox" checked={replace} onChange={(e) => setReplace(e.target.checked)} />
              Replace {conflicts.length === 1 ? "the conflicting document" : `the ${conflicts.length} conflicting documents`} with the project's {conflicts.length === 1 ? "file" : "files"}
            </label>
          )}
        </>
      )}
    </FormDialog>
  );
}
