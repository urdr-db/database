// Editing actions on elements, as in Oxygen XML Editor (issue #666):
// Surround with Tags, Surround with the Last Tag, Delete Element Tags,
// Split Element, Join Elements and Rename Element, for document and
// stylesheet tabs. They work on a tolerant scan of the text's tags
// (`elements.ts`), so they work in a half-edited document too. Which keys
// run them is the keymap preset's choice (`keymaps.ts`); the editor's
// right-click menu and Ctrl+K offer them whatever the preset.
import { EditorSelection, StateEffect, StateField, type ChangeSpec, type EditorState } from "@codemirror/state";
import { EditorView, showTooltip, type Command, type Tooltip } from "@codemirror/view";
import type { SchemaOutline } from "@urdr/client";
import { idTarget, pointersTo, renameId } from "./idLinks";
import type { Found } from "../lib/found";
import { deleteTags, elementAt, join, matchingTag, selectElement as selectElementRange, split, tagNames } from "./elements";
import { elementChoices, type ElementChoice } from "./xmlComplete";

/** A tag to wrap with: its name, what else its start tag says, and the
 * attributes to fill in. */
export interface Wrap {
  name: string;
  attributes: string;
  required: string[];
}

/** What was typed in the picker, a name perhaps with attributes such as
 * `hi rend="italic"`; undefined when it is not one. */
export function parseTyped(typed: string): Wrap | undefined {
  const m = /^\s*<?\s*([A-Za-z_\u00C0-\uFFFF][-.\w:\u00B7\u00C0-\uFFFF]*)(.*?)\s*\/?>?\s*$/.exec(typed);
  if (!m) return undefined;
  const attributes = m[2]!.trim();
  return { name: m[1]!, attributes: attributes ? ` ${attributes}` : "", required: [] };
}

/** The tag last wrapped with, for Surround with the Last Tag. Shared by
 * every tab, as in Oxygen. */
let last: Wrap | undefined;

/** Wraps each selection in `w` as it is, without re-indenting it. The
 * cursor goes into the first required attribute's value, or else before
 * the end tag. */
export function surround(view: EditorView, w: Wrap): boolean {
  if (view.state.readOnly) return false;
  last = w;
  const required = w.required.map((a) => ` ${a}=""`).join("");
  const open = `<${w.name}${w.attributes}${required}>`;
  const close = `</${w.name}>`;
  const firstValue = w.required.length ? `<${w.name}${w.attributes} ${w.required[0]}="`.length : -1;
  const tr = view.state.changeByRange((range) => {
    const changes: ChangeSpec[] = [
      { from: range.from, insert: open },
      { from: range.to, insert: close },
    ];
    const cursor = firstValue >= 0 ? range.from + firstValue : range.to + open.length;
    return { changes, range: EditorSelection.cursor(cursor) };
  });
  view.dispatch(view.state.update(tr, { scrollIntoView: true, userEvent: "input.surround" }));
  return true;
}

/** Says something briefly in the editor, as a tooltip at the cursor. */
const sayEffect = StateEffect.define<string | null>();
const saying = StateField.define<Tooltip | null>({
  create: () => null,
  update(value, tr) {
    for (const e of tr.effects) if (e.is(sayEffect)) value = e.value === null ? null : noteTooltip(tr.state, e.value);
    return tr.docChanged || tr.selection ? (tr.effects.some((e) => e.is(sayEffect)) ? value : null) : value;
  },
  provide: (f) => showTooltip.from(f),
});

function noteTooltip(state: EditorState, text: string): Tooltip {
  return {
    pos: state.selection.main.head,
    above: true,
    create: () => {
      const dom = document.createElement("div");
      dom.className = "cm-element-note";
      dom.setAttribute("role", "status");
      dom.textContent = text;
      return { dom };
    },
  };
}

function say(view: EditorView, text: string) {
  view.dispatch({ effects: sayEffect.of(text) });
  setTimeout(() => {
    if (view.state.field(saying, false)) view.dispatch({ effects: sayEffect.of(null) });
  }, 3500);
}

export const deleteElementTags: Command = (view) => {
  if (view.state.readOnly) return false;
  const edits = deleteTags(view.state.doc.toString(), view.state.selection.main.head);
  if (!edits) {
    say(view, "There is no element here to remove the tags of.");
    return true;
  }
  view.dispatch({ changes: edits.map((e) => ({ from: e.start, to: e.end, insert: e.text })), userEvent: "delete.tags", scrollIntoView: true });
  return true;
};

