// Runs Urdr's validators (urdr-validate-wasm, decision
// `offline-validation`) off the page's thread, so a large schema such as
// tei_all.rng compiling for a second does not freeze the editor. The
// same module runs stylesheets (decision `offline-transform`). Each
// message is one request as JSON, for the module's `validate` or, with
// `op`, the export it names: `transform`, `outline` (a schema's outline
// for suggestions), or `checkXquery`, `checkXpath` and `checkXslt` (static
// checks as you type); each answer the result as JSON. Op `quick` is
// the editor's own check after each pause in typing (`quickCheck.ts`):
// well-formedness with Urdr's parser, and the ids and references.

interface Glue {
  default(): Promise<unknown>;
  validate(request: string): string;
  transform?(request: string): string;
  outline?(request: string): string;
  checkXquery?(request: string): string;
  checkXpath?(request: string): string;
  checkXslt?(request: string): string;
}

import { checkReferences, referenceKinds } from "../editor/xmlrefs";
import type { Problem } from "../editor/xmlcheck";
import type { QuickAnswer } from "../editor/quickCheck";

/** The exports a message may name besides `validate`. */
export type Op = "transform" | "outline" | "checkXquery" | "checkXpath" | "checkXslt";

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

/** The well-formedness problem in `text`, read by Urdr's parser through
 * the module's `validate`: a document that does not parse fails with
 * `DOC0001` and the byte it stopped at. No schema files are given, so a
 * document that names one only lists it as needed. */
function wellFormed(glue: Glue, text: string): Problem[] {
  const answer = JSON.parse(glue.validate(JSON.stringify({ document: text, base: "urn:urdr:studio:check", schema: "", files: {} }))) as { error?: { code: string; message: string } };
  if (answer.error?.code !== "DOC0001") return [];
  const m = /^([\s\S]*?)\s*\(at byte (\d+)\)$/.exec(answer.error.message);
  const at = m ? byteToIndex(text, Number(m[2])) : 0;
  const lineStart = text.lastIndexOf("\n", at - 1) + 1;
  let line = 1;
  for (let i = text.indexOf("\n"); i !== -1 && i < at; i = text.indexOf("\n", i + 1)) line++;
  const message = (m?.[1] ?? answer.error.message).trim();
  return [{ severity: "error", message: message ? message[0]!.toUpperCase() + message.slice(1) : "The document is not well-formed", line, column: at - lineStart + 1, source: "well-formedness" }];
}

function quick(glue: Glue, request: string): string {
  const { text, references } = JSON.parse(request) as { text: string; references: boolean };
  const problems = wellFormed(glue, text);
  const answer: QuickAnswer = {
    wellFormed: problems,
    references: !problems.length && references ? checkReferences(text).map((p) => ({ ...p, kinds: referenceKinds(p) })) : [],
  };
  return JSON.stringify(answer);
}

// Absent when Studio was built without the module (`npm run validator`).
const modules = import.meta.glob<Glue>("./pkg/urdr_validate_wasm.js");

let ready: Promise<Glue> | undefined;

function load(): Promise<Glue> {
  ready ??= (async () => {
    const entry = Object.values(modules)[0];
    if (!entry) throw new Error("this Studio was built without its schema validator");
    const glue = await entry();
    await glue.default();
    return glue;
  })();
  return ready;
}

self.onmessage = async (e: MessageEvent<{ id: number; op?: "validate" | "quick" | Op; request: string }>) => {
  const { id, op, request } = e.data;
  try {
    const glue = await load();
    if (op === "quick") {
      self.postMessage({ id, report: quick(glue, request) });
      return;
    }
    const run = op && op !== "validate" ? glue[op] : glue.validate;
    if (!run) throw new Error(`this Studio's module has no ${op}; build it again with \`npm run validator\``);
    self.postMessage({ id, report: run(request) });
  } catch (err) {
    self.postMessage({ id, error: err instanceof Error ? err.message : String(err) });
  }
};
