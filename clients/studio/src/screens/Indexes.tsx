// The index section of the admin screens (work package ST-06): each
// collection's value index state and full-text indexes (decision
// `list-indexes`), with declaring and dropping full-text indexes and
// deferring and building value indexes (decision `bulk-import`). Actions
// show only for users who may take them; the server still checks each one.
import { useCallback, useEffect, useState } from "react";
import type { Client, CollectionIndexes, FullTextIndex } from "@urdr/client";
import { ConfirmDialog, FormDialog } from "../components/Dialog";
import { Icon } from "../components/Icon";
import type { Permissions } from "../lib/perms";

type FullText = CollectionIndexes["fullText"][number];

const LANGUAGES: { code: NonNullable<FullTextIndex["language"]>; name: string }[] = [
  { code: "", name: "None (words only)" },
  { code: "cs", name: "Czech" },
  { code: "la", name: "Latin" },
  { code: "en", name: "English" },
];

const languageName = (code: string) => LANGUAGES.find((l) => l.code === code)?.name ?? code;
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
/** Element names or paths typed into one field, split at commas and spaces. */
const words = (text: string) => text.split(/[\s,]+/).filter(Boolean);

type Modal =
  | { kind: "new"; collection: string }
  | { kind: "drop"; collection: string; name: string }
  | { kind: "defer"; collection: string }
  | { kind: "build"; collection: string }
  | undefined;

export function Indexes({ client, perms }: { client: Client; perms: Permissions }) {
  const [databases, setDatabases] = useState<string[]>();
  const [database, setDatabase] = useState("");
  const [list, setList] = useState<CollectionIndexes[]>();
  const [selected, setSelected] = useState<string>();
  const [modal, setModal] = useState<Modal>();
  const [notice, setNotice] = useState<{ kind: "ok" | "error"; text: string }>();
  const [error, setError] = useState<string>();

  useEffect(() => {
    client
      .listDatabases()
      .then((d) => {
        setDatabases(d);
        setDatabase((current) => (current && d.includes(current) ? current : (d[0] ?? "")));
      })
      .catch((e: unknown) => setError(message(e)));
  }, [client]);

  const load = useCallback(async () => {
    if (!database) return;
    setError(undefined);
    try {
      setList(await client.listIndexes(database));
    } catch (e) {
      setList(undefined);
      setError(message(e));
    }
  }, [client, database]);

  useEffect(() => {
    void load();
  }, [load]);

  const pick = (d: string) => {
    setDatabase(d);
    setSelected(undefined);
    setNotice(undefined);
  };

  const current = list?.find((c) => c.collection === selected);

  return (
    <>
      <main className="browse">
        <section className="panel listing" aria-label="Indexes">
          <div className="listing-head">
            <h1 className="section-title">Indexes</h1>
            <span className="actions">
              {databases && databases.length > 0 && (
                <select className="input small" aria-label="Database" value={database} onChange={(e) => pick(e.target.value)}>
                  {databases.map((d) => (
                    <option key={d}>{d}</option>
                  ))}
                </select>
              )}
              <button type="button" className="btn ghost icon" aria-label="Refresh" title="Refresh" onClick={() => void load()}>
                <Icon name="refresh" size={15} />
              </button>
            </span>
          </div>
          {notice && (
            <div className={`notice ${notice.kind} inline`} role={notice.kind === "error" ? "alert" : "status"}>
              {notice.text}
            </div>
          )}
          {error && (
            <div className="notice error inline" role="alert">
              {error}
            </div>
          )}
          {databases && databases.length === 0 && <div className="placeholder">No databases you may read.</div>}
          {list && (
            <div className="table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th>Collection</th>
                    <th>Value index</th>
                    <th>Full-text indexes</th>
                  </tr>
                </thead>
                <tbody>
                  {list.map((c) => (
                    <tr
                      key={c.collection}
                      className="clickable"
                      aria-selected={selected === c.collection}
                      onClick={() => setSelected(c.collection)}
                    >
                      <td>
                        <button type="button" className="cell-name">
                          <Icon name="folder" size={15} />
                          <span>{c.collection}</span>
                        </button>
                      </td>
                      <td>
                        <ValueState c={c} />
                      </td>
                      <td>{c.fullText.map((f) => f.name).join(", ") || "—"}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {list.length === 0 && <div className="placeholder">This database has no collections yet.</div>}
            </div>
          )}
        </section>
        {current && (
          <Detail
            key={`${database}/${current.collection}`}
            c={current}
            mayWrite={perms.canWrite(database, current.collection)}
            mayManage={perms.canManage(database, current.collection)}
            mayBuild={perms.canManage(database)}
            onNew={() => setModal({ kind: "new", collection: current.collection })}
            onDrop={(name) => setModal({ kind: "drop", collection: current.collection, name })}
            onDefer={() => setModal({ kind: "defer", collection: current.collection })}
            onBuild={() => setModal({ kind: "build", collection: current.collection })}
          />
        )}
      </main>
      {modal?.kind === "new" && (
        <FullTextDialog
          collection={modal.collection}
          onClose={() => setModal(undefined)}
          onSubmit={async (name, index) => {
            await client.createFullTextIndex(database, modal.collection, name, index);
            setNotice({ kind: "ok", text: `Created full-text index ${name} on ${modal.collection}.` });
            await load();
          }}
        />
      )}
      {modal?.kind === "drop" && (
        <ConfirmDialog
          title="Drop full-text index"
          action="Drop"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.dropFullTextIndex(database, modal.collection, modal.name);
            await load();
          }}
        >
          Drop full-text index <b>{modal.name}</b> of {modal.collection}? Searches over its units then read the documents
          instead, more slowly, until it is created again.
        </ConfirmDialog>
      )}
      {modal?.kind === "defer" && (
        <ConfirmDialog
          title="Defer the value index"
          action="Defer"
          danger={false}
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.deferValueIndex(database, modal.collection);
            await load();
          }}
        >
          Turn off the value index of <b>{modal.collection}</b> for a big import? Documents stored next go in several times
          faster. Queries give the same answers, more slowly, until the index is built: by you, or by the server once the
          database has been idle for five minutes.
        </ConfirmDialog>
      )}
      {modal?.kind === "build" && (
        <ConfirmDialog
          title="Build value indexes"
          action="Build"
          danger={false}
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.buildValueIndexes(database, modal.collection);
            setNotice({ kind: "ok", text: `Built the deferred value indexes of ${database}.` });
            await load();
          }}
        >
          Build every deferred value index of <b>{database}</b> now? Writes to the whole database wait until it is done;
          reads go on.
        </ConfirmDialog>
      )}
    </>
  );
}

