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
// a browser refuses plain http on a secure page. The desktop app's window
// may contact only the app, so there the app downloads it (`desktop.ts`).
// A hint that names a TEI ODD names the RELAX NG schema it compiles to
// instead (`odd.ts`).

import type { SchemaOutline } from "@urdr/client";
import { readFile } from "../lib/projects";
import type { Op } from "../validator/worker";
import { compileOdd, ODD_RNG, rewriteOddModels, shippedFile, TEI_SCHEME, teiFile } from "./odd";
import { normalizeOutline, outputSchemas, SCHEMAS_SCHEME, SHIPPED_PARTS, stylesheetOutline, XHTML_NS } from "./xslComplete";
import { VALIDATOR_BUILT } from "../validator/available";
import { DESKTOP } from "../lib/app";
import { downloadSchema } from "../lib/desktop";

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

function call(request: unknown, op?: Op): Promise<string> {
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
    worker!.postMessage({ id, op, request: JSON.stringify(request) });
  });
}

/** Where a missing file was looked for, for the report's note. */
export type Found = { text: string } | { missing: string };

/** The file at `uri`, a schema or a stylesheet's module or document: a
 * project file, or a download kept in the cache. */
export async function find(project: string | undefined, uri: string): Promise<Found> {
  // The TEI Stylesheets that ship with Studio, and the schema an ODD
  // compiles to (`odd.ts`).
  if (uri.startsWith(TEI_SCHEME)) {
    const text = await teiFile(uri);
    return text === undefined ? { missing: `${uri} is not part of this Studio` } : { text };
  }
  // The schemas that ship with Studio, for stylesheet tabs (xslComplete.ts).
  if (uri.startsWith(SCHEMAS_SCHEME)) {
    const text = await shippedFile(`schemas/${uri.slice(SCHEMAS_SCHEME.length)}`);
    return text === undefined ? { missing: `${uri} is not part of this Studio` } : { text };
  }
  if (uri.startsWith(ODD_RNG)) {
    const odd = uri.slice(ODD_RNG.length);
    try {
      const read = async (u: string) => {
        const f = await find(project, u);
        return "text" in f ? f.text : undefined;
      };
      return { text: await compileOdd(odd, read, project) };
    } catch (e) {
      return { missing: e instanceof Error ? e.message : String(e) };
    }
  }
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
  let text: string;
  if (DESKTOP) {
    try {
      text = await downloadSchema(url);
    } catch (e) {
      return { missing: `${url} ${e instanceof Error ? e.message : String(e)}; add the schema to the project instead` };
    }
  } else {
    try {
      const response = await fetch(url, { credentials: "omit" });
      if (!response.ok) return { missing: `${url} answered ${response.status}` };
      text = await response.text();
    } catch {
      // A site without https, one that does not let browsers download from
      // it (no CORS), or no network.
      return { missing: `${url} could not be downloaded; add the schema to the project instead` };
    }
  }
  await cache?.put(url, new Response(text, { headers: { "content-type": "text/plain" } })).catch(() => undefined);
  return { text };
}

/** The note a check ends with: the validator's, then why each address it
 * needed was missing. The validator says "the schema X was not found"
 * once for each place a document names X; when Studio knows why X is
 * missing, that reason says it better, so those go, and each note is said
 * once. */
export function joinNotes(note: string, missing: Map<string, string>): string {
  const explained = new Set<string>();
  for (const uri of missing.keys()) {
    explained.add(uri);
    explained.add(uri.replace(/^http:/i, "https:"));
  }
  const notes = [...note.split("; "), ...missing.values()].filter((n) => {
    const m = /^the schema (.+) was not found$/.exec(n);
    return n !== "" && !(m && explained.has(m[1]!));
  });
  return [...new Set(notes)].join("; ");
}

/** Checks `text`, the project file at `path`, against the schemas it names.
 * Throws with the validator's message when the check cannot be made, such
 * as a schema that is not usable. */
export async function checkOffline(project: string, path: string, text: string): Promise<OfflineReport> {
  const files: Record<string, string> = {};
  const missing = new Map<string, string>();
  const request = { document: withOdds(text, path), base: `${PROJECT_SCHEME}${encodeURI(path)}`, files };
  for (let round = 0; round < ROUNDS; round++) {
    const answer = JSON.parse(await call(request)) as (OfflineReport & { needed: string[] }) | { error: { code: string; message: string } };
    if ("error" in answer) throw new Error(answer.error.message);
    const asked = answer.needed.filter((u) => !(u in files) && !missing.has(u));
    if (asked.length === 0) {
      // An ODD's schema is named by the ODD.
      const schemas = answer.schemas.map((u) => (u.startsWith(ODD_RNG) ? u.slice(ODD_RNG.length) : u));
      return { status: answer.status, schemas, issues: answer.issues, note: joinNotes(answer.note, missing), languages: answer.languages };
    }
    for (const uri of asked) {
      const found = await find(project, uri);
      if ("text" in found) files[uri] = found.text;
      else missing.set(uri, found.missing);
    }
  }
  throw new Error("the schemas name each other too many times over");
}

/** The outline of the schema `text`, the project file at `path`, names,
 * for suggestions, quick fixes and hover cards, as the server's
 * DescribeSchema gives it for a stored document. Its `schemas` are
 * `project:/` URIs or web addresses. */
