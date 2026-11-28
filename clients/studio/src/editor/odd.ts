// TEI ODD files as schemas, in the browser. A project file whose
// `<?xml-model?>` names an ODD is checked against the RELAX NG schema the
// ODD compiles to, with the TEI Stylesheets (odd2odd, then odd2relax)
// running on Urðr's own XSLT processor in the browser
// (`offlineTransform.ts`), as the TEI's tools do with Saxon. The ODD's
// Schematron rules come embedded in that schema, and the validator checks
// them too. Suggestions, quick fixes and hover cards use it as well.
//
// Ported from the Urðr-XML VS Code extension (urdr-db/vs-code-extension,
// extension/src/odd.ts), which compiles ODDs the same way; keep the two in
// step.
//
// The TEI Stylesheets and the TEI P5 source (`p5subset.xml`) ship with
// Studio, in `public/tei-stylesheets`, and are read at `file:///urdr-tei/`
// (a `file:` address, since odd2odd reads its TEI source only from `file:`,
// `http(s):` or a path, and gives `tei:` a meaning of its own). They are
// fetched the first time an ODD is compiled, about 5 MB. Compiling takes
// from a few seconds for a small ODD to a few minutes for tei_all, so each
// result is kept by the ODD's text, also between sessions, in the
// browser's cache.

const RNG_NS = "http://relaxng.org/ns/structure/1.0";
const TEI_NS = "http://www.tei-c.org/ns/1.0";

/** Where the TEI Stylesheets are read at. */
export const TEI_SCHEME = "file:///urdr-tei/";

/** The scheme of the schema an ODD compiles to, followed by the ODD's URI. */
export const ODD_RNG = "urdr-odd:rng:";

/** The cache compiled ODDs are kept in between sessions. */
const CACHE = "urdr-odd";

/** Each step may take this long: tei_all takes a few minutes. */
const STEP_TIMEOUT = 15 * 60 * 1000;

