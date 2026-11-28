// What a stylesheet tab suggests, besides the names it already uses:
// the `xsl:` elements, attributes and values of the XSLT 3.0 schema that
// ships with Studio (public/schemas/xslt30.rnc); the elements of what the
// stylesheet writes, from the TEI or HTML schema that ships with Studio,
// picked by the namespaces it writes in; and in the attributes that hold
// XPath (and the `{…}` of attribute value templates) the functions, and
// after `$` the variables and parameters in scope; after
// `call-template name="` the named templates, after `mode="` the modes.
//
// Ported from the Urðr-XML VS Code extension (urdr-db/vs-code-extension,
// extension/src/xsl-complete.ts and output-schemas.ts), which suggests
// the same; keep the two in step.
import type { Completion, CompletionSource } from "@codemirror/autocomplete";
import type { OutlineAttribute, OutlineElement, SchemaOutline } from "@urdr/client";
import { builtinCompletion, FUNCTIONS, functionCompletion, inCommentOrString } from "./xqueryComplete";
import { XPATH, xslModule } from "./xslSymbols";

export const XSLT_NS = "http://www.w3.org/1999/XSL/Transform";
export const TEI_NS = "http://www.tei-c.org/ns/1.0";
export const XHTML_NS = "http://www.w3.org/1999/xhtml";

/** Where the schemas that ship with Studio are read (`find` in
 * offlineCheck.ts reads them from public/schemas). */
export const SCHEMAS_SCHEME = "file:///urdr-schemas/";

/** The files each shipped schema includes, read before it is outlined. */
export const SHIPPED_PARTS: Record<string, string[]> = {
  "html5/xhtml5.rnc": [
    "common", "meta", "phrase", "block", "sectional", "structural", "revision", "embed", "ruby", "media", "core-scripting",
    "tables", "form-datatypes", "web-forms", "web-forms2", "applications", "data", "aria", "microdata", "web-components",
  ].map((f) => `html5/${f}.rnc`),
};

/** Namespaces a stylesheet binds for its own use, not for its output. */
const NOT_OUTPUT = new Set([
  XSLT_NS,
  "http://www.w3.org/2001/XMLSchema",
  "http://www.w3.org/2001/XMLSchema-instance",
  "http://www.w3.org/2005/xpath-functions",
  "http://www.w3.org/2005/xpath-functions/math",
  "http://www.w3.org/2005/xpath-functions/map",
  "http://www.w3.org/2005/xpath-functions/array",
  "http://www.w3.org/2005/xqt-errors",
  "http://www.w3.org/XML/1998/namespace",
]);

/** Elements that tell HTML in no namespace apart. */
const HTML_NAMES = new Set(["html", "head", "body", "div", "p", "span", "a", "table", "ul", "ol", "li", "h1", "h2", "h3", "br", "img", "section", "article", "nav"]);

