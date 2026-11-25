// Checks a project file against the schemas it names, in the browser, with
// Urdr's own validators compiled to WebAssembly (decision
// `offline-validation`). It needs no server: the offline app checks
// documents too, and a project file, which the server cannot see, is
// always checked this way.
//
// The validators read schemas synchronously, but Studio finds them
// asynchronously, so a check is a conversation: the validator lists the
// addresses it needed and was not given, Studio finds them, and the
// validator checks again. A project's own file comes first; else a web
// address is downloaded over https and kept (decision
// `offline-validation`). An `http:` address is fetched over https, since
// a browser refuses plain http on a secure page.

import { readFile } from "../lib/projects";
import { VALIDATOR_BUILT } from "../validator/available";

/** One issue, as the server's `Validate` reports it. */
export interface OfflineIssue {
  constraint: string;
  path: string;
  message: string;
  language: "xsd" | "relax-ng" | "schematron" | "dtd";
  severity: "error" | "warning" | "info";
}

/** A report, in the shape of the TypeScript client's `ValidationReport`. */
export interface OfflineReport {
  status: "valid" | "invalid" | "no-schema";
  schemas: string[];
  issues: OfflineIssue[];
  note: string;
  languages: string[];
}

/** The scheme project files are named under: `project:/folder/file.xml`. */
export const PROJECT_SCHEME = "project:/";

/** How many rounds of finding schemas a check takes at most: a schema
 * that includes another that includes another, and so on. */
const ROUNDS = 12;

/** The web cache downloaded schemas are kept in. */
const CACHE = "urdr-schemas";

export { VALIDATOR_BUILT };

let worker: Worker | undefined;
let next = 0;
const waiting = new Map<number, { resolve: (report: string) => void; reject: (e: Error) => void }>();

function call(request: unknown): Promise<string> {
  if (!worker) {
    worker = new Worker(new URL("../validator/worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = (e: MessageEvent<{ id: number; report?: string; error?: string }>) => {
      const w = waiting.get(e.data.id);
      waiting.delete(e.data.id);
      if (e.data.error !== undefined) w?.reject(new Error(e.data.error));
      else w?.resolve(e.data.report ?? "{}");
    };
  }
  const id = ++next;
  return new Promise((resolve, reject) => {
    waiting.set(id, { resolve, reject });
    worker!.postMessage({ id, request: JSON.stringify(request) });
  });
}

/** Where a missing file was looked for, for the report's note. */
export type Found = { text: string } | { missing: string };

/** The file at `uri`, a schema or a stylesheet's module or document: a
 * project file, or a download kept in the cache. */
export async function find(project: string | undefined, uri: string): Promise<Found> {
  if (uri.startsWith(PROJECT_SCHEME)) {
    if (project === undefined) return { missing: `${uri.slice(PROJECT_SCHEME.length)} is not found: no project is open` };
    const file = await readFile({ project, path: decodeURI(uri.slice(PROJECT_SCHEME.length)) });
    return file ? { text: file.text } : { missing: `${uri.slice(PROJECT_SCHEME.length)} is not in the project` };
  }
  if (/^https?:\/\//i.test(uri)) return download(uri.replace(/^http:/i, "https:"));
  return { missing: `${uri} is not a project file or a web address` };
}

async function download(url: string): Promise<Found> {
  const cache = "caches" in globalThis ? await caches.open(CACHE).catch(() => undefined) : undefined;
  const kept = await cache?.match(url);
  if (kept) return { text: await kept.text() };
  try {
    const response = await fetch(url, { credentials: "omit" });
    if (!response.ok) return { missing: `${url} answered ${response.status}` };
    const text = await response.text();
    await cache?.put(url, new Response(text, { headers: { "content-type": "text/plain" } })).catch(() => undefined);
    return { text };
  } catch {
    // A site without https, one that does not let browsers download from
    // it (no CORS), or no network.
    return { missing: `${url} could not be downloaded; add the schema to the project instead` };
  }
}

/** Checks `text`, the project file at `path`, against the schemas it names.
 * Throws with the validator's message when the check cannot be made, such
 * as a schema that is not usable. */
export async function checkOffline(project: string, path: string, text: string): Promise<OfflineReport> {
  const files: Record<string, string> = {};
  const missing = new Map<string, string>();
  const request = { document: text, base: `${PROJECT_SCHEME}${encodeURI(path)}`, files };
  for (let round = 0; round < ROUNDS; round++) {
    const answer = JSON.parse(await call(request)) as (OfflineReport & { needed: string[] }) | { error: { code: string; message: string } };
    if ("error" in answer) throw new Error(answer.error.message);
    const asked = answer.needed.filter((u) => !(u in files) && !missing.has(u));
    if (asked.length === 0) {
      const notes = [answer.note, ...missing.values()].filter(Boolean);
      return { status: answer.status, schemas: answer.schemas, issues: answer.issues, note: notes.join("; "), languages: answer.languages };
    }
    for (const uri of asked) {
      const found = await find(project, uri);
      if ("text" in found) files[uri] = found.text;
      else missing.set(uri, found.missing);
    }
  }
  throw new Error("the schemas name each other too many times over");
}
