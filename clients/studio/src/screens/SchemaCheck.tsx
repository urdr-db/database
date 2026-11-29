// Checking stored documents against their schema from Browse (track
// Studio, decision `studio-transform-check`): one document, or every XML
// document of a collection. Studio reads each document and sends it to
// the server's validator with Validate (decision `validate-request`), a
// few at a time, and lists what each check found, with every issue at its
// line. Nothing is stored or changed.
import { useEffect, useRef, useState } from "react";
import type { Client, DocumentRef } from "@urdr/client";
import { Dialog } from "../components/Dialog";
import { Icon } from "../components/Icon";
import { locateAll } from "../editor/xmlcheck";

/** What to check: a document, or a database or collection. */
export interface CheckTarget {
  database: string;
  /** The document's or collection's path; empty for a whole database. */
  path: string;
  document: boolean;
}

interface Issue {
  line?: number;
  column?: number;
  message: string;
  constraint: string;
}

interface Checked {
  ref: DocumentRef;
  status: "valid" | "invalid" | "unchecked" | "failed";
  schemas: string[];
  note: string;
  issues: Issue[];
}

/** Documents checked at the same time. */
const AT_ONCE = 4;
/** Issues listed for one document before "and N more". */
const ISSUES_SHOWN = 20;

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const basename = (path: string) => path.slice(path.lastIndexOf("/") + 1);