const TAG = /<!--[\s\S]*?-->|<!\[CDATA\[[\s\S]*?\]\]>|<\?[\s\S]*?\?>|<\/[^>]*>|<([A-Za-z_][\w:.-]*)((?:\s+[^\s=>/]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*\/?>/g;
const ATTRIBUTE = /([^\s=>/]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;

/** Whether `text` is a stylesheet: its root is XSLT's. */
export function isStylesheet(text: string): boolean {
  const head = text.slice(0, 4000);
  return head.includes(XSLT_NS) && /<([\w.-]+:)?(stylesheet|transform|package)[\s>]/.test(head);
}

/** The namespace of each element `text` uses, read with the bindings in
 * force (closing tags are not matched up: a binding holds from where it
 * is made, which is enough to tell namespaces apart). */
function usedNamespaces(text: string): Array<{ namespace: string; local: string }> {
  const out: Array<{ namespace: string; local: string }> = [];
  const scope = new Map<string, string>();
  for (const m of text.slice(0, 4 * 1024 * 1024).matchAll(TAG)) {
    if (!m[1]) continue;
    for (const a of m[2]!.matchAll(ATTRIBUTE)) {
      if (a[1] === "xmlns") scope.set("", a[2] ?? a[3] ?? "");
      else if (a[1]!.startsWith("xmlns:")) scope.set(a[1]!.slice(6), a[2] ?? a[3] ?? "");
    }
    const colon = m[1].indexOf(":");
    out.push({ namespace: scope.get(colon < 0 ? "" : m[1].slice(0, colon)) ?? "", local: m[1].slice(colon + 1) });
  }
  return out;
}

/** The namespaces `text` writes elements in: those of the literal result
 * elements it has, the default namespace of its root, and the prefixes
 * the root binds that `exclude-result-prefixes` does not leave out. HTML
 * written in no namespace counts as `""`. */
export function outputNamespaces(text: string): string[] {
  const out = new Set<string>();
  const used = usedNamespaces(text);
  for (const e of used) if (!NOT_OUTPUT.has(e.namespace)) out.add(e.namespace);
  const root = /<([\w.-]+:)?(stylesheet|transform|package)\b([^>]*)>?/.exec(text);
  if (root) {
    const attrs = [...root[3]!.matchAll(ATTRIBUTE)].map((m) => [m[1]!, m[2] ?? m[3] ?? ""] as const);
    const excluded = (attrs.find(([k]) => k === "exclude-result-prefixes")?.[1] ?? "").split(/\s+/).filter(Boolean);
    for (const [k, v] of attrs) {
      if (!v || NOT_OUTPUT.has(v) || excluded.includes("#all")) continue;
      if (k === "xmlns" && !excluded.includes("#default")) out.add(v);
      else if (k.startsWith("xmlns:") && !excluded.includes(k.slice(6))) out.add(v);
    }
  }
  const htmlMethod = /<([\w.-]+:)?output\b[^>]*\bmethod\s*=\s*["']\s*html\s*["']/.test(text);
  if (htmlMethod && !out.has(XHTML_NS)) out.add("");
  // No namespace: HTML when the output method says so or the names are
  // HTML's; otherwise nothing to pick a schema by.
  if (out.has("") && !htmlMethod && !used.some((e) => e.namespace === "" && HTML_NAMES.has(e.local))) out.delete("");
  return [...out];
}

/** A schema that ships with Studio, for a namespace a stylesheet writes
 * in; `as` is the namespace its names go in where that differs from the
 * schema's own (HTML in no namespace, from the XHTML schema). */
export interface OutputSchema {
  namespace: string;
  file: string;
  as?: string;
}

/** The schemas that ship with Studio for the namespaces `text` writes in. */
export function outputSchemas(text: string): OutputSchema[] {
  const out: OutputSchema[] = [];
  for (const ns of outputNamespaces(text)) {
    if (ns === TEI_NS) out.push({ namespace: ns, file: "tei_all.rng" });
    else if (ns === XHTML_NS) out.push({ namespace: ns, file: "html5/xhtml5.rnc" });
    else if (ns === "") out.push({ namespace: ns, file: "html5/xhtml5.rnc", as: "" });
  }
  return out;
}

type Pair = [string, string];
const key = (ns: string, local: string) => `${ns}\u0000${local}`;

/** `outline` with its names moved from namespace `from` to `to`, and
 * elements of the same name (a schema may define one in several places,
 * as HTML's `<a>` in flow and in phrasing) made one. */
export function normalizeOutline(elements: readonly OutlineElement[], from?: string, to?: string): OutlineElement[] {
  const move = (ns: string) => (to !== undefined && ns === from ? to : ns);
  const byName = new Map<string, OutlineElement>();
  for (const e of elements) {
    const namespace = move(e.namespace);
    const children = e.children.map(([ns, local]): Pair => [move(ns), local]);
    const attributes = e.attributes.map((a) => ({ ...a, namespace: move(a.namespace) }));
    const k = key(namespace, e.local);
    const had = byName.get(k);
    if (!had) {
      byName.set(k, { ...e, namespace, children, attributes });
      continue;
    }
    const kids = new Map(had.children.map((c) => [key(...c), c] as const));
    for (const c of children) kids.set(key(...c), c);
    const attrs = new Map(had.attributes.map((a) => [key(a.namespace, a.local), a] as const));
    for (const a of attributes) {
      const old = attrs.get(key(a.namespace, a.local));
      attrs.set(key(a.namespace, a.local), old ? { ...old, required: old.required && a.required, values: [...new Set([...old.values, ...a.values])] } : { ...a, required: false });
    }
    byName.set(k, {
      ...had,
      top: had.top || e.top,
      children: [...kids.values()],
      anyChildren: had.anyChildren || e.anyChildren,
      text: had.text || e.text,
      textValues: [...new Set([...had.textValues, ...e.textValues])],
      attributes: [...attrs.values()],
      anyAttributes: had.anyAttributes || e.anyAttributes,
    });
  }
  return [...byName.values()];
}

/** The xsl: attributes a literal result element may have. */
const LITERAL_ATTRIBUTES: OutlineAttribute[] = [
  "default-collation",
  "default-mode",
  "default-validation",
  "exclude-result-prefixes",
  "expand-text",
  "extension-element-prefixes",
  "inherit-namespaces",
  "type",
  "use-attribute-sets",
  "use-when",
  "validation",
  "version",
  "xpath-default-namespace",
].map((local) => ({
  namespace: XSLT_NS,
  local,
  required: false,
  values: local === "expand-text" || local === "inherit-namespaces" ? ["no", "yes"] : local === "validation" ? ["lax", "preserve", "strict", "strip"] : [],
}));

/**
 * One outline for a stylesheet tab: the XSLT schema's, without its shadow
 * attributes (`_select`, rarely meant), with the output schemas' elements
 * where a sequence constructor may stand. Each output element may hold
 * what its schema allows plus the instructions, and has the xsl:
 * attributes of a literal result element. The names the stylesheet uses
 * are merged in afterwards, as in every document tab (xmlComplete.ts).
 */
export function stylesheetOutline(xslt: SchemaOutline, outputs: Array<{ elements: OutlineElement[]; schemas: string[] }>): SchemaOutline {
  const output = outputs.flatMap((o) => o.elements);
  const literals = output.map((e): Pair => [e.namespace, e.local]);
  const template = xslt.elements.find((e) => e.namespace === XSLT_NS && e.local === "template");
  const instructions = (template?.children ?? []).filter(([ns]) => ns === XSLT_NS);
  const elements: OutlineElement[] = xslt.elements.map((e) => ({
    ...e,
    attributes: e.attributes.filter((a) => !a.local.startsWith("_")),
    children: e.anyChildren && e.children.some(([ns]) => ns === XSLT_NS) ? [...e.children, ...literals] : e.children,
  }));
  const known = new Set(elements.map((e) => key(e.namespace, e.local)));
  for (const e of output) {
    if (known.has(key(e.namespace, e.local))) continue;
    known.add(key(e.namespace, e.local));
    const have = new Set(e.attributes.map((a) => key(a.namespace, a.local)));
    elements.push({
      ...e,
      top: false,
      children: [...e.children, ...instructions],
      text: true,
      attributes: [...e.attributes, ...LITERAL_ATTRIBUTES.filter((a) => !have.has(key(a.namespace, a.local)))],
    });
  }
  return { found: true, schemas: [...xslt.schemas, ...outputs.flatMap((o) => o.schemas)], elements, note: "", httpSchemas: [] };
}

/** The functions XSLT 3.0 adds to XPath's, with the counts of arguments
 * they take; the server's table (`FUNCTIONS`) has XPath's own. */
export const XSLT_FUNCTIONS: ReadonlyArray<[string, number[]]> = [
  ["accumulator-after", [1]],
  ["accumulator-before", [1]],
  ["available-system-properties", [0]],
  ["copy-of", [0, 1]],
  ["current", [0]],
  ["current-group", [0]],
  ["current-grouping-key", [0]],
  ["current-merge-group", [0, 1]],
  ["current-merge-key", [0]],
  ["current-output-uri", [0]],
  ["document", [1, 2]],
  ["element-available", [1]],
  ["function-available", [1, 2]],
  ["key", [2, 3]],
  ["regex-group", [1]],
  ["snapshot", [0, 1]],
  ["stream-available", [1]],
  ["system-property", [1]],
  ["type-available", [1]],
  ["unparsed-entity-public-id", [1, 2]],
  ["unparsed-entity-uri", [1, 2]],
];

/** XSLT's attributes that hold names, not attribute value templates. */
const NAME_ATTRIBUTES = new Set(["name", "mode", "as", "href", "use-attribute-sets", "version", "exclude-result-prefixes", "extension-element-prefixes"]);

/** The open attribute value before the cursor: the element's name, the
 * attribute's, and what is typed. */
const OPEN_VALUE = /<([A-Za-z_][\w:.-]*)(?:\s+[^\s=>/]+\s*=\s*(?:"[^"]*"|'[^']*'))*\s+([^\s=>/]+)\s*=\s*(["'])([^"'<]*)$/;

/** Where the cursor is, in a stylesheet's attribute value: in XPath (the
 * expression before the cursor), or where a template or mode is named. */
export function placeAt(text: string, pos: number): { expr: string } | { names: "template" | "mode"; typed: string } | undefined {
  const before = text.slice(Math.max(0, pos - 4000), pos);
  const m = OPEN_VALUE.exec(before);
  if (!m) return undefined;
  const [, element, attribute, , value] = m;
  // Whether the element is XSLT's: its prefix bound to XSLT's namespace.
  const colon = element!.indexOf(":");
  const prefix = colon < 0 ? "" : element!.slice(0, colon);
  const binding = new RegExp(`\\sxmlns${prefix ? `:${prefix.replace(/[.-]/g, "\\$&")}` : ""}\\s*=\\s*["']([^"']*)["']`, "g");
  let ns: string | undefined;
  for (const b of text.slice(0, pos).matchAll(binding)) ns = b[1];
  const isXsl = ns === XSLT_NS;
  const local = element!.slice(colon + 1);
  const typed = /\S*$/.exec(value!)![0];
  if (isXsl && attribute === "name" && local === "call-template") return { names: "template", typed };
  if (isXsl && attribute === "mode" && ["apply-templates", "template", "apply-imports", "next-match"].includes(local)) return { names: "mode", typed };
  if (isXsl && XPATH.has(attribute!)) return { expr: value! };
  // An attribute value template: after the last `{` not closed.
  const v = value!.replace(/\{\{|\}\}/g, "  ");
  const open = v.lastIndexOf("{");
  if (open < 0 || v.indexOf("}", open) >= 0) return undefined;
  if (isXsl && NAME_ATTRIBUTES.has(attribute!)) return undefined;
  return { expr: value!.slice(open + 1) };
}

const VAR = /\$([\w.-]+(?::[\w.-]*)?)?$/;
const WORD = /[A-Za-z_][\w.-]*(?::[\w.-]*)?$/;

function arguments_(arities: number[]): string {
  const words = arities.length > 1 ? `${arities.slice(0, -1).join(", ")} or ${arities[arities.length - 1]}` : String(arities[0] ?? 0);
  return `${words} argument${words === "1" ? "" : "s"}`;
}

/** The completion source for the XPath in stylesheet tabs and the names
 * of templates and modes; nothing elsewhere, where the document tab's
 * own source suggests. */
export function xsltCompletions(): CompletionSource {
  return (ctx) => {
    const text = ctx.state.doc.toString();
    if (!isStylesheet(text)) return null;
    const place = placeAt(text, ctx.pos);
    if (!place) return null;
    const module = xslModule(text);
    if ("names" in place) {
      const names = new Map<string, string>();
      for (const d of module.declarations) if (d.kind === place.names) names.set(d.label, "in this stylesheet");
      if (place.names === "mode") for (const r of module.references) if (r.kind === "mode") names.set(text.slice(r.start, r.end), names.get(text.slice(r.start, r.end)) ?? "used in templates");
      const options: Completion[] = [...names].filter(([n]) => n && !n.startsWith("#")).map(([label, detail]) => ({ label, detail, type: "variable", boost: 1 }));
      if (place.names === "mode") for (const m of ["#default", "#current", "#unnamed", "#all"]) options.push({ label: m, type: "keyword" });
      return { from: ctx.pos - place.typed.length, options, validFor: /^[^\s"']*$/ };
    }
    const expr = place.expr;
    if (inCommentOrString(expr)) return null;
    const v = VAR.exec(expr);
    if (v) {
      const seen = new Set<string>();
      const options: Completion[] = [];
      const vars = module.declarations.filter((d) => d.kind === "variable" || d.kind === "param");
      const locals = vars.filter((d) => d.scope && d.scope.start <= ctx.pos && ctx.pos <= d.scope.end).sort((a, b) => b.start - a.start);
      for (const [list, boost, scope] of [
        [locals, 2, "local"],
        [vars.filter((d) => !d.scope), 1, "global"],
      ] as const) {
        for (const d of list) {
          const label = `$${d.label}`;
          if (seen.has(label)) continue;
          seen.add(label);
          options.push({ label, type: "variable", detail: `${scope} ${d.kind === "param" ? "parameter" : "variable"}`, boost });
        }
      }
      return { from: ctx.pos - v[0].length, options, validFor: /^\$[\w.:-]*$/ };
    }
    const w = WORD.exec(expr);
    const word = w?.[0] ?? "";
    const before = expr.slice(0, expr.length - word.length);
    // After `@` or `::` a name is a node test, not a function.
    if (/(@|::)\s*$/.test(before)) return null;
    if (!word && !ctx.explicit) return null;
    const from = ctx.pos - word.length;
    const declared = module.declarations
      .filter((d) => d.kind === "function")
      .map((d) => {
        const name = d.label.replace(/#\d+$/, "");
        return functionCompletion(name, name, d.arity === 0, arguments_([d.arity ?? 0]), "Declared in this stylesheet.", 1);
      });
    const colon = word.indexOf(":");
    if (colon >= 0) {
      const prefix = word.slice(0, colon);
      return {
        from,
        options: [...FUNCTIONS.filter((f) => f.prefix === prefix).map((f) => builtinCompletion(f, true)), ...declared.filter((d) => d.label.startsWith(`${prefix}:`))],
        validFor: /^[\w.-]+:[\w.-]*$/,
      };
    }
    const xslt = XSLT_FUNCTIONS.map(([name, arities]) => functionCompletion(name, name, arities.length === 1 && arities[0] === 0, arguments_(arities), `An XSLT function: ${name}.`));
    return { from, options: [...declared, ...xslt, ...FUNCTIONS.filter((f) => f.prefix === "fn").map((f) => builtinCompletion(f, false))], validFor: /^[\w.-]*$/ };
  };
}
