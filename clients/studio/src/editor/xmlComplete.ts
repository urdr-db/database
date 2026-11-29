// What a document tab suggests. When the server can describe the
// document's schema (DescribeSchema, decision `describe-schema`), the
// names, children, attributes and values the schema allows; besides
// them, and where there is no schema, the names the document already
// uses. Under an element, the children already seen under an element of
// that name (or every name when there are none yet); on it, the
// attributes already seen on it, with the values they had. Closing tags
// come from the syntax tree, as CodeMirror's XML support does.
import type { Text } from "@codemirror/state";
import type { OutlineElement, SchemaOutline } from "@urdr/client";
import { startCompletion, type Completion, type CompletionResult, type CompletionSource } from "@codemirror/autocomplete";
import { withGhost } from "./complete";
import { completeFromSchema, type AttrSpec, type ElementSpec } from "@codemirror/lang-xml";
import { analyse, namespaceAt, referenceKind, type Analysis } from "./xmlrefs";
import { contentOf, parentOf } from "./elements";

/** Only this much of a document is read for names. */
export const SCAN_LIMIT = 4 * 1024 * 1024;
/** An attribute's values are offered when it has this many or fewer. */
const MAX_VALUES = 30;
const MAX_VALUE_LENGTH = 60;

interface Seen {
  children: Set<string>;
  attributes: Map<string, Set<string>>;
  top: boolean;
}