export const splitElement: Command = (view) => {
  if (view.state.readOnly) return false;
  const s = split(view.state.doc.toString(), view.state.selection.main.head);
  if (!s) {
    say(view, "Put the cursor in an element's content to split it.");
    return true;
  }
  view.dispatch({ changes: { from: s.edit.start, to: s.edit.end, insert: s.edit.text }, selection: { anchor: s.caret }, userEvent: "input.split", scrollIntoView: true });
  return true;
};

export const joinElements: Command = (view) => {
  if (view.state.readOnly) return false;
  const e = join(view.state.doc.toString(), view.state.selection.main.head);
  if (!e) {
    say(view, "Put the cursor between two elements with the same name and attributes to join them.");
    return true;
  }
  view.dispatch({ changes: { from: e.start, to: e.end, insert: e.text }, selection: { anchor: e.start + e.text.length }, userEvent: "delete.join", scrollIntoView: true });
  return true;
};

/** Selects the element's start and end tag names together, so that what
 * is typed renames both. On an id or a pointer to one, it selects the id
 * and its pointers instead (`idLinks.ts`). */
export const renameElement: Command = (view) => {
  const head = view.state.selection.main.head;
  const text = view.state.doc.toString();
  // On a tag's name; on an id; or anywhere in the element.
  let ranges = tagNames(text, head);
  if (!ranges && renameId(view)) return true;
  const inner = ranges ? undefined : elementAt(text, head);
  if (inner) ranges = tagNames(text, inner.open.nameStart);
  if (!ranges) {
    say(view, "There is no element here to rename.");
    return true;
  }
  view.dispatch({ selection: EditorSelection.create(ranges.map((r) => EditorSelection.range(r.start, r.end))), scrollIntoView: true });
  return true;
};

/** Goes from a pointer to the element with its id. */
export const goToId: Command = (view) => {
  const to = idTarget(view);
  if (to === undefined) say(view, "Put the cursor on an id or a #pointer to go to it.");
  else if (to === "here") say(view, "This is where the id is given. Find pointers lists what points to it.");
  else if (to === "missing") say(view, "No element has this id.");
  else view.dispatch({ selection: { anchor: to }, scrollIntoView: true });
  return true;
};

/** Lists the pointers to the id at the cursor with `show`. */
export function findPointers(show: (found: Found) => void): Command {
  return (view) => {
    const found = pointersTo(view);
    if (found) show(found);
    else say(view, "Put the cursor on an id or a #pointer to find what points to it.");
    return true;
  };
}

/** Selects the element around the selection; again, the next one out. */
export const selectElement: Command = (view) => {
  const { from, to } = view.state.selection.main;
  const r = selectElementRange(view.state.doc.toString(), from, to);
  if (!r) {
    say(view, "There is no element here to select.");
    return true;
  }
  view.dispatch({ selection: { anchor: r.start, head: r.end }, scrollIntoView: true });
  return true;
};

/** From a start tag to its end tag and back; elsewhere, to the start tag
 * of the element around the cursor. */
export const goToMatchingTag: Command = (view) => {
  const to = matchingTag(view.state.doc.toString(), view.state.selection.main.head);
  if (to === undefined) {
    say(view, "There is no tag here to match.");
    return true;
  }
  view.dispatch({ selection: { anchor: to }, scrollIntoView: true });
  return true;
};

// ---------- Surround with Tags: the picker ----------

interface Picker {
  pos: number;
  choices: ElementChoice[];
}

const openPicker = StateEffect.define<Picker | null>();

const picker = StateField.define<Picker | null>({
  create: () => null,
  update(value, tr) {
    for (const e of tr.effects) if (e.is(openPicker)) return e.value;
    return tr.docChanged ? null : value;
  },
  provide: (f) => showTooltip.compute([f], (state) => {
    const p = state.field(f);
    return p ? { pos: p.pos, above: false, create: (view) => pickerDom(view, p) } : null;
  }),
});

