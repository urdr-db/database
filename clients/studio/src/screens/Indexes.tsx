// The index section of the admin screens (work package ST-06): each
// collection's value index state, full-text and range indexes (decision
// `list-indexes`), with declaring and dropping full-text and range indexes,
// switching the value index off and on (decision `index-admin`), and
// deferring and building value indexes (decision `bulk-import`). Actions
// show only for users who may take them; the server still checks each one.
import { useCallback, useEffect, useState } from "react";
import type { Client, CollectionIndexes, FullTextIndex, RangeIndex, RangeKeyType } from "@urdr/client";
import { ConfirmDialog, FormDialog } from "../components/Dialog";
import { Icon } from "../components/Icon";
import { Select } from "../components/Select";
import type { Permissions } from "../lib/perms";

type FullText = CollectionIndexes["fullText"][number];
type Range = CollectionIndexes["range"][number];

const KEY_TYPES: { type: RangeKeyType; name: string }[] = [
  { type: "string", name: "Text (xs:string)" },
  { type: "integer", name: "Whole number (xs:integer)" },
  { type: "decimal", name: "Decimal (xs:decimal)" },
  { type: "double", name: "Floating point (xs:double)" },
  { type: "date", name: "Date (xs:date)" },
  { type: "dateTime", name: "Date and time (xs:dateTime)" },
  { type: "boolean", name: "Yes or no (xs:boolean)" },
];

const typeName = (t: RangeKeyType) => KEY_TYPES.find((k) => k.type === t)?.name ?? t;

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
  | { kind: "new-range"; collection: string }
  | { kind: "drop-range"; collection: string; name: string }
  | { kind: "value-off"; collection: string }
  | { kind: "value-on"; collection: string }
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
                <Select small label="Database" value={database} options={databases.map((d) => ({ value: d, label: d }))} onChange={pick} />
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
                    <th>Range indexes</th>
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
                      <td>{c.range.map((r) => r.name).join(", ") || "—"}</td>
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
            onNewRange={() => setModal({ kind: "new-range", collection: current.collection })}
            onDropRange={(name) => setModal({ kind: "drop-range", collection: current.collection, name })}
            onValueIndex={(on) => setModal({ kind: on ? "value-on" : "value-off", collection: current.collection })}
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
      {modal?.kind === "new-range" && (
        <RangeDialog
          collection={modal.collection}
          onClose={() => setModal(undefined)}
          onSubmit={async (name, index) => {
            await client.createRangeIndex(database, modal.collection, name, index);
            setNotice({ kind: "ok", text: `Created range index ${name} on ${modal.collection}.` });
            await load();
          }}
        />
      )}
      {modal?.kind === "drop-range" && (
        <ConfirmDialog
          title="Drop range index"
          action="Drop"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.dropRangeIndex(database, modal.collection, modal.name);
            await load();
          }}
        >
          Drop range index <b>{modal.name}</b> of {modal.collection}? Queries that used it then read the nodes another way,
          more slowly, until it is created again.
        </ConfirmDialog>
      )}
      {modal?.kind === "value-off" && (
        <ConfirmDialog
          title="Turn off the value index"
          action="Turn off"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.setValueIndex(database, modal.collection, false);
            setNotice({ kind: "ok", text: `Turned off the value index of ${modal.collection}.` });
            await load();
          }}
        >
          Turn off the value index of <b>{modal.collection}</b>? Lookups by value, such as{" "}
          <span className="mono">//term[. = "café"]</span>, then read the path index and the documents instead: the same
          answers, more slowly. Its disk space comes back at the next value index build. Turn it off for a collection you
          only fetch whole documents from.
        </ConfirmDialog>
      )}
      {modal?.kind === "value-on" && (
        <ConfirmDialog
          title="Turn on the value index"
          action="Turn on"
          danger={false}
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.setValueIndex(database, modal.collection, true);
            const [c] = await client.listIndexes(database, modal.collection);
            setNotice({
              kind: "ok",
              text: c?.valueIndexDeferred
                ? `Turned on the value index of ${modal.collection}. The server builds it once ${database} has been idle for five minutes.`
                : `Turned on and built the value index of ${modal.collection}.`,
            });
            await load();
          }}
        >
          Turn on the value index of <b>{modal.collection}</b>?{" "}
          {perms.canManage(database)
            ? "It is built from the documents now; writes to the whole database wait until that is done."
            : "The server builds it from the documents once the database has been idle for five minutes. Queries give the same answers meanwhile."}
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
  onNewRange,
  onDropRange,
  onValueIndex,
}: {
  c: CollectionIndexes;
  mayWrite: boolean;
  mayManage: boolean;
  mayBuild: boolean;
  onNew: () => void;
  onDrop: (name: string) => void;
  onDefer: () => void;
  onBuild: () => void;
  onNewRange: () => void;
  onDropRange: (name: string) => void;
  onValueIndex: (on: boolean) => void;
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
            ? "Off: lookups by value use the path index and read the documents, more slowly."
            : c.valueIndexDeferred
              ? "Waiting to be built: documents are stored without value entries. Queries give the same answers, more slowly, until it is built."
              : "On: element and attribute values are indexed as documents are stored."}
        </p>
        {!c.valueIndex && mayManage && (
          <div className="row-actions start">
            <button type="button" className="btn" onClick={() => onValueIndex(true)}>
              Turn on
            </button>
          </div>
        )}
        {c.valueIndex && (
          <div className="row-actions start">
            {mayManage && (
              <button type="button" className="btn" onClick={() => onValueIndex(false)}>
                Turn off
              </button>
            )}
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
              <Icon name="index" badge="plus" size={14} />
              New full-text index
            </button>
          </div>
        )}
        <h2 className="label">Range indexes</h2>
        {c.range.length === 0 && (
          <p className="admin-text faint">None. Range and sorted lookups read the path and value indexes.</p>
        )}
        {c.range.map((r) => (
          <RangeCard key={r.name} r={r} onDrop={mayManage ? () => onDropRange(r.name) : undefined} />
        ))}
        {mayManage && (
          <div>
            <button type="button" className="btn" onClick={onNewRange}>
              <Icon name="index" badge="plus" size={14} />
              New range index
            </button>
          </div>
        )}
      </div>
    </section>
  );
}

