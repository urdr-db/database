// Pointing at an attribute in a document tab shows what it may hold: the
// values the document's schema allows (as the server outlines it,
// decision `describe-schema`), the ids a reference may point to, or,
// without either, the values the document itself already uses. A value in
// the card replaces the attribute's value when clicked; Ctrl/⌘. offers the
// same values as suggestions at the cursor.
//
// Pointing at an element's name shows what the schema says of it: its
// documentation (such as the TEI Guidelines' description), its attributes
// and what it may contain, as the Urðr-XML VS Code extension's hover does.
// An attribute's card shows its documentation too (`schemaDocs.ts`).
import type { EditorState, Extension, Text } from "@codemirror/state";
import { EditorView, hoverTooltip, type Tooltip } from "@codemirror/view";
import { syntaxTree } from "@codemirror/language";
import type { AttrSpec, ElementSpec } from "@codemirror/lang-xml";
import type { SchemaOutline } from "@urdr/client";
import { namesIn, outlineNames, SCAN_LIMIT } from "./xmlComplete";
import { analyse, namespaceAt, referenceKind, type Analysis } from "./xmlrefs";
import type { SchemaDocs } from "./schemaDocs";

/** At most this many values are shown; the rest are counted. */
const SHOWN = 40;

/** The attribute at a position: its element's and its own name, and its
 * value with where the text between the quotes is. */
export interface AttributeAt {
  element: string;
  attribute: string;
  /** Where the attribute is, name to closing quote. */
  from: number;
  to: number;
  value?: { text: string; from: number; to: number };
}

/** The attribute whose name or value is at `pos`, if any. */
export function attributeAt(state: EditorState, pos: number, side: -1 | 1 = 1): AttributeAt | null {
  // Not resolveInner: the XPath in a value is a tree of its own.
  let node = syntaxTree(state).resolve(pos, side);
  if (node.name === "AttributeName" || node.name === "AttributeValue" || node.name === "Is") node = node.parent ?? node;
  if (node.name !== "Attribute") return null;
  const tag = node.parent;
  const tagName = tag?.getChild("TagName");
  const nameNode = node.getChild("AttributeName");
  if (!tagName || !nameNode || (tag!.name !== "OpenTag" && tag!.name !== "SelfClosingTag")) return null;
  const out: AttributeAt = {
    element: state.sliceDoc(tagName.from, tagName.to),
    attribute: state.sliceDoc(nameNode.from, nameNode.to),
    from: node.from,
    to: node.to,
  };
  const valueNode = node.getChild("AttributeValue");
  if (valueNode) {
    const raw = state.sliceDoc(valueNode.from, valueNode.to);
    const quote = raw[0];
    const closed = raw.length > 1 && raw[raw.length - 1] === quote;
    const from = valueNode.from + 1;
    const to = closed ? valueNode.to - 1 : valueNode.to;
    out.value = { text: state.sliceDoc(from, to), from, to };
  }
  return out;
}

/** What the card says about an attribute. */
export interface AttributeHint {
  /** Where the values come from. */
  kind: "schema" | "reference" | "document" | "any";
  required: boolean;
  values: string[];
  /** Whether picking a value replaces the whole value; off for a list of
   * references (IDREFS), where a pick would drop the others. */
  pickable: boolean;
}

/** The element whose name is at `pos`, in a start, end or empty tag. */
export function elementNameAt(state: EditorState, pos: number, side: -1 | 1 = 1): { name: string; from: number; to: number } | null {
  const node = syntaxTree(state).resolve(pos, side);
  if (node.name !== "TagName") return null;
  const tag = node.parent?.name;
  if (tag !== "OpenTag" && tag !== "CloseTag" && tag !== "SelfClosingTag") return null;
  return { name: state.sliceDoc(node.from, node.to), from: node.from, to: node.to };
}

/** What the schema says of an element: its documentation, attributes
 * (required ones flagged) and the children it may hold. */
export interface ElementHint {
  doc?: string;
  attributes: { name: string; required: boolean }[];
  children: string[];
  text: boolean;
}

/** The element card's content for `name`; null when the schema says
 * nothing of it. */
export function elementHint(state: EditorState, name: string, outline: SchemaOutline | undefined, docs: SchemaDocs | undefined): ElementHint | null {
  const local = name.slice(name.indexOf(":") + 1);
  const doc = docs?.elements.get(local);
  const spec = outline?.found ? specsFromSchema(state.doc, outline).find((s) => s.name === name) : undefined;
  if (!spec && !doc) return null;
  const attributes = (spec?.attributes ?? []).map((a) => (typeof a === "string" ? { name: a, required: false } : { name: a.name, required: a.completion?.detail === "required" }));
  const element = outline?.elements.find((e) => e.local === local);
  return { doc, attributes, children: [...(spec?.children ?? [])], text: !!element?.text };
}

const schemaSpecs = new WeakMap<Text, { outline: SchemaOutline; specs: ElementSpec[] }>();
const documentSpecs = new WeakMap<Text, ElementSpec[]>();
const analyses = new WeakMap<Text, Analysis>();