/** Surround with Tags, given the outline of the tab's schema. */
export function surroundWithTags(outline: () => SchemaOutline | undefined): Command {
  return (view) => {
    if (view.state.readOnly) return false;
    const sel = view.state.selection.main;
    const choices = elementChoices(view.state.doc.toString(), sel.from, sel.to, outline());
    view.dispatch({ effects: openPicker.of({ pos: sel.from, choices }) });
    return true;
  };
}

/** Surround with the Last Tag; the picker when nothing was wrapped yet. */
export function surroundWithLastTag(outline: () => SchemaOutline | undefined): Command {
  return (view) => (last ? surround(view, last) : surroundWithTags(outline)(view));
}

function pickerDom(view: EditorView, p: Picker) {
  const dom = document.createElement("div");
  dom.className = "cm-surround";
  const input = document.createElement("input");
  input.className = "cm-textfield";
  input.setAttribute("aria-label", "Element name");
  input.placeholder = p.choices.length ? "Element name, or pick one" : 'Element name, such as hi rend="italic"';
  input.spellcheck = false;
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-expanded", "true");
  const list = document.createElement("ul");
  list.setAttribute("role", "listbox");
  list.setAttribute("aria-label", "Elements allowed here");
  list.id = `cm-surround-${Math.random().toString(36).slice(2)}`;
  input.setAttribute("aria-controls", list.id);
  dom.append(input, list);

  let shown: { wrap: Wrap; label: string; detail: string; fits?: boolean }[] = [];
  let active = 0;
  const close = () => {
    view.dispatch({ effects: openPicker.of(null) });
    view.focus();
  };
  const take = (w: Wrap | undefined) => {
    view.dispatch({ effects: openPicker.of(null) });
    view.focus();
    if (w) surround(view, w);
  };
  const render = () => {
    const typed = input.value.trim();
    const word = typed.split(/\s/)[0]!.replace(/^</, "").toLowerCase();
    const matching = p.choices.filter((c) => !word || c.name.toLowerCase().includes(word));
    // Those starting with what was typed first, keeping the groups.
    matching.sort((a, b) => Number(b.fits) - Number(a.fits) || Number(b.name.toLowerCase().startsWith(word)) - Number(a.name.toLowerCase().startsWith(word)));
    shown = matching.map((c) => ({
      wrap: { name: c.name, attributes: "", required: c.required },
      label: c.name,
      detail: c.required.length ? `needs ${c.required.join(", ")}` : "",
      fits: c.fits,
    }));
    const asTyped = parseTyped(typed);
    // What was typed, as typed: first when it has attributes or nothing
    // listed matches it, else last, so that Enter takes the highlighted
    // listed name while only part of a name is typed.
    if (asTyped && !p.choices.some((c) => c.name === typed)) {
      const entry = { wrap: asTyped, label: typed.replace(/^<|\/?>$/g, ""), detail: "as typed" };
      if (shown.length && !asTyped.attributes) shown.push(entry);
      else shown.unshift(entry);
    }
    active = Math.min(active, Math.max(shown.length - 1, 0));
    list.replaceChildren();
    let group: string | undefined;
    shown.forEach((s, i) => {
      const fits = s.fits;
      const heading = fits === undefined ? undefined : fits ? "Fits the selection" : "Also allowed here";
      if (heading && heading !== group && p.choices.some((c) => c.fits) && p.choices.some((c) => !c.fits)) {
        const h = document.createElement("li");
        h.className = "cm-surround-group";
        h.setAttribute("role", "presentation");
        h.textContent = heading;
        list.append(h);
      }
      group = heading ?? group;
      const li = document.createElement("li");
      li.setAttribute("role", "option");
      li.id = `${list.id}-${i}`;
      if (i === active) {
        li.setAttribute("aria-selected", "true");
        input.setAttribute("aria-activedescendant", li.id);
      }
      const name = document.createElement("span");
      name.className = "cm-surround-name";
      name.textContent = s.label;
      li.append(name);
      if (s.detail) {
        const d = document.createElement("span");
        d.className = "cm-completionDetail";
        d.textContent = s.detail;
        li.append(d);
      }
      li.addEventListener("mousedown", (e) => {
        e.preventDefault();
        take(s.wrap);
      });
      list.append(li);
    });
    if (!shown.length) {
      const li = document.createElement("li");
      li.className = "cm-surround-empty";
      li.setAttribute("role", "presentation");
      li.textContent = p.choices.length ? "No allowed element by that name; type a whole name to use it anyway." : "Type the element's name.";
      list.append(li);
    }
    list.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  };
  input.addEventListener("input", () => {
    active = 0;
    render();
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (shown.length) active = (active + (e.key === "ArrowDown" ? 1 : shown.length - 1)) % shown.length;
      render();
    } else if (e.key === "Enter" || e.key === "Tab") {
      e.preventDefault();
      take(shown[active]?.wrap ?? parseTyped(input.value));
    } else if (e.key === "Escape") {
      e.preventDefault();
      close();
    }
    e.stopPropagation();
  });
  input.addEventListener("blur", () => {
    // Clicking away closes it; a click on an entry is taken on mousedown.
    setTimeout(() => {
      if (view.state.field(picker, false) === p && !dom.contains(document.activeElement)) view.dispatch({ effects: openPicker.of(null) });
    });
  });
  render();
  return {
    dom,
    mount: () => input.focus(),
  };
}