function pseudo(data: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const m of data.matchAll(/([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)) out[m[1]!] = m[2] ?? m[3] ?? "";
  return out;
}

/** Whether an `xml-model` names an ODD: by the `.odd` ending, or by the
 * TEI namespace as its schema type. */
function namesOdd(a: Record<string, string>): boolean {
  const href = (a["href"] ?? "").replace(/[?#].*$/, "").toLowerCase();
  if (!href) return false;
  const typens = a["schematypens"];
  if (typens === TEI_NS || a["type"] === "application/tei+xml") return true;
  return href.endsWith(".odd") && (!typens || typens === RNG_NS);
}

const escapeAttr = (s: string) => s.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");

/** The document with each `xml-model` that names an ODD replaced by one
 * that names its RELAX NG schema, taking as many lines so that positions
 * after it stay put; and the ODDs' URIs. */
export function rewriteOddModels(text: string, resolve: (ref: string) => string): { text: string; odds: string[] } {
  const rootAt = text.search(/<[A-Za-z_]/);
  const end = rootAt < 0 ? text.length : rootAt;
  const odds: string[] = [];
  const prolog = text.slice(0, end).replace(/<\?xml-model\s([\s\S]*?)\?>/g, (pi, data: string) => {
    const a = pseudo(data);
    if (!namesOdd(a)) return pi;
    const odd = resolve(a["href"]!);
    odds.push(odd);
    // Keep the line count: a PI may run over several lines.
    const lines = "\n".repeat((pi.match(/\n/g) ?? []).length);
    return `<?xml-model href="${escapeAttr(ODD_RNG + odd)}" schematypens="${RNG_NS}"?>${lines}`;
  });
  return { text: odds.length ? prolog + text.slice(end) : text, odds };
}

/** A file of the TEI Stylesheets that ship with Studio, by its
 * {@link TEI_SCHEME} address; undefined when it is not there. */
export async function teiFile(uri: string): Promise<string | undefined> {
  return shippedFile(`tei-stylesheets/${uri.slice(TEI_SCHEME.length)}`);
}

/** A file that ships with Studio, at `path` under `public/`; undefined
 * when it is not there. */
export async function shippedFile(path: string): Promise<string | undefined> {
  const url = new URL(path, document.baseURI);
  const response = await fetch(url).catch(() => undefined);
  if (response?.ok) return response.text();
  // Offline, before the app's service worker controls the page: its copy.
  const kept = "caches" in globalThis ? await caches.match(url.href, { ignoreSearch: true, ignoreVary: true }).catch(() => undefined) : undefined;
  return kept ? kept.text() : undefined;
}

async function sha256(text: string): Promise<string> {
  const bytes = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)));
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** Reads a file by its absolute URI; undefined when it is not found. */
export type OddReader = (uri: string) => Promise<string | undefined>;

const kept = new Map<string, Promise<string>>();

let progress: ((odd: string) => () => void) | undefined;

/** Registers what is told when an ODD's compile starts (for a note in the
 * status line), and the function it returns when it ends. */
export function onOddCompile(started: ((odd: string) => () => void) | undefined): void {
  progress = started;
}

/** The RELAX NG schema the ODD at `odd` compiles to, with its Schematron
 * rules embedded. Rejects with the reason when it cannot be read or
 * compiled. `started` (by default what {@link onOddCompile} registered) is
 * told when a compile, not a kept result, starts, and the function it
 * returns when it ends. */
export async function compileOdd(odd: string, read: OddReader, project: string | undefined, started = progress): Promise<string> {
  const text = await read(odd).catch(() => undefined);
  if (text === undefined) throw new Error(`The ODD ${odd} cannot be read.`);
  const version = (await teiFile(`${TEI_SCHEME}VERSION`))?.trim() ?? "";
  const key = await sha256(`${version}\n${odd}\n${text}`);
  let p = kept.get(key);
  if (!p) {
    p = fromCache(key).then((hit) => hit ?? run(odd, text, project, key, started));
    p.catch(() => kept.delete(key));
    kept.set(key, p);
  }
  return p;
}

async function fromCache(key: string): Promise<string | undefined> {
  if (!("caches" in globalThis)) return undefined;
  const cache = await caches.open(CACHE).catch(() => undefined);
  const hit = await cache?.match(`https://urdr-odd.invalid/${key}`).catch(() => undefined);
  return hit ? hit.text() : undefined;
}

async function keep(key: string, rng: string): Promise<void> {
  if (!("caches" in globalThis)) return;
  const cache = await caches.open(CACHE).catch(() => undefined);
  await cache?.put(`https://urdr-odd.invalid/${key}`, new Response(rng, { headers: { "content-type": "application/xml" } })).catch(() => undefined);
}

async function run(odd: string, text: string, project: string | undefined, key: string, started?: (odd: string) => () => void): Promise<string> {
  const done = started?.(odd);
  // Loaded here, as the ODD's compile is the only use from this module.
  const { transformOffline, OfflineTransformError } = await import("./offlineTransform");
  try {
    const step = async (name: string, source: string, sourceBase: string, parameters: Record<string, string> = {}) => {
      const base = `${TEI_SCHEME}odds/${name}.xsl`;
      const stylesheet = await teiFile(base);
      if (stylesheet === undefined) throw new Error(`This Studio has no TEI Stylesheets (${name}.xsl)`);
      try {
        const result = await transformOffline({ stylesheet, base, source, sourceBase, parameters, assertions: false }, project, new AbortController().signal, STEP_TIMEOUT);
        const out = result.outputs[0];
        if (!out) throw new Error("no result");
        return out.text;
      } catch (e) {
        const why = e instanceof OfflineTransformError ? `${e.code}: ${e.message}` : e instanceof Error ? e.message : String(e);
        throw new Error(`Compiling the ODD ${odd} failed in ${name}: ${why}`);
      }
    };
    const compiled = await step("odd2odd", text, odd, { defaultSource: `${TEI_SCHEME}source/p5subset.xml` });
    // The compiled ODD is read as if it sat next to the ODD.
    const rng = await step("odd2relax", compiled, odd.replace(/(\.odd)?$/i, ".compiled.odd"));
    await keep(key, rng);
    return rng;
  } finally {
    done?.();
  }
}
