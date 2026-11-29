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
//
// A problem the check marked on the attribute or element name shows in
// the same card, above what the schema says, with its quick fixes as
// buttons (design C of the hint popup): three at first, the rest behind
// "+N more". What the schema says then folds behind a button, so the
// fix comes first. The editor's own problem box is hidden while the card
// shows, so nothing is said twice.
import type { EditorState, Extension, Text } from "@codemirror/state";
import { EditorView, hoverTooltip, type Tooltip, type TooltipView } from "@codemirror/view";
import { forEachDiagnostic, type Diagnostic } from "@codemirror/lint";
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

/** Values in a steady order, so a card reads like a table: by their
 * letters, with numbers in number order. The ids a reference may point
 * to keep the document's order. */
const collator = new Intl.Collator("en", { numeric: true });
function sorted(values: string[]): string[] {
  return [...new Set(values)].sort((x, y) => collator.compare(x, y));
}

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
      const values = sorted((attr.values ?? []).map(valueText));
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
  const values = sorted((attr?.values ?? []).map(valueText));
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

/** A problem the check marked in a card's range, where it is now. */
interface Marked {
  diagnostic: Diagnostic;
  from: number;
  to: number;
}

/** The problems marked over `from`–`to`. */
function problemsIn(view: EditorView, from: number, to: number): Marked[] {
  const found: Marked[] = [];
  forEachDiagnostic(view.state, (diagnostic, f, t) => {
    if ((f < to && t > from) || (f === t && f >= from && f <= to)) found.push({ diagnostic, from: f, to: t });
  });
  return found;
}

/** How many quick fixes a problem shows before "+N more". */
const FIXES = 3;

/** A quick fix's button label: the new value or name in code, as
 * "Use <p>"; other fixes keep their title. */
function fixLabel(name: string): (string | HTMLElement)[] {
  const value = /^Change the value to "(.*)"$/.exec(name);
  if (value) return ["Use ", el("code", "", value[1])];
  const element = /^Change to (<[^>]+>)$/.exec(name);
  if (element) return ["Use ", el("code", "", element[1])];
  const attribute = /^Change to (\S+)$/.exec(name);
  if (attribute) return ["Rename to ", el("code", "", attribute[1])];
  return [name];
}

/** A button in a card that acts as the mouse goes down, before the
 * editor takes the press and moves the cursor, and also from the
 * keyboard. A click never reaches anything else: no form is sent and
 * no link is followed. */
function actButton(className: string, label: (string | HTMLElement)[], title: string, act: () => void): HTMLButtonElement {
  const b = el("button", className);
  b.type = "button";
  b.title = title;
  b.append(...label);
  b.addEventListener("mousedown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    act();
  });
  b.addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    // A click from the keyboard (Enter or Space) has no mouse press before it.
    if (e.detail === 0) act();
  });
  return b;
}

/** A link-like button that changes only the card. */
function toggle(className: string, text: string, act: (b: HTMLButtonElement) => void): HTMLButtonElement {
  const b = el("button", className, text);
  b.type = "button";
  b.addEventListener("mousedown", (e) => e.preventDefault());
  b.addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    act(b);
  });
  return b;
}

/** The card's problem blocks: each problem's message, cut after three
 * lines with a way to read the rest, and its quick fixes. */
function problemBlocks(view: EditorView, problems: Marked[]): { dom: HTMLElement[]; mount: () => void } {
  const clamps: { text: HTMLElement; more: HTMLButtonElement }[] = [];
  const dom = problems.map(({ diagnostic: d, from, to }) => {
    const block = el("div", `cm-attrHint-problem cm-attrHint-problem-${d.severity}`);
    const line = el("div", "cm-attrHint-problemLine");
    const body = el("div", "cm-attrHint-problemBody");
    const text = el("div", "cm-attrHint-message", d.message);
    const more = toggle("cm-attrHint-link", "Show the whole message", (b) => {
      text.classList.remove("cm-attrHint-clamped");
      b.remove();
    });
    more.hidden = true;
    text.classList.add("cm-attrHint-clamped");
    clamps.push({ text, more });
    body.append(text, more);
    line.append(el("span", "cm-attrHint-dot"), body);
    block.append(line);
    const actions = view.state.readOnly ? [] : (d.actions ?? []);
    if (actions.length) {
      const row = el("div", "cm-attrHint-fixes");
      const buttons = actions.map((a) => actButton("cm-attrHint-fix", fixLabel(a.name), a.name, () => a.apply(view, from, to)));
      buttons.forEach((b, i) => {
        if (i >= FIXES) b.hidden = true;
        row.append(b);
      });
      if (buttons.length > FIXES) {
        row.append(
          toggle("cm-attrHint-link", `+${buttons.length - FIXES} more`, (b) => {
            for (const x of buttons) x.hidden = false;
            b.remove();
          }),
        );
      }
      block.append(row);
    }
    return block;
  });
  return {
    dom,
    // Once shown: offer the rest only of a message that was cut.
    mount: () => {
      for (const { text, more } of clamps) more.hidden = text.scrollHeight <= text.clientHeight + 1;
    },
  };
}