export async function outlineOffline(project: string, path: string, text: string, known: Record<string, string> = {}): Promise<SchemaOutline> {
  const files: Record<string, string> = { ...known };
  const missing = new Map<string, string>();
  const request = { document: withOdds(text, path), base: `${PROJECT_SCHEME}${encodeURI(path)}`, files };
  for (let round = 0; round < ROUNDS; round++) {
    const answer = JSON.parse(await call(request, "outline")) as (SchemaOutline & { needed: string[] }) | { error: { code: string; message: string } };
    if ("error" in answer) throw new Error(answer.error.message);
    const asked = answer.needed.filter((u) => !(u in files) && !missing.has(u));
    if (asked.length === 0) {
      const note = joinNotes(answer.note, missing);
      return { found: answer.found, schemas: answer.schemas, elements: answer.elements, note, httpSchemas: [] };
    }
    for (const uri of asked) {
      const found = await find(project, uri);
      if ("text" in found) files[uri] = found.text;
      else missing.set(uri, found.missing);
    }
  }
  throw new Error("the schemas name each other too many times over");
}

/** The outlines of the schemas that ship with Studio, by file, each read
 * once; a miss is tried again next time. */
const shipped = new Map<string, Promise<SchemaOutline>>();

function shippedOutline(file: string): Promise<SchemaOutline> {
  let p = shipped.get(file);
  if (!p) {
    const doc = `<?xml-model href="${SCHEMAS_SCHEME}${file}" schematypens="http://relaxng.org/ns/structure/1.0"?><x/>`;
    // The files a schema includes, read first: the validator asks for
    // includes over more rounds than it allows.
    const parts = SHIPPED_PARTS[file] ?? [];
    p = Promise.all(parts.map(async (f) => [SCHEMAS_SCHEME + f, await shippedFile(`schemas/${f}`)] as const))
      .then((read) => outlineOffline("", "schemas.xml", doc, Object.fromEntries(read.filter((r): r is readonly [string, string] => r[1] !== undefined))))
      .then((o) => {
      if (!o.found) throw new Error(o.note);
      return o;
    });
    p.catch(() => shipped.delete(file));
    shipped.set(file, p);
  }
  return p;
}

/** The outline of a stylesheet tab, `text`: the XSLT schema's, with the
 * TEI or HTML schema of what it writes (xslComplete.ts). Throws when this
 * Studio was built without the validator or the XSLT schema is missing. */
export async function stylesheetOutlineOffline(text: string): Promise<SchemaOutline> {
  const xslt = await shippedOutline("xslt30.rnc");
  const outputs = await Promise.all(
    outputSchemas(text).map(async (s) => {
      const o = await shippedOutline(s.file).catch(() => undefined);
      return o && { elements: normalizeOutline(o.elements, s.as !== undefined ? XHTML_NS : undefined, s.as), schemas: o.schemas };
    }),
  );
  return stylesheetOutline(xslt, outputs.filter((o) => o !== undefined));
}

/** A problem a static check found: `from`..`to` in the checked text when
 * known, else its line and column (from 1); `uri` when it is in another
 * module. */
export interface StaticProblem {
  code: string;
  message: string;
  from?: number;
  to?: number;
  line: number;
  column: number;
  uri?: string;
}

/** The UTF-16 index in `text` of UTF-8 byte offset `byte`. */
function byteToIndex(text: string, byte: number): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    if (bytes >= byte) return i;
    const c = text.codePointAt(i)!;
    bytes += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
    if (c >= 0x10000) i++;
  }
  return text.length;
}

/** Checks a query or stylesheet in the browser without running it, the
 * text at `uri`, reading the modules it imports or includes with `read`.
 * Throws when this Studio was built without the module. */
export async function staticCheck(kind: "xquery" | "xpath" | "xslt", uri: string, text: string, read: (uri: string) => Promise<string | undefined>): Promise<StaticProblem[]> {
  const op: Op = kind === "xquery" ? "checkXquery" : kind === "xpath" ? "checkXpath" : "checkXslt";
  const files: Record<string, string> = {};
  const missing = new Set<string>();
  const request = { text, uri, files };
  for (let round = 0; round < ROUNDS; round++) {
    const answer = JSON.parse(await call(request, op)) as {
      problems: { code: string; message: string; start: number | null; end: number | null; line: number; column: number; uri: string | null }[];
      needed: string[];
    };
    const asked = answer.needed.filter((u) => !(u in files) && !missing.has(u));
    if (asked.length === 0) {
      return answer.problems.map((p) => ({
        code: p.code,
        message: p.message,
        from: p.start === null ? undefined : byteToIndex(text, p.start),
        to: p.end === null ? undefined : byteToIndex(text, p.end),
        line: p.line,
        column: p.column,
        uri: p.uri ?? undefined,
      }));
    }
    for (const u of asked) {
      const t = await read(u).catch(() => undefined);
      if (t === undefined) missing.add(u);
      else files[u] = t;
    }
  }
  return [];
}

/** `text`, the project file at `path`, with the hints that name an ODD
 * naming the schema it compiles to; the lines stay where they were. */
function withOdds(text: string, path: string): string {
  const base = `${PROJECT_SCHEME}${encodeURI(path)}`;
  return rewriteOddModels(text, (ref) => {
    try {
      return new URL(ref, base).href;
    } catch {
      return ref;
    }
  }).text;
}
