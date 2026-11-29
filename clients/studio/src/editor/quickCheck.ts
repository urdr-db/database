// The checks that run after each pause in typing, before the schema
// check: is the text well-formed, and do its ids and references hold.
// Both read the whole text, which in a document of several megabytes
// takes hundreds of milliseconds, so they run in a worker of their own
// (`validator/worker.ts`), not on the page's thread where they would
// freeze the editor. The well-formedness check there is Urdr's own XML
// parser, the one the server uses, compiled to WebAssembly (decision
// `offline-validation`). A worker of its own, not the schema check's: a
// schema check of a large document takes seconds, and these must not
// wait behind it.
//
// A Studio built without the validator module checks on the page, with
// the browser's XML parser, as before.

import type { Problem } from "./xmlcheck";
import { checkWellFormed } from "./xmlcheck";
import { checkReferences, markReference, type ReferenceKinds } from "./xmlrefs";
import { VALIDATOR_BUILT } from "../validator/available";

/** What a quick check found. */
export interface QuickReport {
  /** The first well-formedness error, if any. */
  wellFormed: Problem[];
  /** The id and reference problems; empty when the text is not
   * well-formed or references were not asked for. */
  references: Problem[];
}

/** The answer the worker gives to a `quick` request. */
export interface QuickAnswer {
  wellFormed: Problem[];
  references: (Problem & { kinds: ReferenceKinds })[];
}

let worker: Worker | undefined;
let next = 0;
const waiting = new Map<number, { resolve: (a: QuickAnswer) => void; reject: (e: Error) => void }>();

function call(text: string, references: boolean): Promise<QuickAnswer> {
  if (!worker) {
    worker = new Worker(new URL("../validator/worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = (e: MessageEvent<{ id: number; report?: string; error?: string }>) => {
      const w = waiting.get(e.data.id);
      waiting.delete(e.data.id);
      if (e.data.error !== undefined) w?.reject(new Error(e.data.error));
      else w?.resolve(JSON.parse(e.data.report ?? "{}") as QuickAnswer);
    };
  }
  const id = ++next;
  return new Promise((resolve, reject) => {
    waiting.set(id, { resolve, reject });
    worker!.postMessage({ id, op: "quick", request: JSON.stringify({ text, references }) });
  });
}

/** Starts the worker and its module ahead of the first check, so that
 * opening a document does not wait for the module to load. */
export function warmQuickCheck() {
  if (VALIDATOR_BUILT && !worker) void call("<x/>", false).catch(() => undefined);
}

/** Checks `text` for well-formedness and, with `references`, its ids and
 * references, off the page's thread where it can. */
export async function quickCheck(text: string, references: boolean): Promise<QuickReport> {
  if (!/\S/.test(text)) return { wellFormed: [{ severity: "error", message: "The document is empty", line: 1, column: 1, source: "well-formedness" }], references: [] };
  if (VALIDATOR_BUILT) {
    try {
      const a = await call(text, references);
      return { wellFormed: a.wellFormed, references: a.references.map(({ kinds, ...p }) => markReference(p, kinds)) };
    } catch {
      // A worker that could not start: checked on the page below.
    }
  }
  const wellFormed = checkWellFormed(text);
  return { wellFormed, references: !wellFormed.length && references ? checkReferences(text) : [] };
}
