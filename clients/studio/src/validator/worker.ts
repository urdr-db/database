// Runs Urdr's validators (urdr-validate-wasm, decision
// `offline-validation`) off the page's thread, so a large schema such as
// tei_all.rng compiling for a second does not freeze the editor. The
// same module runs stylesheets (decision `offline-transform`). Each
// message is one request as JSON, for the module's `validate` or, with
// `op`, the export it names: `transform`, `outline` (a schema's outline
// for suggestions), or `checkXquery`, `checkXpath` and `checkXslt` (static
// checks as you type); each answer the result as JSON.

interface Glue {
  default(): Promise<unknown>;
  validate(request: string): string;
  transform?(request: string): string;
  outline?(request: string): string;
  checkXquery?(request: string): string;
  checkXpath?(request: string): string;
  checkXslt?(request: string): string;
}

/** The exports a message may name besides `validate`. */
export type Op = "transform" | "outline" | "checkXquery" | "checkXpath" | "checkXslt";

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

self.onmessage = async (e: MessageEvent<{ id: number; op?: "validate" | Op; request: string }>) => {
  const { id, op, request } = e.data;
  try {
    const glue = await load();
    const run = op && op !== "validate" ? glue[op] : glue.validate;
    if (!run) throw new Error(`this Studio's module has no ${op}; build it again with \`npm run validator\``);
    self.postMessage({ id, report: run(request) });
  } catch (err) {
    self.postMessage({ id, error: err instanceof Error ? err.message : String(err) });
  }
};
