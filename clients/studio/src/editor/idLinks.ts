// TEI id links in a document (ST-12c part 2): going from a `#id` pointer
// (or an IDREF) to the element with that id, also in another document
// (`persons.xml#p1`, as the Urðr-XML VS Code extension does), listing the
// pointers to an id, and renaming an id together with its pointers. Uses the same reading
// of ids and references as the document's reference check
// (`analyse` in `xmlrefs.ts`), so what is linked is what is checked.
import { EditorSelection } from "@codemirror/state";
import type { Command, EditorView } from "@codemirror/view";
import { analyse, type Analysis, type OutsidePointer } from "./xmlrefs";
import type { Found } from "../lib/found";

/** An id in the text: where an element gets it, or a reference to it. */
export interface IdSpan {
  id: string;
  from: number;
  to: number;
  definition: boolean;
}

/** Every place `id` is given or pointed to, in document order. */
export function idSpans(a: Analysis, id: string): IdSpan[] {
  const spans: IdSpan[] = [
    ...a.ids.filter((d) => d.id === id).map((d) => ({ id, from: d.at, to: d.at + d.length, definition: true })),
    ...a.references.filter((r) => r.id === id).map((r) => ({ id, from: r.at, to: r.at + r.length, definition: false })),
  ];
  return spans.sort((x, y) => x.from - y.from);
}

/** The id or reference at `pos`, if any. */
export function idAt(a: Analysis, pos: number): IdSpan | undefined {
  const d = a.ids.find((s) => s.at <= pos && pos <= s.at + s.length);
  if (d) return { id: d.id, from: d.at, to: d.at + d.length, definition: true };
  const r = a.references.find((s) => s.at <= pos && pos <= s.at + s.length);
  return r ? { id: r.id, from: r.at, to: r.at + r.length, definition: false } : undefined;
}

/** The id at the cursor, with the document's analysis. */
function here(view: EditorView): { a: Analysis; hit: IdSpan } | undefined {
  const a = analyse(view.state.doc.toString());
  const hit = idAt(a, view.state.selection.main.head);
  return hit && { a, hit };
}

/** Selects every place the id at the cursor is given or pointed to, so
 * that what is typed renames them all; false when there is no id here. */
export const renameId: Command = (view) => {
  const h = here(view);
  if (!h) return false;
  const spans = idSpans(h.a, h.hit.id);
  const main = spans.findIndex((s) => s.from === h.hit.from);
  view.dispatch({ selection: EditorSelection.create(spans.map((s) => EditorSelection.range(s.from, s.to)), Math.max(main, 0)), scrollIntoView: true });
  return true;
};

/** Where the id at the cursor is given, from a pointer to it; undefined
 * when the cursor is on no id, `here` when it is on the id itself. */
export function idTarget(view: EditorView): number | "here" | "missing" | undefined {
  const h = here(view);
  if (!h) return undefined;
  if (h.hit.definition) return "here";
  const d = h.a.ids.find((x) => x.id === h.hit.id);
  return d ? d.at : "missing";
}

/** The pointers to the id at the cursor, for the Found panel; undefined
 * when the cursor is on no id. */
export function pointersTo(view: EditorView): Found | undefined {
  const h = here(view);
  if (!h) return undefined;
  const doc = view.state.doc;
  const items = idSpans(h.a, h.hit.id)
    .filter((s) => !s.definition)
    .map((s) => {
      const line = doc.lineAt(s.from);
      return { from: s.from, line: line.number, column: s.from - line.from + 1, label: `#${s.id}`, text: line.text.trim().slice(0, 200) };
    });
  return { kind: "pointers", title: `Pointers to #${h.hit.id}`, items, total: items.length };
}

/** The pointer into another document at `pos` in `text`, such as
 * `persons.xml#p1`, if any. */
export function outsidePointerAt(text: string, pos: number): OutsidePointer | undefined {
  return analyse(text).outside.find((p) => p.at <= pos && pos <= p.at + p.length);
}

/** Where `text` gives an element the id `id`: the id's value. */
export function idDefinition(text: string, id: string): { from: number; to: number } | undefined {
  const d = analyse(text).ids.find((x) => x.id === id);
  return d && { from: d.at, to: d.at + d.length };
}