export const elementActionsTheme = EditorView.theme({
  // The tooltip box is the picker itself. The field, rounded all round,
  // sits just inside its top; its own line is the only one between it and
  // the list.
  ".cm-tooltip.cm-surround": { padding: "6px 0" },
  ".cm-surround": { display: "flex", flexDirection: "column", minWidth: "260px", fontFamily: "var(--font-ui)" },
  ".cm-surround .cm-textfield": {
    height: "30px",
    padding: "0 10px",
    margin: "0 6px",
    border: "1px solid var(--border)",
    borderRadius: "6px",
    background: "var(--surface)",
    color: "var(--text)",
    fontFamily: "var(--font-code)",
    fontSize: "12.5px",
    outline: "0",
  },
  // A field's own border turns green on focus (docs/studio/design.md).
  ".cm-surround .cm-textfield:focus, .cm-surround .cm-textfield:focus-visible": { outline: "none", boxShadow: "none", borderColor: "var(--focus-border)" },
  ".cm-surround ul": {
    listStyle: "none",
    margin: "0",
    padding: "4px 6px 0",
    maxHeight: "16em",
    overflowY: "auto",
    fontFamily: "var(--font-code)",
    fontSize: "12.5px",
  },
  ".cm-surround li[role=option]": { padding: "2px 8px", borderRadius: "5px", lineHeight: "20px", cursor: "pointer", display: "flex", justifyContent: "space-between" },
  ".cm-surround li[aria-selected]": { backgroundColor: "var(--accent-2-tint)", color: "var(--text)" },
  // Group heads read like Studio's other section labels (`.label`).
  ".cm-surround .cm-surround-group": {
    padding: "8px 8px 4px",
    color: "var(--muted)",
    fontFamily: "var(--font-ui)",
    fontSize: "var(--xs)",
    fontWeight: "600",
    letterSpacing: "0.04em",
    textTransform: "uppercase",
  },
  ".cm-surround .cm-surround-group:not(:first-child)": {
    marginTop: "6px",
    borderTop: "1px solid var(--border)", // square
  },
  ".cm-surround .cm-surround-empty": { padding: "2px 8px", color: "var(--muted)", fontFamily: "var(--font-ui)" },
  ".cm-element-note": { padding: "4px 8px", fontFamily: "var(--font-ui)", fontSize: "var(--sm)" },
});

/** The actions' state and look; the keys come from the keymap preset. */
export function elementActions() {
  return [picker, saying, elementActionsTheme];
}

/** The element actions as menus and Ctrl+K list them. */
export const ELEMENT_ACTIONS = [
  { action: "surroundWithTags", label: "Surround with tags…" },
  { action: "surroundWithLastTag", label: "Surround with the last tag" },
  { action: "renameElement", label: "Rename element" },
  { action: "deleteElementTags", label: "Delete element tags" },
  { action: "splitElement", label: "Split element" },
  { action: "joinElements", label: "Join elements" },
  { action: "selectElement", label: "Select element" },
  { action: "goToMatchingTag", label: "Go to matching tag" },
] as const;

/** The element actions that change nothing, offered in a read-only tab. */
export const READING_ACTIONS: ReadonlySet<string> = new Set(["renameElement", "selectElement", "goToMatchingTag"]);
