// New document: makes a file of any kind Studio edits straight in the
// database (components/NewKind.tsx). Browse asks for it in a collection;
// the tab bar's + asks for it without a place when no project is open,
// so the dialog asks for the database and collection too.
import { useEffect, useState } from "react";
import type { Client } from "@urdr/client";
import { FormDialog } from "./Dialog";
import { Select } from "./Select";
import { kindInfo, NameAndKind, useNewName } from "./NewKind";
import { SavedAs } from "./Projects";
import { badName, starterFor, type NewKind } from "../lib/projects";

export interface NewDocumentRef {
  database: string;
  path: string;
  /** A query file, stored as written (a binary resource) so that it can
   * be run from its tab; anything else is stored as XML. */
  binary?: boolean;
}

export function NewDocumentDialog({
  client,
  place,
  kind = "xml",
  onClose,
  onCreated,
}: {
  client: Client;
  /** Where it goes; without one, the dialog asks. */
  place?: { database: string; path: string };
  kind?: NewKind;
  onClose(): void;
  onCreated(ref: NewDocumentRef): void | Promise<void>;
}) {
  const state = useNewName(kind);
  const [databases, setDatabases] = useState<string[]>();
  const [database, setDatabase] = useState(place?.database ?? "");
  const [collection, setCollection] = useState(place?.path ?? "");
  useEffect(() => {
    if (place) return;
    let live = true;
    void client.listDatabases().then(
      (list) => {
        if (!live) return;
        const names = [...list].sort();
        setDatabases(names);
        setDatabase((d) => d || names[0] || "");
      },
      () => live && setDatabases([]),
    );
    return () => {
      live = false;
    };
  }, [client, place]);
  const { full } = state;
  const folder = collection.trim().replace(/^\/+|\/+$/g, "");
  return (
    <FormDialog
      title="New document"
      lead={place && <span className="dialog-place mono">{place.path ? `${place.database} / ${place.path}` : place.database}</span>}
      action="Create"
      valid={!!state.name.trim() && !!database}
      aside={full && <SavedAs name={full} />}
      onClose={onClose}
      onSubmit={async () => {
        const wrong = badName(full);
        if (wrong) throw new Error(wrong);
        const path = folder ? `${folder}/${full}` : full;
        const binary = kindInfo(state.kind).file === "xquery" || kindInfo(state.kind).file === "xpath";
        const text = starterFor(full);
        // A collection typed here that does not exist yet is made, level by
        // level; one that exists already is left as it is.
        if (!place && folder) {
          let at = "";
          for (const part of folder.split("/").filter(Boolean)) {
            at = at ? `${at}/${part}` : part;
            await client.createCollection(database, at).catch(() => undefined);
          }
        }
        if (binary) await client.storeBinary(database, path, text, { mode: "create" });
        else await client.storeDocument(database, path, text, { mode: "create" });
        await onCreated(binary ? { database, path, binary } : { database, path });
      }}
    >
      {!place && (
        <div className="field-row">
          <label className="field">
            <span>Database</span>
            {databases && databases.length === 0 ? (
              <span className="dialog-note">The server has no database yet.</span>
            ) : (
              <Select label="Database" value={database} options={(databases ?? []).map((d) => ({ value: d, label: d }))} onChange={setDatabase} />
            )}
          </label>
          <label className="field">
            <span>Collection</span>
            <input className="input mono" value={collection} placeholder="none" onChange={(e) => setCollection(e.target.value)} spellCheck={false} autoCapitalize="off" />
          </label>
        </div>
      )}
      <NameAndKind state={state} />
    </FormDialog>
  );
}