function ValueState({ c }: { c: CollectionIndexes }) {
  if (!c.valueIndex) return <span className="faint">Off</span>;
  if (c.valueIndexDeferred) return <span className="chip copper">Deferred</span>;
  return <span>On</span>;
}

/** One collection: its value index and full-text indexes, with actions. */
function Detail({
  c,
  mayWrite,
  mayManage,
  mayBuild,
  onNew,
  onDrop,
  onDefer,
  onBuild,
}: {
  c: CollectionIndexes;
  mayWrite: boolean;
  mayManage: boolean;
  mayBuild: boolean;
  onNew: () => void;
  onDrop: (name: string) => void;
  onDefer: () => void;
  onBuild: () => void;
}) {
  return (
    <section className="panel preview" aria-label={`Indexes of ${c.collection}`}>
      <div className="preview-head">
        <Icon name="index" size={16} />
        <span className="title">{c.collection}</span>
      </div>
      <div className="admin-body">
        <h2 className="label">Value index</h2>
        <p className="admin-text">
          {!c.valueIndex
            ? "Off: this collection was created without one. Lookups by value use the path index."
            : c.valueIndexDeferred
              ? "Deferred for an import: documents are stored without value entries. Queries give the same answers, more slowly, until it is built."
              : "On: element and attribute values are indexed as documents are stored."}
        </p>
        {c.valueIndex && (
          <div className="row-actions start">
            {!c.valueIndexDeferred && mayWrite && (
              <button type="button" className="btn" onClick={onDefer}>
                Defer for an import
              </button>
            )}
            {c.valueIndexDeferred && mayBuild && (
              <button type="button" className="btn primary" onClick={onBuild}>
                Build now
              </button>
            )}
          </div>
        )}
        <h2 className="label">Full-text indexes</h2>
        {c.fullText.length === 0 && <p className="admin-text faint">None. ft:search reads the documents directly.</p>}
        {c.fullText.map((f) => (
          <FullTextCard key={f.name} f={f} onDrop={mayManage ? () => onDrop(f.name) : undefined} />
        ))}
        {mayManage && (
          <div>
            <button type="button" className="btn" onClick={onNew}>
              <Icon name="plus" size={14} />
              New full-text index
            </button>
          </div>
        )}
      </div>
    </section>
  );
}