export function SchemaCheck({
  client,
  target,
  onOpen,
  onClose,
}: {
  client: Client;
  target: CheckTarget;
  /** Opens a document in the editor, which checks it as it is edited. */
  onOpen(ref: DocumentRef): void;
  onClose(): void;
}) {
  const [schema, setSchema] = useState("");
  const [deep, setDeep] = useState(true);
  const [phase, setPhase] = useState<"ready" | "listing" | "checking" | "done" | "cancelled" | "failed">("ready");
  const [error, setError] = useState<string>();
  const [total, setTotal] = useState(0);
  const [results, setResults] = useState<(Checked | undefined)[]>([]);
  const [onlyProblems, setOnlyProblems] = useState(false);
  const stop = useRef<AbortController | undefined>(undefined);
  useEffect(() => () => stop.current?.abort(), []);

  const where = target.document ? target.path : [target.database, target.path].filter(Boolean).join("/");

  /** Every XML document under the target, sub-collections first if asked. */
  const collect = async (signal: AbortSignal): Promise<DocumentRef[]> => {
    if (target.document) return [{ database: target.database, path: target.path }];
    const refs: DocumentRef[] = [];
    const queue = [target.path];
    while (queue.length && !signal.aborted) {
      const path = queue.shift()!;
      const listing = await client.listCollection(target.database, path);
      for (const r of listing.resources) if (r.kind === "xml") refs.push({ database: target.database, path: path ? `${path}/${r.name}` : r.name });
      if (deep) queue.push(...listing.collections);
      setTotal(refs.length);
    }
    return refs;
  };

  const checkOne = async (ref: DocumentRef): Promise<Checked> => {
    try {
      const text = await client.retrieveDocumentText(ref.database, ref.path);
      const report = await client.validate(ref.database, ref.path, text, schema.trim() ? { schema: schema.trim() } : {});
      const places = locateAll(text, report.issues.map((i) => i.path));
      return {
        ref,
        status: report.status === "no-schema" ? "unchecked" : report.status,
        schemas: report.schemas,
        note: report.note,
        issues: report.issues.map((i, n) => ({ ...places[n], message: i.message, constraint: i.constraint })),
      };
    } catch (e) {
      return { ref, status: "failed", schemas: [], note: message(e), issues: [] };
    }
  };

  const start = async () => {
    stop.current?.abort();
    const abort = new AbortController();
    stop.current = abort;
    setError(undefined);
    setResults([]);
    setTotal(0);
    setPhase("listing");
    let refs: DocumentRef[];
    try {
      refs = await collect(abort.signal);
    } catch (e) {
      setError(message(e));
      setPhase("failed");
      return;
    }
    if (abort.signal.aborted) return setPhase("cancelled");
    setTotal(refs.length);
    setResults(new Array<Checked | undefined>(refs.length).fill(undefined));
    setPhase("checking");
    let next = 0;
    const worker = async () => {
      while (next < refs.length && !abort.signal.aborted) {
        const i = next++;
        const checked = await checkOne(refs[i]!);
        if (abort.signal.aborted) return;
        setResults((r) => {
          const copy = r.slice();
          copy[i] = checked;
          return copy;
        });
      }
    };
    await Promise.all(Array.from({ length: Math.min(AT_ONCE, refs.length) }, worker));
    setPhase(abort.signal.aborted ? "cancelled" : "done");
  };

  const done = results.filter((r): r is Checked => !!r);
  const count = (s: Checked["status"]) => done.filter((r) => r.status === s).length;
  const shown = onlyProblems ? done.filter((r) => r.status !== "valid") : done;
  const busy = phase === "listing" || phase === "checking";

  const summary = [
    `Checked ${done.length} of ${total} ${total === 1 ? "document" : "documents"}`,
    count("valid") && `${count("valid")} valid`,
    count("invalid") && `${count("invalid")} invalid`,
    count("unchecked") && `${count("unchecked")} not checked`,
    count("failed") && `${count("failed")} failed`,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <Dialog title={target.document ? `Check ${basename(target.path)} against its schema` : "Check documents against their schema"} wide onClose={onClose}>
      <form
        className="dialog-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy) void start();
        }}
      >
        <div className="dialog-text">
          {target.document ? (
            <>
              Checks <span className="mono">{where}</span> as it is stored. Nothing is changed.
            </>
          ) : (
            <>
              Checks every XML document in <span className="mono">{where}</span> as it is stored, a few at a time. Each one is read and sent to the
              server&apos;s validator, so a large collection takes a while. Nothing is changed.
            </>
          )}
        </div>
        <label className="field">
          <span>
            Schema <span className="hint">optional</span>
          </span>
          <input
            className="input mono"
            value={schema}
            onChange={(e) => setSchema(e.target.value)}
            placeholder="Each document's own schema hint"
            spellCheck={false}
            autoCapitalize="off"
            disabled={busy}
          />
        </label>
        {!target.document && (
          <label className="check">
            <input type="checkbox" checked={deep} onChange={(e) => setDeep(e.target.checked)} disabled={busy} />
            Include sub-collections
          </label>
        )}
        {error && (
          <div className="notice error" role="alert">
            {error}
          </div>
        )}
        {phase !== "ready" && phase !== "failed" && (
          <div className="check-summary">
            <span role="status">
              {phase === "listing" ? `Finding documents… ${total} so far` : summary}
              {phase === "cancelled" && " · cancelled"}
            </span>
            {done.length > 0 && (
              <label className="check" style={{ marginLeft: "auto" }}>
                <input type="checkbox" checked={onlyProblems} onChange={(e) => setOnlyProblems(e.target.checked)} />
                Only show problems
              </label>
            )}
          </div>
        )}
        {phase === "done" && total === 0 && <div className="placeholder">There are no XML documents here.</div>}
        {shown.length > 0 && (
          <ul className="check-results" aria-label="Schema check results">
            {shown.map((r) => (
              <li key={r.ref.path} className={`check-result ${r.status}`}>
                <div className="check-result-head">
                  {r.status === "valid" ? <Icon name="xml" badge="check" size={14} /> : <Icon name="alert" size={14} />}
                  <span className="mono path" title={r.ref.path}>
                    {target.document ? basename(r.ref.path) : r.ref.path}
                  </span>
                  <span className="verdict">
                    {r.status === "valid"
                      ? `Valid against ${r.schemas.map(basename).join(", ")}`
                      : r.status === "invalid"
                        ? `${r.issues.length} ${r.issues.length === 1 ? "issue" : "issues"}`
                        : r.status === "unchecked"
                          ? `Not checked: ${r.note}`
                          : `Failed: ${r.note}`}
                  </span>
                  <button type="button" className="btn ghost" aria-label={`Open ${r.ref.path}`} title="Open in the editor" onClick={() => onOpen(r.ref)}>
                    Open
                  </button>
                </div>
                {r.issues.length > 0 && (
                  <ul className="issues">
                    {r.issues.slice(0, ISSUES_SHOWN).map((i, n) => (
                      <li key={n}>
                        <span className="where">{i.line ? `line ${i.line}, column ${i.column}` : "place not found"}</span>
                        {i.constraint && <span className="constraint mono">{i.constraint}</span>}
                        <span className="text">{i.message}</span>
                      </li>
                    ))}
                    {r.issues.length > ISSUES_SHOWN && <li className="more">and {r.issues.length - ISSUES_SHOWN} more; open the document to see them all.</li>}
                  </ul>
                )}
              </li>
            ))}
          </ul>
        )}
        <div className="buttons">
          <button type="button" className="btn form" onClick={onClose}>
            Close
          </button>
          {busy ? (
            <button type="button" className="btn form" onClick={() => stop.current?.abort()}>
              <Icon name="stop" size={14} />
              Cancel
            </button>
          ) : (
            <button type="submit" className="btn form primary">
              {phase === "ready" ? "Check" : "Check again"}
            </button>
          )}
        </div>
      </form>
    </Dialog>
  );
}
