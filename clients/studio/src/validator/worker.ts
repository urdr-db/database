// Runs Urdr's validators (urdr-validate-wasm, decision
// `offline-validation`) off the page's thread, so a large schema such as
// tei_all.rng compiling for a second does not freeze the editor. Each
// message is one request as JSON; each answer the report as JSON.

interface Glue {
  default(): Promise<unknown>;
  validate(request: string): string;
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

self.onmessage = async (e: MessageEvent<{ id: number; request: string }>) => {
  const { id, request } = e.data;
  try {
    const glue = await load();
    self.postMessage({ id, report: glue.validate(request) });
  } catch (err) {
    self.postMessage({ id, error: err instanceof Error ? err.message : String(err) });
  }
};