function specsFromSchema(doc: Text, outline: SchemaOutline): ElementSpec[] {
  let hit = schemaSpecs.get(doc);
  if (!hit || hit.outline !== outline) schemaSpecs.set(doc, (hit = { outline, specs: outlineNames(outline, doc.toString()) }));
  return hit.specs;
}

function specsFromDocument(doc: Text): ElementSpec[] {
  let hit = documentSpecs.get(doc);
  if (!hit) documentSpecs.set(doc, (hit = namesIn(doc.toString())));
  return hit;
}

function attrSpec(specs: ElementSpec[], element: string, attribute: string): { element?: ElementSpec; attr?: AttrSpec } {
  const e = specs.find((s) => s.name === element);
  const a = e?.attributes?.find((x) => (typeof x === "string" ? x : x.name) === attribute);
  return { element: e, attr: typeof a === "string" ? { name: a } : a };
}

const valueText = (v: string | { label: string }) => (typeof v === "string" ? v : v.label);

/** What may go in the attribute `at`, with `outline` the schema's outline
 * when the server has described one; `null` when there is nothing to say. */
export function attributeHint(state: EditorState, at: AttributeAt, outline: SchemaOutline | undefined): AttributeHint | null {
  const doc = state.doc;
  let required = false;
  // An attribute the schema lists without values may take any. One it
  // does not list may still be allowed by a wildcard, so the card says
  // nothing about it; the schema check marks it if it is wrong.
  let anyValue = false;
  if (outline?.found) {
    const { attr } = attrSpec(specsFromSchema(doc, outline), at.element, at.attribute);
    if (attr) {
      required = attr.completion?.detail === "required";
      const values = (attr.values ?? []).map(valueText);
      if (values.length) return { kind: "schema", required, values, pickable: true };
      anyValue = true;
    }
  }
  // A reference: the ids in the document it may point to.
  let analysis = analyses.get(doc);
  if (!analysis) analyses.set(doc, (analysis = analyse(doc.sliceString(0, SCAN_LIMIT))));
  const namespace = namespaceAt(doc.sliceString(Math.max(0, at.from - SCAN_LIMIT), at.from), at.element);
  const ref = referenceKind(at.element, namespace, at.attribute, analysis.declared);
  if (ref) {
    const ids = [...new Set(analysis.ids.map((d) => (ref === "pointer" ? `#${d.id}` : d.id)))];
    return { kind: "reference", required, values: ids, pickable: ref !== "idrefs" };
  }
  if (anyValue) return { kind: "any", required, values: [], pickable: false };
  const { attr } = attrSpec(specsFromDocument(doc), at.element, at.attribute);
  const values = (attr?.values ?? []).map(valueText);
  return values.length ? { kind: "document", required: false, values, pickable: true } : null;
}

const mac = typeof navigator !== "undefined" && navigator.platform.startsWith("Mac");

const LABEL: Record<AttributeHint["kind"], string> = {
  schema: "Allowed by the schema",
  reference: "Points to an id in this document",
  document: "Used in this document",
  any: "The schema allows any value",
};

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
}

/** The card's content. */
function card(view: EditorView, at: AttributeAt, hint: AttributeHint | null, doc: string | undefined): HTMLElement {
  const box = el("div", "cm-attrHint");
  const head = el("div", "cm-attrHint-head");
  head.append(el("code", "cm-attrHint-name", at.attribute), el("span", "cm-attrHint-on", " on "), el("code", "cm-attrHint-element", `<${at.element}>`));
  if (hint?.required) head.append(el("span", "cm-attrHint-required", "required"));
  box.append(head);
  if (doc) box.append(el("div", "cm-attrHint-doc", doc));
  if (!hint) return box;
  box.append(el("div", "cm-attrHint-label", LABEL[hint.kind]));
  if (hint.values.length) {
    const list = el("div", "cm-attrHint-values");
    const current = at.value?.text;
    const pickable = hint.pickable && !!at.value && !view.state.readOnly;
    for (const v of hint.values.slice(0, SHOWN)) {
      const chip = el(pickable ? "button" : "span", "cm-attrHint-value", v);
      if (v === current) chip.classList.add("cm-attrHint-current");
      if (pickable && chip instanceof HTMLButtonElement) {
        chip.type = "button";
        chip.title = `Set ${at.attribute} to “${v}”`;
        // Before the editor takes the mouse down and moves the cursor.
        chip.addEventListener("mousedown", (e) => {
          e.preventDefault();
          const now = attributeAt(view.state, at.from + 1);
          if (!now?.value || now.attribute !== at.attribute) return;
          view.dispatch({ changes: { from: now.value.from, to: now.value.to, insert: v }, userEvent: "input.complete" });
          view.focus();
        });
      }
      list.append(chip);
    }
    if (hint.values.length > SHOWN) list.append(el("span", "cm-attrHint-more", `+${hint.values.length - SHOWN} more`));
    box.append(list);
  }
  if (hint.values.length && !view.state.readOnly) box.append(el("div", "cm-attrHint-keys", `${mac ? "⌘." : "Ctrl+."} in the value suggests them at the cursor`));
  return box;
}

/** How many names a card lists before it counts the rest. */
const NAMES = 30;

