// What a document tab suggests, until the schema can tell: the names the
// document already uses. Under an element, the children already seen
// under an element of that name (or every name when there are none yet);
// on it, the attributes already seen on it, with the values they had.
// Closing tags come from the syntax tree, as CodeMirror's XML support does.
import type { Text } from "@codemirror/state";
import { startCompletion, type Completion, type CompletionResult, type CompletionSource } from "@codemirror/autocomplete";
import { withGhost } from "./complete";
import { completeFromSchema, type AttrSpec, type ElementSpec } from "@codemirror/lang-xml";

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

/** The completion source of document tabs. */
export function documentCompletions(): CompletionSource {
  const sources = new WeakMap<Text, { elements: ElementSpec[]; source: CompletionSource }>();
  return (ctx) => {
    let known = sources.get(ctx.state.doc);
    if (!known) {
      const elements = namesIn(ctx.state.doc.toString());
      // Without a root yet, any name may start the document.
      if (!elements.some((e) => e.top)) for (const e of elements) (e as { top?: boolean }).top = true;
      known = { elements, source: completeFromSchema(elements, []) };
      sources.set(ctx.state.doc, known);
    }
    // An attribute's value, read from the text: the syntax tree does not
    // see one in a tag that is not closed yet, as while typing.
    const line = ctx.state.doc.lineAt(ctx.pos);
    const value = ATTRIBUTE_VALUE.exec(ctx.state.doc.sliceString(Math.max(line.from, ctx.pos - 2000), ctx.pos));
    if (value) {
      const [, element, attr, quote, typed] = value;
      const spec = known.elements.find((e) => e.name === element)?.attributes?.find((a) => typeof a !== "string" && a.name === attr);
      const values = typeof spec === "object" ? (spec.values ?? []) : [];
      if (!values.length) return null;
      return {
        from: ctx.pos - typed!.length,
        to: ctx.pos,
        options: values.map((v) => (typeof v === "string" ? { label: v, type: "constant", detail: "value" } : v)),
        validFor: quote === '"' ? /^[^"<]*$/ : /^[^'<]*$/,
      };
    }
    const source = known.source;
    const result = source(ctx) as CompletionResult | null;
    return result && { ...result, options: result.options.map(withValue) };
  };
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
