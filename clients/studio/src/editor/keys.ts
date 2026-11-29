// The editing keys and helpers people know from VS Code, for every tab of
// the workbench's editor (ST-12, decision ST-D14): pairs of brackets and
// quotes that wrap a selection, Emmet on Ctrl/⌘E, tag pairs renamed
// together, comments, line moves, several cursors, find and replace and
// go to line. While the editor has focus it takes keys the browser also
// uses (Ctrl/⌘ D, E, F, G, H, L); elsewhere the browser keeps them.
import { EditorSelection, EditorState, type Extension, type Transaction, type TransactionSpec } from "@codemirror/state";
import { EditorView, crosshairCursor, keymap, rectangularSelection, type Command, type KeyBinding } from "@codemirror/view";
import { closeBrackets, closeBracketsKeymap, snippet } from "@codemirror/autocomplete";
import { copyLineDown, copyLineUp, moveLineDown, moveLineUp, selectLine, toggleComment } from "@codemirror/commands";
import { syntaxTree } from "@codemirror/language";
import { gotoLine, highlightSelectionMatches, openSearchPanel, search, searchKeymap } from "@codemirror/search";
import type { SyntaxNode } from "@lezer/common";
import expand, { extract } from "emmet";
import { findPanel } from "./findPanel";
import type { Action } from "./keymaps";

/**
 * Expands the Emmet abbreviation before the cursor, such as
 * `div.letter>p*2`, into tags; Tab then moves through the places left
 * to fill. Does nothing, and lets the key through, where there is none.
 */
export const expandAbbreviation: Command = (view) => {
  const { state } = view;
  const sel = state.selection.main;
  if (!sel.empty || state.readOnly) return false;
  const line = state.doc.lineAt(sel.head);
  const found = extract(line.text, sel.head - line.from, { type: "markup", lookAhead: true });
  if (!found?.abbreviation) return false;
  let text: string;
  try {
    text = expand(found.abbreviation, {
      syntax: "xml",
      options: {
        // CodeMirror's snippet fields.
        "output.field": (index: number, placeholder: string) => `\${${index}${placeholder ? `:${placeholder.replace(/[{}]/g, "")}` : ""}}`,
        // A tab per level, which the snippet turns into the editor's indent unit.
        "output.indent": "\t",
      },
    });
  } catch {
    // Not an abbreviation after all, such as plain text.
    return false;
  }
  if (!text || text === found.abbreviation) return false;
  snippet(text)(view, { label: found.abbreviation }, line.from + found.start, line.from + found.end);
  return true;
};

/** The name node of the tag an element's open or close tag is in. */
function tagName(tag: SyntaxNode | null): SyntaxNode | null {
  return tag?.getChild("TagName") ?? null;
}

/**
 * Typing in the name of an opening tag renames its closing tag, and the
 * other way round, as long as both had the same name before the edit.
 */