function names(list: string[]): string {
  return list.length > NAMES ? `${list.slice(0, NAMES).join(", ")} and ${list.length - NAMES} more` : list.join(", ");
}

/** The element card's content. */
function elementCard(name: string, hint: ElementHint): HTMLElement {
  const box = el("div", "cm-attrHint");
  const head = el("div", "cm-attrHint-head");
  head.append(el("code", "cm-attrHint-name", `<${name}>`));
  box.append(head);
  if (hint.doc) box.append(el("div", "cm-attrHint-doc", hint.doc));
  if (hint.attributes.length) {
    box.append(el("div", "cm-attrHint-label", "Attributes"));
    const list = el("div", "cm-attrHint-values");
    for (const a of hint.attributes.slice(0, SHOWN)) {
      const chip = el("span", "cm-attrHint-value", a.name);
      if (a.required) {
        chip.classList.add("cm-attrHint-current");
        chip.title = "required";
      }
      list.append(chip);
    }
    if (hint.attributes.length > SHOWN) list.append(el("span", "cm-attrHint-more", `+${hint.attributes.length - SHOWN} more`));
    box.append(list);
  }
  if (hint.children.length || hint.text) {
    box.append(el("div", "cm-attrHint-label", "May contain"));
    const parts = hint.children.length ? names(hint.children) + (hint.text ? ", and text" : "") : "text";
    box.append(el("div", "cm-attrHint-contains", parts));
  }
  return box;
}

const theme = EditorView.theme({
  ".cm-tooltip.cm-tooltip-hover:has(> .cm-attrHint)": { padding: "8px 10px", maxWidth: "380px" },
  ".cm-attrHint": { fontFamily: "var(--font-ui)", fontSize: "var(--sm)", display: "grid", gap: "6px" },
  ".cm-attrHint-head": { display: "flex", alignItems: "baseline", gap: "2px", flexWrap: "wrap" },
  ".cm-attrHint-name, .cm-attrHint-element": { fontFamily: "var(--font-code)", fontSize: "12.5px" },
  ".cm-attrHint-name": { color: "var(--text)", fontWeight: "600" },
  ".cm-attrHint-on": { color: "var(--muted)", whiteSpace: "pre" },
  ".cm-attrHint-element": { color: "var(--muted)" },
  ".cm-attrHint-required": {
    marginLeft: "8px",
    padding: "0 6px",
    borderRadius: "999px",
    fontSize: "var(--xs)",
    lineHeight: "18px",
    color: "var(--accent-2)",
    backgroundColor: "var(--accent-2-tint)",
  },
  ".cm-attrHint-label": { color: "var(--muted)", fontSize: "var(--xs)", textTransform: "uppercase", letterSpacing: "0.04em", fontWeight: "600" },
  ".cm-attrHint-values": { display: "flex", flexWrap: "wrap", gap: "4px", maxHeight: "9.5em", overflowY: "auto" },
  ".cm-attrHint-value": {
    fontFamily: "var(--font-code)",
    fontSize: "12px",
    lineHeight: "20px",
    padding: "0 7px",
    border: "0",
    borderRadius: "5px",
    backgroundColor: "var(--hover)",
    color: "var(--text)",
    cursor: "default",
  },
  "button.cm-attrHint-value:hover": { backgroundColor: "var(--pressed)" },
  ".cm-attrHint-value.cm-attrHint-current": { backgroundColor: "var(--accent-2-tint)", color: "var(--text)", fontWeight: "600" },
  ".cm-attrHint-more": { color: "var(--muted)", fontSize: "var(--xs)", alignSelf: "center", marginLeft: "4px" },
  ".cm-attrHint-keys": { color: "var(--faint)", fontSize: "var(--xs)" },
  ".cm-attrHint-doc": { color: "var(--text)", lineHeight: "1.45" },
  ".cm-attrHint-contains": { fontFamily: "var(--font-code)", fontSize: "12px", color: "var(--text)", lineHeight: "1.5", maxHeight: "7.5em", overflowY: "auto" },
});

/** The hover cards of document tabs, for attributes and element names;
 * `outline` gives the schema's outline when it is known, and `docs` the
 * documentation its texts carry. */
export function attributeHover(outline: () => SchemaOutline | undefined, docs: () => SchemaDocs | undefined = () => undefined): Extension[] {
  return [
    hoverTooltip(
      (view, pos, side): Tooltip | null => {
        const named = elementNameAt(view.state, pos, side);
        if (named) {
          const hint = elementHint(view.state, named.name, outline(), docs());
          if (!hint) return null;
          return { pos: named.from, end: named.to, above: true, create: () => ({ dom: elementCard(named.name, hint) }) };
        }
        const at = attributeAt(view.state, pos, side);
        if (!at) return null;
        const hint = attributeHint(view.state, at, outline());
        const doc = docs()?.attributes.get(at.attribute.slice(at.attribute.indexOf(":") + 1));
        if (!hint && !doc) return null;
        return { pos: at.from, end: at.to, above: true, create: () => ({ dom: card(view, at, hint, doc) }) };
      },
      { hoverTime: 350 },
    ),
    theme,
  ];
}