/** Wraps `parts` behind a button when there are problems above them, so
 * the fixes come first; shows them as they are otherwise. */
function folded(box: HTMLElement, parts: HTMLElement[], fold: boolean, show: string, hide: string) {
  if (!parts.length) return;
  if (!fold) {
    box.append(...parts);
    return;
  }
  const inner = el("div", "cm-attrHint-folded");
  inner.append(...parts);
  inner.hidden = true;
  const b = toggle("cm-attrHint-fold", `${show} ▾`, () => {
    inner.hidden = !inner.hidden;
    b.textContent = inner.hidden ? `${show} ▾` : `${hide} ▴`;
    b.setAttribute("aria-expanded", String(!inner.hidden));
  });
  b.setAttribute("aria-expanded", "false");
  box.append(b, inner);
}

/** How wide a grid cell may grow, in characters of the code font: the
 * longest name sets the width, up to this; a longer one spans more cells.
 * Every cell the same width keeps the names in order with no gaps. */
const CELL = 14;

/** The width a card's grid may take, and a character of its code font,
 * in pixels. */
const CARD_WIDTH = 372;
const CODE_CH = 7.3;

/** A grid of names, in even columns; a long name takes more cells. */
function grid(names: { text: string; node: HTMLElement }[]): HTMLElement {
  const list = el("div", "cm-attrHint-values");
  const widest = Math.max(...names.map((n) => n.text.length));
  const cell = Math.min(Math.max(widest, 3), CELL);
  // As many columns as fit the card's width, or as the names fill: a
  // tooltip is only as wide as its content, so the grid says how wide.
  const fit = Math.max(1, Math.floor(CARD_WIDTH / ((cell + 2) * CODE_CH + 12)));
  const spans = names.map((n) => Math.min(Math.ceil((n.text.length + 2) / (cell + 2)), fit));
  const columns = Math.min(fit, spans.reduce((a, b) => a + b, 0));
  list.style.gridTemplateColumns = `repeat(${columns}, minmax(${cell + 2}ch, 1fr))`;
  for (const [i, { text, node }] of names.entries()) {
    const span = spans[i]!;
    if (span > 1) node.style.gridColumn = `span ${span}`;
    if (text.length + 2 > fit * (cell + 2)) node.title ||= text;
    list.append(node);
  }
  return list;
}

/** The card's content. */
function card(view: EditorView, at: AttributeAt, hint: AttributeHint | null, doc: string | undefined, problems: Marked[]): TooltipView {
  const box = el("div", "cm-attrHint");
  const head = el("div", "cm-attrHint-head");
  head.append(el("code", "cm-attrHint-name", at.attribute), el("span", "cm-attrHint-on", " on "), el("code", "cm-attrHint-element", `<${at.element}>`));
  if (hint?.required) head.append(el("span", "cm-attrHint-required", "required"));
  box.append(head);
  const shown = problemBlocks(view, problems);
  box.append(...shown.dom);
  const fold = problems.length > 0;
  const parts: HTMLElement[] = [];
  if (doc) parts.push(el("div", "cm-attrHint-doc", doc));
  if (hint) {
    const label = el("div", "cm-attrHint-label", LABEL[hint.kind]);
    if (hint.values.length) label.append(el("span", "cm-attrHint-count", ` · ${hint.values.length}`));
    parts.push(label);
  }
  if (hint?.values.length) {
    const current = at.value?.text;
    const pickable = hint.pickable && !!at.value && !view.state.readOnly;
    const chips = hint.values.slice(0, SHOWN).map((v) => {
      const chip = pickable
        ? actButton("cm-attrHint-value", [v], `Set ${at.attribute} to “${v}”`, () => {
            const now = attributeAt(view.state, at.from + 1);
            if (!now?.value || now.attribute !== at.attribute) return;
            view.dispatch({ changes: { from: now.value.from, to: now.value.to, insert: v }, userEvent: "input.complete" });
            view.focus();
          })
        : el("span", "cm-attrHint-value", v);
      if (v === current) chip.classList.add("cm-attrHint-current");
      return { text: v, node: chip };
    });
    const list = grid(chips);
    if (hint.values.length > SHOWN) list.append(el("span", "cm-attrHint-more", `+${hint.values.length - SHOWN} more`));
    parts.push(list);
    if (!view.state.readOnly) parts.push(el("div", "cm-attrHint-keys", `${mac ? "⌘." : "Ctrl+."} in the value suggests them at the cursor`));
  }
  const what = hint?.kind === "reference" ? "ids" : hint?.kind === "document" ? "values used here" : "allowed values";
  const count = hint?.values.length ? `all ${hint.values.length} ` : "";
  folded(box, parts, fold, hint ? `Show ${count}${what}` : "Show the description", hint ? `Hide the ${what}` : "Hide the description");
  return { dom: box, mount: shown.mount };
}