function RangeCard({ r, onDrop }: { r: Range; onDrop?: () => void }) {
  return (
    <div className="index-card" role="group" aria-label={`Range index ${r.name}`}>
      <div className="index-card-head">
        <span className="mono">{r.name}</span>
        {onDrop && (
          <button type="button" className="btn ghost icon tiny" aria-label={`Drop range index ${r.name}`} title="Drop" onClick={onDrop}>
            <Icon name="trash" size={13} />
          </button>
        )}
      </div>
      <dl className="facts index-facts">
        <dt>Target</dt>
        <dd className="mono">{r.target}</dd>
        {r.fields.map((f, i) => (
          <FieldFacts key={i} n={i + 1} count={r.fields.length} f={f} />
        ))}
      </dl>
    </div>
  );
}

function FieldFacts({ n, count, f }: { n: number; count: number; f: RangeIndex["fields"][number] }) {
  return (
    <>
      <dt>{count > 1 ? `Key ${n}` : "Key"}</dt>
      <dd>
        <span className="mono">{f.expr}</span> · {typeName(f.type)}
        {f.collation && (
          <>
            {" "}
            · <span className="mono">{f.collation}</span>
          </>
        )}
      </dd>
    </>
  );
}

interface FieldDraft {
  expr: string;
  type: RangeKeyType;
  collation: string;
}