function FullTextCard({ f, onDrop }: { f: FullText; onDrop?: () => void }) {
  const added = f.inline?.join(", ") ?? "";
  let inline = "TEI defaults";
  if (f.replaceInline) inline = `${added || "none"}, instead of the TEI defaults`;
  else if (added) inline = `TEI defaults and ${added}`;
  return (
    <div className="index-card" role="group" aria-label={`Full-text index ${f.name}`}>
      <div className="index-card-head">
        <span className="mono">{f.name}</span>
        {onDrop && (
          <button type="button" className="btn ghost icon tiny" aria-label={`Drop full-text index ${f.name}`} title="Drop" onClick={onDrop}>
            <Icon name="trash" size={13} />
          </button>
        )}
      </div>
      <dl className="facts index-facts">
        <dt>Units</dt>
        <dd className="mono">{f.units.join(", ")}</dd>
        <dt>Language</dt>
        <dd>
          {languageName(f.language ?? "")}
          {f.noLatinRules && " · no medieval Latin rules"}
        </dd>
        <dt>Inline</dt>
        <dd>{inline}</dd>
        {!!f.skip?.length && (
          <>
            <dt>Skipped</dt>
            <dd className="mono">{f.skip.join(", ")}</dd>
          </>
        )}
      </dl>
    </div>
  );
}

function FullTextDialog({
  collection,
  onSubmit,
  onClose,
}: {
  collection: string;
  onSubmit: (name: string, index: FullTextIndex) => Promise<void>;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  const [units, setUnits] = useState("");
  const [language, setLanguage] = useState<NonNullable<FullTextIndex["language"]>>("");
  const [inline, setInline] = useState("");
  const [replaceInline, setReplaceInline] = useState(false);
  const [skip, setSkip] = useState("");
  const [latinRules, setLatinRules] = useState(true);
  return (
    <FormDialog
      title={`New full-text index on ${collection}`}
      action="Create"
      valid={!!name.trim() && words(units).length > 0}
      onClose={onClose}
      onSubmit={() =>
        onSubmit(name.trim(), {
          units: words(units),
          language,
          inline: words(inline),
          replaceInline,
          skip: words(skip),
          noLatinRules: !latinRules,
        })
      }
    >
      <label className="field">
        <span>Name</span>
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="off" placeholder="entries" />
      </label>
      <label className="field">
        <span>
          Units <span className="hint">· each match is one search result</span>
        </span>
        <input className="input mono" value={units} onChange={(e) => setUnits(e.target.value)} spellCheck={false} placeholder="//entry, //sense/example" />
      </label>
      <label className="field">
        <span>Language of text without xml:lang</span>
        <select className="input" value={language} onChange={(e) => setLanguage(e.target.value as typeof language)}>
          {LANGUAGES.map((l) => (
            <option key={l.code} value={l.code}>
              {l.name}
            </option>
          ))}
        </select>
      </label>
      <label className="field">
        <span>
          Inline elements <span className="hint">· their text joins the words around it</span>
        </span>
        <input className="input mono" value={inline} onChange={(e) => setInline(e.target.value)} spellCheck={false} placeholder="seg, hi" />
      </label>
      <label className="check">
        <input type="checkbox" checked={replaceInline} onChange={(e) => setReplaceInline(e.target.checked)} />
        Use only these, not the TEI defaults
      </label>
      <label className="field">
        <span>
          Skipped elements <span className="hint">· their text is left out</span>
        </span>
        <input className="input mono" value={skip} onChange={(e) => setSkip(e.target.value)} spellCheck={false} placeholder="note" />
      </label>
      <label className="check">
        <input type="checkbox" checked={latinRules} onChange={(e) => setLatinRules(e.target.checked)} />
        Medieval Latin spelling rules for Latin text
      </label>
      <div className="faint">Element names are written hi, Q{"{uri}"}hi, *:hi or *. The index is built for the stored documents now.</div>
    </FormDialog>
  );
}