/** How many names a card lists before it counts the rest. */
const NAMES = 30;

function names(list: string[]): string {
  return list.length > NAMES ? `${list.slice(0, NAMES).join(", ")} and ${list.length - NAMES} more` : list.join(", ");
}

/** The element card's content. */
function elementCard(view: EditorView, name: string, hint: ElementHint | null, problems: Marked[]): TooltipView {
  const box = el("div", "cm-attrHint");
  const head = el("div", "cm-attrHint-head");
  head.append(el("code", "cm-attrHint-name", `<${name}>`));
  box.append(head);
  const shown = problemBlocks(view, problems);
  box.append(...shown.dom);
  const parts: HTMLElement[] = [];
  if (hint?.doc) parts.push(el("div", "cm-attrHint-doc", hint.doc));
  if (hint?.attributes.length) {
    const label = el("div", "cm-attrHint-label", "Attributes");
    label.append(el("span", "cm-attrHint-count", ` · ${hint.attributes.length}`));
    parts.push(label);
    const chips = hint.attributes.slice(0, SHOWN).map((a) => {
      const chip = el("span", "cm-attrHint-value", a.name);
      if (a.required) {
        chip.classList.add("cm-attrHint-current");
        chip.title = "required";
      }
      return { text: a.name, node: chip };
    });
    const list = grid(chips);
    if (hint.attributes.length > SHOWN) list.append(el("span", "cm-attrHint-more", `+${hint.attributes.length - SHOWN} more`));
    parts.push(list);
  }
  if (hint && (hint.children.length || hint.text)) {
    parts.push(el("div", "cm-attrHint-label", "May contain"));
    const contents = hint.children.length ? names(hint.children) + (hint.text ? ", and text" : "") : "text";
    parts.push(el("div", "cm-attrHint-contains", contents));
  }
  folded(box, parts, problems.length > 0, `Show what <${name}> allows`, `Hide what <${name}> allows`);
  return { dom: box, mount: shown.mount };
}

