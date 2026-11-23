// Saving a project file to the database (work package ST-13 part 2,
// decision `studio-projects`, ST-D16). XML and XSLT files are stored as
// XML documents, XQuery and XPath files as binary resources, byte for
// byte (protocol 1.6, decision `binary-store`). A file is linked to a stored
// document: the first save asks where, and creates the document only if
// nothing is there yet; later saves go to the link, checked against the
// version Studio last read or saved, so another user's change is never
// overwritten without asking. The server checks the user's write
// privilege as for every store.
import { useEffect, useState, type ReactNode } from "react";
import { UrdrError, type Client } from "@urdr/client";
import { ConfirmDialog, FormDialog } from "./Dialog";
import { Select } from "./Select";
import { checkWellFormed } from "../editor/xmlcheck";
import { fileKind, readFile, setLink, type FileLink, type FileRef } from "../lib/projects";

const LAST = "urdr-studio.save-database";

/** Whether a project file is stored as a binary resource: XQuery and
 * XPath files are; XML and XSLT files are XML documents. */
export function storedAsBinary(path: string): boolean {
  const kind = fileKind(path);
  return kind === "xquery" || kind === "xpath";
}

interface Pending {
  ref: FileRef;
  text: string;
}

export interface Saver {
  /** Saves `text` as the file `ref` to the database. */
  save(ref: FileRef, text: string): Promise<void>;
  dialogs: ReactNode;
}

export function useSaveToDatabase(client: Client | undefined, canWrite: (database: string, path: string) => boolean, onStatus: (text: string) => void, onSaved?: (ref: FileRef, link: FileLink) => void): Saver {
  const [asking, setAsking] = useState<Pending & { link?: FileLink }>();
  const [conflict, setConflict] = useState<Pending & { target: FileLink; why: "changed" | "exists" }>();

  /** Stores and links; answers how it went, or throws what to show. */
  const store = async (p: Pending, target: FileLink, check: { expectedVersion?: string; mode?: "create" }): Promise<"saved" | "conflict"> => {
    if (!client) throw new Error("Log in to a server to save to the database.");
    if (!canWrite(target.database, target.path)) throw new Error(`You may not write to ${target.database} / ${target.path}.`);
    onStatus("Saving to the database…");
    try {
      const version = storedAsBinary(p.ref.path)
        ? await client.storeBinary(target.database, target.path, p.text, check)
        : await client.storeDocument(target.database, target.path, p.text, check);
      const link = { database: target.database, path: target.path, version };
      await setLink(p.ref, link);
      localStorage.setItem(LAST, target.database);
      onSaved?.(p.ref, link);
      onStatus(`Saved to ${target.database} / ${target.path}`);
      return "saved";
    } catch (e) {
      if (e instanceof UrdrError && (e.isVersionConflict || e.code === "urdr:RES0002")) {
        onStatus("Not saved yet");
        setConflict({ ...p, target, why: e.isVersionConflict ? "changed" : "exists" });
        return "conflict";
      }
      onStatus(e instanceof UrdrError ? `Not saved: ${e.code}` : "Not saved");
      throw e;
    }
  };

  const save = async (ref: FileRef, text: string) => {
    if (!client) {
      onStatus("Log in to a server to save to the database");
      return;
    }
    const wrong = storedAsBinary(ref.path) ? [] : checkWellFormed(text);
    if (wrong.length) {
      onStatus("Not saved: the file is not well-formed XML");
      return;
    }
    const f = await readFile(ref);
    const link = f?.link;
    if (!link) {
      setAsking({ ref, text });
      return;
    }
    try {
      await store({ ref, text }, link, link.version ? { expectedVersion: link.version } : {});
    } catch {
      // The status line says why.
    }
  };

  const dialogs = (
    <>
      {asking && client && (
        <TargetDialog
          client={client}
          path={asking.ref.path}
          onClose={() => setAsking(undefined)}
          onSubmit={async (target) => {
            // A first save creates the document; if one is there, it asks.
            await store(asking, target, { mode: "create" });
          }}
        />
      )}
      {conflict && (
        <ConfirmDialog
          title={conflict.why === "changed" ? "The stored document has changed" : "A document is there already"}
          action="Replace it"
          onClose={() => setConflict(undefined)}
          onConfirm={async () => {
            await store(conflict, conflict.target, {});
          }}
        >
          {conflict.why === "changed" ? "Someone saved or deleted " : "There is already a document at "}
          <span className="mono" style={{ color: "var(--text)" }}>
            {conflict.target.database} / {conflict.target.path}
          </span>
          {conflict.why === "changed" ? " since you last read or saved it. " : ". "}
          Saving now replaces it with this file.
        </ConfirmDialog>
      )}
    </>
  );
  return { save, dialogs };
}

/** Asks which database and path a file is first saved to. */
function TargetDialog({ client, path, onSubmit, onClose }: { client: Client; path: string; onSubmit(target: FileLink): Promise<void>; onClose(): void }) {
  const [databases, setDatabases] = useState<string[]>();
  const [database, setDatabase] = useState(localStorage.getItem(LAST) ?? "");
  const [target, setTarget] = useState(path);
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
      title="Save to database"
      action="Save"
      valid={!!database && !!target.trim() && !target.trim().endsWith("/")}
      onClose={onClose}
      onSubmit={() => onSubmit({ database, path: target.trim().replace(/^\/+/, "") })}
    >
      <div style={{ color: "var(--muted)" }}>The file stays in the project, linked to the stored document, so later saves go there.</div>
      <label className="field">
        <span>Database</span>
        {databases && databases.length === 0 ? (
          <span className="notice error">No databases you may see.</span>
        ) : (
          <Select label="Database" value={database} options={(databases ?? []).map((d) => ({ value: d, label: d }))} placeholder="Loading…" onChange={setDatabase} />
        )}
      </label>
      <label className="field">
        <span>Path in the database</span>
        <input className="input mono" value={target} onChange={(e) => setTarget(e.target.value)} required spellCheck={false} autoCapitalize="off" />
      </label>
    </FormDialog>
  );
}