const TOKEN = /<!--[\s\S]*?-->|<!\[CDATA\[[\s\S]*?\]\]>|<\?[\s\S]*?\?>|<!DOCTYPE(?:[^[>]|\[[\s\S]*?\])*>|<\/([^\s>]+)\s*>|<([A-Za-z_][\w:.-]*)((?:\s+[^\s=>/]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(\/?)>/g;
/** The open value of attribute `$2` on element `$1` before the cursor. */
const ATTRIBUTE_VALUE = /<([A-Za-z_][\w:.-]*)(?:\s+[^\s=>/]+\s*=\s*(?:"[^"]*"|'[^']*'))*\s+([^\s=>/]+)\s*=\s*(["'])([^"'<]*)$/;
const ATTRIBUTE = /([^\s=>/]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;

/** The element names, children and attributes `text` uses. */
export function namesIn(text: string): ElementSpec[] {
  if (lastNames?.text === text) return lastNames.out;
  const out = readNames(text);
  lastNames = { text, out };
  return out;
}

/** The text `namesIn` last read, and its names: suggestions, hover cards
 * and quick fixes (one per schema problem) ask for the same text many
 * times over, and a large document takes long to read. Shared, so callers
 * must not change it. */
let lastNames: { text: string; out: ElementSpec[] } | undefined;

function readNames(text: string): ElementSpec[] {
  const seen = new Map<string, Seen>();
  const get = (name: string) => {
    let s = seen.get(name);
    if (!s) seen.set(name, (s = { children: new Set(), attributes: new Map(), top: false }));
    return s;
  };
  const stack: string[] = [];
  for (const m of text.slice(0, SCAN_LIMIT).matchAll(TOKEN)) {
    const [, close, open, attrs, empty] = m;
    if (close) {
      // In text that is not well-formed, close what the tag names.
      const at = stack.lastIndexOf(close);
      if (at >= 0) stack.length = at;
      continue;
    }
    if (!open) continue;
    const element = get(open);
    const parent = stack[stack.length - 1];
    if (parent) get(parent).children.add(open);
    else element.top = true;
    for (const a of attrs!.matchAll(ATTRIBUTE)) {
      const name = a[1]!;
      if (name === "xmlns" || name.startsWith("xmlns:")) continue;
      let values = element.attributes.get(name);
      if (!values) element.attributes.set(name, (values = new Set()));
      values.add(a[2] ?? a[3] ?? "");
    }
    if (!empty) stack.push(open);
  }
  return [...seen].map(([name, s]) => ({
    name,
    top: s.top,
    children: s.children.size ? [...s.children].sort() : undefined,
    attributes: [...s.attributes].sort(([a], [b]) => a.localeCompare(b)).map(([attr, values]): AttrSpec => {
      const list = [...values].filter((v) => v && v.length <= MAX_VALUE_LENGTH);
      return list.length && values.size <= MAX_VALUES ? { name: attr, values: list.sort() } : { name: attr };
    }),
  }));
}

/** The outline element each schema spec was made from. */
const described = new WeakMap<ElementSpec, OutlineElement>();

/** The outline element `spec` was made from; undefined for a name only
 * the document uses. */
export function outlineDescribes(spec: ElementSpec): OutlineElement | undefined {
  return described.get(spec);
}

const XML_NS = "http://www.w3.org/XML/1998/namespace";
const XMLNS = /\sxmlns(?::([A-Za-z_][\w.-]*))?\s*=\s*(?:"([^"]*)"|'([^']*)')/g;

/** The prefixes `text` binds, by namespace; `""` stands for the default
 * namespace. The first binding of a namespace wins. */
function prefixesIn(text: string): { prefixes: Map<string, string>; defaultNs: string | undefined } {
  const prefixes = new Map<string, string>([[XML_NS, "xml"]]);
  let defaultNs: string | undefined;
  for (const m of text.slice(0, SCAN_LIMIT).matchAll(XMLNS)) {
    const ns = m[2] ?? m[3] ?? "";
    if (m[1] === undefined) {
      defaultNs ??= ns;
      if (ns && !prefixes.has(ns)) prefixes.set(ns, "");
    } else if (ns && !prefixes.has(ns)) prefixes.set(ns, m[1]);
  }
  return { prefixes, defaultNs };
}

/**
 * The outline's elements as the names `text` would write them: in the
 * default namespace without a prefix, in another with the prefix the text
 * binds to it. A namespace the text does not bind yet is written without
 * a prefix, and its top elements offer the `xmlns` that binds it.
 */
export function outlineNames(outline: SchemaOutline, text: string): ElementSpec[] {
  const { prefixes, defaultNs } = prefixesIn(text);
  const elementName = (ns: string, local: string): string | undefined => {
    if (!ns) return defaultNs ? undefined : local;
    const p = prefixes.get(ns);
    if (p === undefined) return defaultNs === undefined ? local : undefined;
    return p ? `${p}:${local}` : local;
  };
  const attributeName = (ns: string, local: string): string | undefined => {
    if (!ns) return local;
    const p = prefixes.get(ns);
    return p ? `${p}:${local}` : undefined;
  };
  const out: ElementSpec[] = [];
  for (const e of outline.elements) {
    const name = elementName(e.namespace, e.local);
    if (!name) continue;
    const attributes: AttrSpec[] = [];
    for (const a of e.attributes) {
      const attr = attributeName(a.namespace, a.local);
      if (!attr) continue;
      attributes.push({
        name: attr,
        values: a.values.length ? a.values.filter((v) => v).sort() : undefined,
        completion: a.required ? { detail: "required", boost: 1 } : undefined,
      });
    }
    if (e.top && e.namespace && !prefixes.has(e.namespace)) attributes.push({ name: "xmlns", values: [e.namespace] });
    const children = e.children.map(([ns, local]) => elementName(ns, local)).filter((n): n is string => !!n);
    const spec: ElementSpec = {
      name,
      top: e.top,
      // A wildcard with nothing listed allows any child.
      children: e.anyChildren && !children.length ? undefined : children,
      textContent: e.textValues.length ? e.textValues.filter((v) => v) : undefined,
      attributes,
      completion: { detail: schemaDetail(e) },
    };
    described.set(spec, e);
    out.push(spec);
  }
  return out;
}

function schemaDetail(e: OutlineElement): string {
  return e.text && !e.children.length && !e.anyChildren ? "text" : "element";
}

/** The schema's names, with the document's own where the schema allows
 * names it cannot list or does not know the element. */
function merge(schema: ElementSpec[], seen: ElementSpec[]): ElementSpec[] {
  const byName = new Map(schema.map((e) => [e.name, e]));
  for (const s of seen) {
    const known = byName.get(s.name);
    if (!known) {
      byName.set(s.name, { ...s, top: s.top && !schema.some((e) => e.top) });
      continue;
    }
    const o = described.get(known);
    if (o?.anyChildren && s.children && known.children) known.children = [...new Set([...(known.children ?? []), ...s.children])];
    if (o?.anyAttributes && s.attributes) {
      const have = new Set(known.attributes?.map((a) => (typeof a === "string" ? a : a.name)));
      known.attributes = [...(known.attributes ?? []), ...s.attributes.filter((a) => !have.has(typeof a === "string" ? a : a.name))];
    }
  }
  return [...byName.values()];
}

/** The elements a document tab knows: the schema's, written as the text
 * names them, merged with the names the text itself uses. */
export function elementSpecs(text: string, schema: SchemaOutline | undefined): ElementSpec[] {
  if (lastSpecs?.text === text && lastSpecs.schema === schema) return lastSpecs.out;
  let elements = namesIn(text);
  // Without a root yet, any name may start the document.
  if (!elements.some((e) => e.top)) elements = elements.map((e) => ({ ...e, top: true }));
  if (schema?.found) elements = merge(outlineNames(schema, text), elements);
  lastSpecs = { text, schema, out: elements };
  return elements;
}

/** The last `elementSpecs`, for the same reason as `lastNames`. */
let lastSpecs: { text: string; schema: SchemaOutline | undefined; out: ElementSpec[] } | undefined;

/** An element "Surround with Tags" offers. */
export interface ElementChoice {
  name: string;
  /** Its required attributes, which become places to fill in the start tag. */
  required: string[];
  /** Whether it may also hold what is selected: its child elements, and
   * its text if there is any. */
  fits: boolean;
  /** Whether the schema lists it, rather than only the document using it. */
  schema: boolean;
}

/**
 * The elements that may wrap `from`..`to` of `text` (Surround with Tags,
 * issue #666): those allowed in the parent there, the ones that may also
 * hold the selected content first, each group by name. Without a schema,
 * the names the text already uses under that parent.
 */
export function elementChoices(text: string, from: number, to: number, schema: SchemaOutline | undefined): ElementChoice[] {
  const specs = elementSpecs(text, schema);
  const byName = new Map(specs.map((e) => [e.name, e]));
  const parent = parentOf(text, from, to);
  const parentSpec = parent && byName.get(parent.open.name);
  let names: readonly string[];
  if (!parent) names = specs.filter((e) => e.top).map((e) => e.name);
  else if (parentSpec?.children) names = parentSpec.children;
  // A parent that allows anything, or one nothing is known of.
  else names = specs.map((e) => e.name);
  const content = contentOf(text, from, to);
  const out = [...new Set(names)].map((name): ElementChoice => {
    const spec = byName.get(name);
    const o = spec && described.get(spec);
    const required = (spec?.attributes ?? []).flatMap((a) => (typeof a !== "string" && a.completion?.detail === "required" ? [a.name] : []));
    const holdsChildren = !spec?.children || !!o?.anyChildren || content.children.every((c) => spec.children!.includes(c));
    // The text an element may hold is known only from the schema.
    const holdsText = !content.text || !o || o.text || o.anyChildren || o.textValues.length > 0;
    return { name, required, fits: holdsChildren && holdsText, schema: !!o };
  });
  return out.sort((a, b) => Number(b.fits) - Number(a.fits) || a.name.localeCompare(b.name));
}

/** Texts longer than this reuse names read up to `STALE_FOR` ms before,
 * rather than reading the whole text again on every key. */
const STALE_FROM = 256 * 1024;
const STALE_FOR = 3000;

/** The completion source of document tabs; `outline` gives the schema's
 * outline when the server has described it. */
export function documentCompletions(outline: () => SchemaOutline | undefined = () => undefined): CompletionSource {
  let last: { doc: Text; at: number; outline: SchemaOutline | undefined; elements: ElementSpec[]; source: CompletionSource } | undefined;
  const analyses = new WeakMap<Text, Analysis>();
  return (ctx) => {
    const schema = outline();
    const doc = ctx.state.doc;
    // The names are read from the whole text. In a large text that takes
    // tens of milliseconds, too long to do again on every key: the names
    // read a moment ago serve while typing goes on.
    const fresh = last && last.outline === schema && (last.doc === doc || (doc.length > STALE_FROM && Date.now() - last.at < STALE_FOR));
    if (!fresh) {
      const elements = elementSpecs(doc.toString(), schema);
      last = { doc, at: Date.now(), outline: schema, elements, source: completeFromSchema(elements, []) };
    }
    const known = last!;
    // An attribute's value, read from the text: the syntax tree does not
    // see one in a tag that is not closed yet, as while typing.
    const line = ctx.state.doc.lineAt(ctx.pos);
    const value = ATTRIBUTE_VALUE.exec(ctx.state.doc.sliceString(Math.max(line.from, ctx.pos - 2000), ctx.pos));
    if (value) {
      const [, element, attr, quote, typed] = value;
      const validFor = quote === '"' ? /^[^"<]*$/ : /^[^'<]*$/;
      let analysis = analyses.get(ctx.state.doc);
      if (!analysis) analyses.set(ctx.state.doc, (analysis = analyse(ctx.state.doc.sliceString(0, SCAN_LIMIT))));
      const ids = idOptions(analysis, element!, attr!, namespaceAt(ctx.state.doc.sliceString(Math.max(0, ctx.pos - SCAN_LIMIT), ctx.pos), element!));
      if (ids) {
        // The part of the value being typed: IDREFS and pointers hold
        // several, separated by spaces.
        const word = /[^\s]*$/.exec(typed!)![0];
        return { from: ctx.pos - word.length, to: ctx.pos, options: ids, validFor: /^[^\s"'<]*$/ };
      }
      const spec = known.elements.find((e) => e.name === element)?.attributes?.find((a) => typeof a !== "string" && a.name === attr);
      const values = typeof spec === "object" ? (spec.values ?? []) : [];
      if (!values.length) return null;
      const options = values.map((v) => (typeof v === "string" ? { label: v, type: "constant", detail: "value" } : v));
      if (ctx.explicit && typed) {
        // Asked for (Ctrl/⌘.) inside a value already written: every value,
        // and the one taken replaces the whole value, as VS Code does.
        const rest = (quote === '"' ? /^[^"<\n]*/ : /^[^'<\n]*/).exec(ctx.state.doc.sliceString(ctx.pos, Math.min(line.to, ctx.pos + 2000)))![0];
        return { from: ctx.pos - typed.length, to: ctx.pos + rest.length, options, filter: false };
      }
      return {
        from: ctx.pos - typed!.length,
        to: ctx.pos,
        options,
        validFor,
      };
    }
    const source = known.source;
    const result = source(ctx) as CompletionResult | null;
    if (!result) return null;
    // An attribute the tag already has is not offered again.
    const present = result.options.some((o) => o.type === "property") ? attributesOnTag(ctx.state.doc, result.from) : undefined;
    const options = present?.size ? result.options.filter((o) => o.type !== "property" || !present.has(o.label)) : result.options;
    return { ...result, options: options.map(withValue) };
  };
}

/** The names of the attributes on the tag around `pos`, read from the
 * text (a tag being typed is not in the syntax tree yet), without the
 * name being typed at `pos`. */
export function attributesOnTag(doc: Text, pos: number): Set<string> {
  const before = doc.sliceString(Math.max(0, pos - 2000), pos);
  const open = before.lastIndexOf("<");
  if (open < 0 || before.lastIndexOf(">") > open) return new Set();
  const afterText = doc.sliceString(pos, Math.min(doc.length, pos + 2000));
  const end = afterText.search(/[<>]/);
  // Past the word being typed, so that it does not count as present.
  const after = (end < 0 ? afterText : afterText.slice(0, end)).replace(/^[^\s=>/]*/, "");
  const names = new Set<string>();
  // Values are dropped first: text in one may look like `name=`.
  const tag = `${before.slice(open)} ${after}`.replace(/"[^"]*"|'[^']*'/g, '""');
  for (const m of tag.matchAll(/\s([^\s=>/"']+)\s*=/g)) names.add(m[1]!);
  return names;
}

/** The ids the document has, as an attribute that refers to them takes
 * them: bare for `IDREF` and `IDREFS`, as `#id` for a TEI pointer. Each
 * names the element that has the id. */
function idOptions(a: Analysis, element: string, attr: string, namespace: string): Completion[] | undefined {
  const kind = referenceKind(element, namespace, attr, a.declared);
  if (!kind) return undefined;
  const seen = new Set<string>();
  const out: Completion[] = [];
  for (const d of a.ids) {
    if (seen.has(d.id)) continue;
    seen.add(d.id);
    const label = kind === "pointer" ? `#${d.id}` : d.id;
    out.push({ label, type: "constant", detail: `<${d.element}>` });
  }
  return out.length ? out : undefined;
}

const withValues = new WeakMap<Completion, Completion>();

/** An attribute name puts in `name=""`, and its values are offered next. */
function withValue(c: Completion): Completion {
  if (c.type !== "property") return c;
  let out = withValues.get(c);
  if (!out) {
    const text = `${c.label}=""`;
    out = withGhost(
      {
        ...c,
        apply: (view, _c, from, to) => {
          view.dispatch({ changes: { from, to, insert: text }, selection: { anchor: from + text.length - 1 }, userEvent: "input.complete" });
          startCompletion(view);
        },
      },
      text,
    );
    withValues.set(c, out);
  }
  return out;
}