const theme = EditorView.theme({
  ".cm-tooltip.cm-tooltip-hover:has(> .cm-attrHint)": { padding: "10px 12px", maxWidth: "400px" },
  // The card shows the problems under the pointer itself.
  ".cm-tooltip.cm-tooltip-hover:has(> .cm-attrHint) > .cm-tooltip-lint": { display: "none" },
  ".cm-attrHint": { fontFamily: "var(--font-ui)", fontSize: "var(--sm)", display: "grid", gap: "8px" },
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
  ".cm-attrHint-label": { color: "var(--muted)", fontSize: "var(--xs)", textTransform: "uppercase", letterSpacing: "0.04em", fontWeight: "600", marginTop: "2px" },
  ".cm-attrHint-count": { color: "var(--faint)", fontWeight: "400", letterSpacing: "0" },
  // Even columns, as many as `grid` works out; rows keep their height
  // when the list scrolls.
  ".cm-attrHint-values": {
    display: "grid",
    gridAutoRows: "22px",
    gap: "4px",
    fontFamily: "var(--font-code)",
    fontSize: "12px",
    // Seven whole rows, then the list scrolls.
    maxHeight: "178px",
    overflowY: "auto",
  },
  ".cm-attrHint-value": {
    font: "inherit",
    lineHeight: "22px",
    padding: "0 8px",
    border: "0",
    borderRadius: "5px",
    // A touch stronger than --hover, so the cells stand out from the
    // frosted card in the dark theme too.
    backgroundColor: "color-mix(in srgb, var(--text) 7%, transparent)",
    color: "var(--text)",
    textAlign: "left",
    whiteSpace: "nowrap",
    overflow: "hidden",
    textOverflow: "ellipsis",
    cursor: "default",
  },
  "button.cm-attrHint-value:hover": { backgroundColor: "color-mix(in srgb, var(--text) 13%, transparent)" },
  ".cm-attrHint-value.cm-attrHint-current": { backgroundColor: "var(--accent-2-tint)", color: "var(--text)", fontWeight: "600" },
  ".cm-attrHint-more": { color: "var(--muted)", fontFamily: "var(--font-ui)", fontSize: "var(--xs)", alignSelf: "center", marginLeft: "4px" },
  ".cm-attrHint-keys": { color: "var(--faint)", fontSize: "var(--xs)", borderTop: "1px solid var(--border)", paddingTop: "6px" },
  ".cm-attrHint-doc": { color: "var(--text)", lineHeight: "1.45" },
  ".cm-attrHint-contains": { fontFamily: "var(--font-code)", fontSize: "12px", color: "var(--text)", lineHeight: "1.5", maxHeight: "7.5em", overflowY: "auto" },
  ".cm-attrHint-folded": { display: "grid", gap: "8px" },
  ".cm-attrHint-folded[hidden]": { display: "none" },
  ".cm-attrHint-fold": {
    font: "inherit",
    textAlign: "left",
    padding: "4px 8px",
    border: "0",
    borderRadius: "6px",
    backgroundColor: "color-mix(in srgb, var(--text) 7%, transparent)",
    color: "var(--text)",
    cursor: "default",
  },
  ".cm-attrHint-fold:hover": { backgroundColor: "color-mix(in srgb, var(--text) 13%, transparent)" },
  // A problem: its message and quick fixes on a tint of its severity.
  ".cm-attrHint-problem": {
    display: "grid",
    gap: "8px",
    padding: "8px 10px",
    borderRadius: "7px",
    "--problem": "var(--danger)",
    backgroundColor: "color-mix(in srgb, var(--problem) 10%, transparent)",
  },
  ".cm-attrHint-problem-warning": { "--problem": "var(--accent-2)" },
  ".cm-attrHint-problem-info, .cm-attrHint-problem-hint": { "--problem": "var(--accent)" },
  ".cm-attrHint-problemLine": { display: "flex", gap: "8px", alignItems: "baseline" },
  ".cm-attrHint-dot": { flex: "none", width: "8px", height: "8px", borderRadius: "50%", backgroundColor: "var(--problem)", transform: "translateY(-1px)" },
  ".cm-attrHint-problemBody": { display: "grid", gap: "2px", minWidth: "0" },
  ".cm-attrHint-message": { color: "var(--text)", lineHeight: "1.45", overflowWrap: "anywhere" },
  ".cm-attrHint-clamped": { display: "-webkit-box", WebkitLineClamp: "3", WebkitBoxOrient: "vertical", overflow: "hidden" },
  ".cm-attrHint-link": {
    font: "inherit",
    fontSize: "var(--xs)",
    justifySelf: "start",
    alignSelf: "center",
    padding: "0",
    border: "0",
    background: "none",
    // The accent that reads as text in both themes.
    color: "var(--focus-border)",
    cursor: "pointer",
  },
  ".cm-attrHint-link:hover": { textDecoration: "underline" },
  ".cm-attrHint-link[hidden], .cm-attrHint-fix[hidden]": { display: "none" },
  ".cm-attrHint-fixes": { display: "flex", flexWrap: "wrap", gap: "6px", alignItems: "center" },
  ".cm-attrHint-fix": {
    font: "inherit",
    lineHeight: "20px",
    padding: "1px 8px",
    border: "1px solid var(--border)",
    borderRadius: "6px",
    backgroundColor: "var(--surface)",
    color: "var(--text)",
    cursor: "default",
  },
  ".cm-attrHint-fix:hover": { borderColor: "var(--strong)", backgroundColor: "var(--hover)" },
  ".cm-attrHint-fix code": { fontFamily: "var(--font-code)", fontSize: "12px", color: "var(--focus-border)", fontWeight: "500" },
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
          // A problem at a tag is marked from its "<".
          const problems = problemsIn(view, named.from - 1, named.to);
          if (!hint && !problems.length) return null;
          return { pos: named.from, end: named.to, above: true, create: () => elementCard(view, named.name, hint, problems) };
        }
        const at = attributeAt(view.state, pos, side);
        if (!at) return null;
        const hint = attributeHint(view.state, at, outline());
        const doc = docs()?.attributes.get(at.attribute.slice(at.attribute.indexOf(":") + 1));
        const problems = problemsIn(view, at.from, at.to);
        if (!hint && !doc && !problems.length) return null;
        return { pos: at.from, end: at.to, above: true, create: () => card(view, at, hint, doc, problems) };
      },
      // A fix or a picked value changes the text the card was made for.
      { hoverTime: 350, hideOnChange: true },
    ),
    theme,
  ];
}
