// Quick fixes for schema problems (ST-12c part 3), as the Urðr-XML VS Code
// extension offers them (urdr-db/vs-code-extension, extension/src/fixes.ts):
// worked out from the schema's outline at the problem's element or
// attribute, not from the validator's message, which only orders the
// names it says it expected first. Add the required attributes a start
// tag lacks; change an element its parent does not allow to one it does;
// change a value to one the attribute takes; remove or rename an
// attribute the element does not allow. Built on Studio's own reading of
// the outline (`elementSpecs` in `xmlComplete.ts`) and of the text's
// elements (`elements.ts`); keep the fixes and their titles in step with
// the extension's.
import type { AttrSpec } from "@codemirror/lang-xml";
import type { SchemaOutline } from "@urdr/client";
import { elements, parentOf, tagNames } from "./elements";
import { elementSpecs, outlineDescribes } from "./xmlComplete";

/** One change to the text. */
export interface Change {
  from: number;
  to: number;
  insert: string;
}

export interface Fix {
  title: string;
  changes: Change[];
}

/** How many letters to add, remove or change to turn `a` into `b`. */
function distance(a: string, b: string): number {
  a = a.toLowerCase();
  b = b.toLowerCase();
  let row = Array.from({ length: b.length + 1 }, (_, j) => j);
  for (let i = 1; i <= a.length; i++) {
    const next = [i];
    for (let j = 1; j <= b.length; j++) next[j] = Math.min(row[j]! + 1, next[j - 1]! + 1, row[j - 1]! + (a[i - 1] === b[j - 1] ? 0 : 1));
    row = next;
  }
  return row[b.length]!;
}

/** The `max` of `items` closest to `name`, closest first. */
function closest(name: string, items: string[], max: number): string[] {
  return items
    .map((t) => ({ t, d: distance(name, t) }))
    .sort((x, y) => x.d - y.d || x.t.localeCompare(y.t))
    .slice(0, max)
    .map((x) => x.t);
}

const ATTRIBUTE = /([^\s=<>/"']+)(\s*=\s*)(?:"([^"]*)"|'([^']*)')/g;
const attrName = (a: AttrSpec | string) => (typeof a === "string" ? a : a.name);

/** The local names a validator's message says it expected, if it lists
 * them ("expected: a, b" or "expected one of {a, b}"). */
export function expectedNames(message: string): string[] {
  const m = /expected[^:{]*[:{]?\s*([^.}]*)/i.exec(message);
  if (!m) return [];
  return [...m[1]!.matchAll(/(?:\{[^}]*\}|[\w.-]+:)?([A-Za-z_][\w.-]*)/g)].map((x) => x[1]!);
}

/** The fixes for a schema problem at `pos`: the start of an element's
 * start tag, or of an attribute's name in one. None without a schema. */
export function fixesAt(text: string, pos: number, schema: SchemaOutline | undefined, message = ""): Fix[] {
  if (!schema?.found) return [];
  const el = elements(text).find((e) => e.open.start <= pos && pos < e.open.end);
  if (!el) return [];
  const specs = elementSpecs(text, schema);
  const byName = new Map(specs.map((s) => [s.name, s]));
  const spec = byName.get(el.open.name);
  const o = spec && outlineDescribes(spec);
  const tag = text.slice(el.open.start, el.open.end);
  const tagEnd = el.open.end - (tag.endsWith("/>") ? 2 : 1);
  const present = [...tag.matchAll(ATTRIBUTE)].map((m) => ({ name: m[1]!, at: el.open.start + m.index, value: m[3] ?? m[4] ?? "", length: m[0].length, lead: m[1]!.length + m[2]!.length + 1 }));
  const fixes: Fix[] = [];
  const attr = present.find((a) => a.at === pos);

  if (attr) {
    const known = spec?.attributes?.find((a) => attrName(a) === attr.name);
    const values = typeof known === "object" ? known.values?.map((v) => (typeof v === "string" ? v : v.label)) : undefined;
    if (o && values?.length && !values.includes(attr.value)) {
      // A value the attribute does not take: the ones it does.
      const start = attr.at + attr.lead;
      for (const v of closest(attr.value, values, 5)) fixes.push({ title: `Change the value to "${v}"`, changes: [{ from: start, to: start + attr.value.length, insert: v }] });
    }
    const isNamespace = attr.name === "xmlns" || attr.name.startsWith("xmlns:");
    if (o && !o.anyAttributes && !isNamespace && !known) {
      // The attribute, its value and the space before it.
      const lead = /\s*$/.exec(text.slice(0, attr.at))![0].length;
      fixes.push({ title: `Remove the attribute ${attr.name}`, changes: [{ from: attr.at - lead, to: attr.at + attr.length, insert: "" }] });
      const taken = new Set(present.map((a) => a.name));
      const free = (spec?.attributes ?? []).map(attrName).filter((n) => !taken.has(n) && n !== "xmlns");
      for (const n of closest(attr.name, free, 3)) fixes.push({ title: `Change to ${n}`, changes: [{ from: attr.at, to: attr.at + attr.name.length, insert: n }] });
    }
    return fixes;
  }

  // Required attributes the start tag lacks.
  if (spec && o) {
    const have = new Set(present.map((a) => a.name));
    const missing = (spec.attributes ?? []).filter((a) => typeof a !== "string" && a.completion?.detail === "required" && !have.has(a.name)).map(attrName);
    const insert = (names: string[]) => ({ from: tagEnd, to: tagEnd, insert: names.map((n) => ` ${n}=""`).join("") });
    for (const n of missing) fixes.push({ title: `Add the required attribute ${n}`, changes: [insert([n])] });
    if (missing.length > 1) fixes.push({ title: "Add all required attributes", changes: [insert(missing)] });
  }
  // An element its parent does not allow: the ones it does, those the
  // message expected first, then the closest names.
  const parent = parentOf(text, el.open.start, el.end);
  const parentSpec = parent && byName.get(parent.open.name);
  const po = parentSpec && outlineDescribes(parentSpec);
  const allowed = parent ? (po && !po.anyChildren ? parentSpec!.children : undefined) : specs.filter((s) => s.top && outlineDescribes(s)).map((s) => s.name);
  if (allowed?.length && !allowed.includes(el.open.name)) {
    const names = tagNames(text, el.open.nameStart);
    if (names) {
      const expected = expectedNames(message);
      const first = allowed.filter((n) => expected.includes(n.slice(n.indexOf(":") + 1)));
      const rest = closest(el.open.name, allowed.filter((n) => !first.includes(n)), Math.max(0, 5 - first.length));
      for (const n of [...first, ...rest]) fixes.push({ title: `Change to <${n}>`, changes: names.map((r) => ({ from: r.start, to: r.end, insert: n })) });
    }
  }
  return fixes;
}