const renameTagPairs = EditorState.transactionFilter.of((tr: Transaction): Transaction | readonly (Transaction | TransactionSpec)[] => {
  if (!tr.docChanged || !(tr.isUserEvent("input") || tr.isUserEvent("delete")) || tr.startState.selection.ranges.length > 1) return tr;
  let at = -1;
  let count = 0;
  tr.changes.iterChangedRanges((fromA) => {
    at = fromA;
    count++;
  });
  if (count !== 1) return tr;
  const start = tr.startState;
  const tree = syntaxTree(start);
  const node = tree.resolveInner(at, 1).name === "TagName" ? tree.resolveInner(at, 1) : tree.resolveInner(at, -1);
  if (node.name !== "TagName") return tr;
  const tag = node.parent;
  const element = tag?.parent;
  if (!tag || element?.name !== "Element" || (tag.name !== "OpenTag" && tag.name !== "CloseTag")) return tr;
  const other = tagName(tag.name === "OpenTag" ? element.lastChild : element.firstChild);
  if (!other || other.from === node.from || (other.parent?.name !== "OpenTag" && other.parent?.name !== "CloseTag")) return tr;
  const name = start.sliceDoc(node.from, node.to);
  if (start.sliceDoc(other.from, other.to) !== name) return tr;
  // The edited name, read from the new text.
  const from = tr.changes.mapPos(node.from, -1);
  const to = tr.changes.mapPos(node.to, 1);
  const renamed = tr.newDoc.sliceString(from, to);
  if (!/^[^\s<>/="']*$/.test(renamed) || renamed === name) return tr;
  return [tr, { changes: { from: tr.changes.mapPos(other.from, -1), to: tr.changes.mapPos(other.to, 1), insert: renamed }, sequential: true }];
});

const vscodeKeys: KeyBinding[] = [
  { key: "Mod-e", run: expandAbbreviation, preventDefault: true },
  { key: "Mod-l", run: selectLine, preventDefault: true },
  // Go to line is Ctrl+G on every system, as in VS Code.
  { key: "Ctrl-g", run: gotoLine, preventDefault: true },
  { key: "Mod-h", mac: "Mod-Alt-f", run: openSearchPanel, preventDefault: true },
];

/** How far, in pixels, the mouse may move between press and release for
 * it to still count as a click rather than a drag. */
const CLICK_SLOP = 4;

/** A plain click places the cursor where the mouse is let go, whatever the
 * editor made of the press. Safari's engine, which the desktop app uses on
 * a Mac, can hand the editor the press with the page's layout from before
 * a scroll it has just shown: the editor then reads the press as landing
 * as many lines higher as the view was scrolled: the cursor lands there,
 * or the slightest move before release selects from that line to the
 * right one. The release is read with the layout as shown, so a press and
 * release in one spot end as a cursor where the mouse is. Drags, double
 * clicks and clicks with Shift, Alt, Ctrl or ⌘ keep the editor's own
 * handling. */
const pendingRelease = new WeakMap<EditorView, () => void>();
const clickPlacesCursor = EditorView.domEventHandlers({
  mousedown(down, view) {
    // A release that never came, as when text was dragged away.
    pendingRelease.get(view)?.();
    pendingRelease.delete(view);
    if (down.button !== 0 || down.detail > 1 || down.shiftKey || down.altKey || down.ctrlKey || down.metaKey) return false;
    // On the window, so that it runs after the editor's own handler of
    // the release, which listens on the document.
    const win = view.contentDOM.ownerDocument.defaultView ?? window;
    const up = (e: MouseEvent) => {
      win.removeEventListener("mouseup", up);
      pendingRelease.delete(view);
      if (Math.max(Math.abs(e.clientX - down.clientX), Math.abs(e.clientY - down.clientY)) > CLICK_SLOP) return;
      const { ranges, main } = view.state.selection;
      if (ranges.length !== 1) return;
      const at = view.posAndSideAtCoords({ x: e.clientX, y: e.clientY }, false);
      if (main.empty && main.head === at.pos) return;
      view.dispatch({ selection: EditorSelection.cursor(at.pos, at.assoc), userEvent: "select.pointer" });
    };
    win.addEventListener("mouseup", up);
    pendingRelease.set(view, () => win.removeEventListener("mouseup", up));
    return false;
  },
});

/** The keys and helpers; put them after the tab's own keys. */
export function editingKeys(): Extension[] {
  return [
    EditorState.allowMultipleSelections.of(true),
    // Alt+click adds a cursor, Shift+Alt+drag selects a column, as in VS Code.
    EditorView.clickAddsSelectionRange.of((e) => e.altKey),
    rectangularSelection({ eventFilter: (e) => e.altKey && e.shiftKey }),
    crosshairCursor({ key: "Alt" }),
    clickPlacesCursor,
    closeBrackets(),
    renameTagPairs,
    highlightSelectionMatches(),
    search({ top: true, createPanel: findPanel }),
    keymap.of([...closeBracketsKeymap, ...vscodeKeys, ...searchKeymap]),
  ];
}

/** The actions every editor tab has, for the keymap presets (`keymaps.ts`). */
export const commonActions: Partial<Record<Action, Command>> = {
  toggleComment,
  goToLine: gotoLine,
  moveLineUp,
  moveLineDown,
  copyLineUp,
  copyLineDown,
};
