// Runs Urdr's validators (urdr-validate-wasm, decision
// `offline-validation`) off the page's thread, so a large schema such as
// tei_all.rng compiling for a second does not freeze the editor. The
// same module runs stylesheets (decision `offline-transform`). Each
// message is one request as JSON, for the module's `validate` or, with
// `op: "transform"`, its `transform`; each answer the result as JSON.

interface Glue {
  default(): Promise<unknown>;
  validate(request: string): string;
  transform?(request: string): string;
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

self.onmessage = async (e: MessageEvent<{ id: number; op?: "validate" | "transform"; request: string }>) => {
  const { id, op, request } = e.data;
  try {
    const glue = await load();
    if (op === "transform" && !glue.transform) throw new Error("this Studio's module cannot run stylesheets; build it again with `npm run validator`");
    self.postMessage({ id, report: op === "transform" ? glue.transform!(request) : glue.validate(request) });
  } catch (err) {
    self.postMessage({ id, error: err instanceof Error ? err.message : String(err) });
  }
};