function RangeDialog({
  collection,
  onSubmit,
  onClose,
}: {
  collection: string;
  onSubmit: (name: string, index: RangeIndex) => Promise<void>;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  const [target, setTarget] = useState("");
  const [fields, setFields] = useState<FieldDraft[]>([{ expr: "", type: "string", collation: "" }]);
  const change = (i: number, patch: Partial<FieldDraft>) =>
    setFields((all) => all.map((f, j) => (j === i ? { ...f, ...patch } : f)));
  return (
    <FormDialog
      title={`New range index on ${collection}`}
      action="Create"
      valid={!!name.trim() && !!target.trim() && fields.every((f) => f.expr.trim())}
      onClose={onClose}
      onSubmit={() =>
        onSubmit(name.trim(), {
          target: target.trim(),
          fields: fields.map((f) => ({
            expr: f.expr.trim(),
            type: f.type,
            ...(f.type === "string" && f.collation.trim() ? { collation: f.collation.trim() } : {}),
          })),
        })
      }
    >
      <label className="field">
        <span>Name</span>
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} spellCheck={false} autoCapitalize="off" placeholder="dates" />
      </label>
      <label className="field">
        <span>
          Target <span className="hint">· the nodes to index</span>
        </span>
        <input className="input mono" value={target} onChange={(e) => setTarget(e.target.value)} spellCheck={false} placeholder="//entry" />
      </label>
      {fields.map((f, i) => (
        <fieldset key={i} className="field-group" aria-label={`Key ${i + 1}`}>
          <label className="field">
            <span>
              {fields.length > 1 ? `Key ${i + 1}` : "Key"} <span className="hint">· an expression from the target node</span>
            </span>
            <input
              className="input mono"
              value={f.expr}
              onChange={(e) => change(i, { expr: e.target.value })}
              spellCheck={false}
              placeholder="@date"
              aria-label={`Key ${i + 1} expression`}
            />
          </label>
          <label className="field">
            <span>Type</span>
            <Select
              label={`Key ${i + 1} type`}
              value={f.type}
              options={KEY_TYPES.map((k) => ({ value: k.type, label: k.name }))}
              onChange={(type) => change(i, { type })}
            />
          </label>
          {f.type === "string" && (
            <label className="field">
              <span>
                Collation <span className="hint">· empty for codepoint order</span>
              </span>
              <input
                className="input mono"
                value={f.collation}
                onChange={(e) => change(i, { collation: e.target.value })}
                spellCheck={false}
                placeholder="http://www.w3.org/2013/collation/UCA?lang=cs"
                aria-label={`Key ${i + 1} collation`}
              />
            </label>
          )}
          {fields.length > 1 && (
            <button type="button" className="btn ghost" onClick={() => setFields((all) => all.filter((_, j) => j !== i))}>
              Remove key {i + 1}
            </button>
          )}
        </fieldset>
      ))}
      <div>
        <button
          type="button"
          className="btn ghost"
          onClick={() => setFields((all) => [...all, { expr: "", type: "string", collation: "" }])}
        >
          Add a key
        </button>
      </div>
      <div className="faint">
        Several keys make a composite key, compared key by key. A value that does not fit its type is left out of the
        index. The index is built for the stored documents now.
      </div>
    </FormDialog>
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
          {f.lemmas && " · with lemmas"}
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
  const [lemmas, setLemmas] = useState(false);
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
          ...(lemmas ? { lemmas: true } : {}),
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
        <Select label="Language of text without xml:lang" value={language} options={LANGUAGES.map((l) => ({ value: l.code, label: l.name }))} onChange={setLanguage} />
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
      <label className="check">
        <input type="checkbox" checked={lemmas} onChange={(e) => setLemmas(e.target.checked)} />
        Also file Czech and Latin words under their lemmas, so lemma searches use the index
      </label>
      <div className="faint">Element names are written hi, Q{"{uri}"}hi, *:hi or *. The index is built for the stored documents now.</div>
    </FormDialog>
  );
}
