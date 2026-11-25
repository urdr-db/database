// Runs a stylesheet in the browser, with Urdr's own XSLT processor in the
// validators' WebAssembly module (decision `offline-transform`): a
// project's stylesheet tab runs while Studio is not logged in, and gives
// the outputs, messages and error codes the server's Transform would.
//
// As a check finds its schemas, a run is a conversation: the module lists
// the modules (`xsl:include`, `xsl:import`) and documents (`fn:doc`) it
// needed and was not given, Studio reads them from the project, and the
// module runs again. A run has its own worker, apart from the checks', so
// that Cancel and the tab's timeout end it by ending the worker.

import { find, PROJECT_SCHEME } from "./offlineCheck";
import type { Output } from "../lib/transform";

/** What a run is given, besides the files it reads. */
export interface OfflineTransform {
  /** The stylesheet's text, and the address it is read as at. */
  stylesheet: string;
  base: string;
  /** The source document's text and address; none for an initial template. */
  source?: string;
  sourceBase?: string;
  parameters: Record<string, string>;
  initialTemplate?: string;
  initialMode?: string;
  assertions: boolean;
}

/** A run that ended with outputs: the principal one first. */
export interface OfflineResult {
  outputs: Output[];
  messages: string[];
}

/** A run that failed, with the code and message the server's Transform
 * would give, and the messages made before it failed. */
export class OfflineTransformError extends Error {
  constructor(
    readonly code: string,
    message: string,
    readonly messages: string[],
  ) {
    super(message);
    this.name = "OfflineTransformError";
  }
}

/** How many rounds of reading files a run takes at most. */
const ROUNDS = 24;

type Answer =
  | { outputs: (Output & { encoding: string })[]; messages: string[] }
  | { error: { code: string; message: string }; messages: string[]; needed: string[] };

let worker: Worker | undefined;
let next = 0;
const waiting = new Map<number, { resolve: (answer: string) => void; reject: (e: Error) => void }>();

/** Ends the worker, and with it a run still going. */
function stop(reason: Error) {
  worker?.terminate();
  worker = undefined;
  for (const w of waiting.values()) w.reject(reason);
  waiting.clear();
}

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
    worker!.postMessage({ id, op: "transform", request: JSON.stringify(request) });
  });
}

/** Runs `run`, reading what it needs from `project` (or the web). Throws
 * an [`OfflineTransformError`] when the stylesheet fails, and an
 * `AbortError` when `signal` aborts or `timeoutMs` (0 for none) passes. */
export async function transformOffline(run: OfflineTransform, project: string | undefined, signal: AbortSignal, timeoutMs: number): Promise<OfflineResult> {
  const files: Record<string, string> = {};
  const missing = new Map<string, string>();
  const now = new Date();
  const request = { ...run, files, now: { millis: now.getTime(), offset: -now.getTimezoneOffset() } };
  const abort = () => stop(new DOMException("The run was cancelled", "AbortError"));
  signal.addEventListener("abort", abort);
  const timer = timeoutMs > 0 ? setTimeout(() => stop(new DOMException(`The run took longer than its timeout`, "TimeoutError")), timeoutMs) : undefined;
  try {
    signal.throwIfAborted();
    for (let round = 0; round < ROUNDS; round++) {
      const answer = JSON.parse(await call(request)) as Answer;
      if (!("error" in answer)) return { outputs: answer.outputs.map(({ href, method, mediaType, text }) => ({ href, method, mediaType, text })), messages: answer.messages };
      const asked = answer.needed.filter((u) => !(u in files) && !missing.has(u));
      if (asked.length === 0) {
        const why = answer.needed.map((u) => missing.get(u)).filter(Boolean);
        throw new OfflineTransformError(answer.error.code, [answer.error.message, ...why].join("; "), answer.messages);
      }
      for (const uri of asked) {
        const found = await find(project, uri);
        if ("text" in found) files[uri] = found.text;
        else missing.set(uri, found.missing);
      }
    }
    throw new Error("the stylesheet's modules and documents name each other too many times over");
  } finally {
    clearTimeout(timer);
    signal.removeEventListener("abort", abort);
  }
}

/** The address a project file is read as at, by the module. */
export function projectUri(path: string): string {
  return `${PROJECT_SCHEME}${encodeURI(path)}`;
}
