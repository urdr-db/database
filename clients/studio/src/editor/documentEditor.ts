// The editor's set-up for an XML document tab: XML highlighting, closing
// tags as they are typed, and the document's problems marked in the text.
// Stylesheet tabs use it too.
// It shares the workbench's one CodeMirror view; a document tab's
// EditorState carries these extensions instead of the query ones.
import { Compartment, EditorState, StateEffect, type Extension, type Text } from "@codemirror/state";
import { hoverCone } from "./hoverCone";
import { fixesAt, type Fix } from "./fixes";
import { EditorView, drawSelection, highlightActiveLine, highlightActiveLineGutter, keymap, lineNumbers, tooltips } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { bracketMatching, foldGutter, foldKeymap, indentOnInput, syntaxHighlighting } from "@codemirror/language";
import { forceLinting, linter, type Diagnostic } from "@codemirror/lint";
import { problemPopups } from "./problemCard";
import { xmlWithXPath } from "./xpathColours";
import { pathAt } from "./elements";
import { SCAN_LIMIT } from "./xmlComplete";
import { highlighter } from "./highlight";
import { editorTheme } from "./QueryEditor";
import type { Problem } from "./xmlcheck";
import { mergeProblems } from "./xmlrefs";
import { quickCheck, warmQuickCheck } from "./quickCheck";
import { completion } from "./complete";
import { commonActions, editingKeys } from "./keys";
import { presetKeys } from "./keymaps";
import type { Found } from "../lib/found";
import { deleteElementTags, elementActions, findPointers, goToId, goToMatchingTag, joinElements, selectElement, renameElement, splitElement, surroundWithLastTag, surroundWithTags } from "./elementActions";
import { documentCompletions } from "./xmlComplete";
import { xsltCompletions } from "./xslComplete";
import { attributeHover } from "./xmlHover";
import type { SchemaDocs } from "./schemaDocs";
import type { SchemaOutline } from "@urdr/client";

export interface DocumentHandlers {
  onSave(): void;
  onFormat(): void;
  /** Ctrl/⌘Enter: runs a stylesheet tab. */
  onRun?(): void;
  onChange(tab: number, text: string): void;
  onCursor(line: number, column: number): void;
  /** The path of elements to the caret (`/TEI/text/body/div[2]/p[3]`),
   * shortly after it moves; undefined outside the root element. */
  onCaretPath?(path: string | undefined): void;
  /** The text's problems, each time they are checked again. */
  onProblems(tab: number, problems: Problem[]): void;
  /** Further checks, such as the server's schema validation; called after
   * the well-formedness check passes. */
  validate?(tab: number, text: string): Promise<{ problems: Problem[]; languages: readonly string[] }>;
  /** Whether the tab's ids and references are checked (`xmlrefs.ts`):
   * on for documents, off for stylesheets, whose literal elements and
   * attribute value templates are not the document's own references. */
  checkReferences?(tab: number): boolean;
  /** The outline of the tab's schema, for suggestions, once the server
   * has described it. */
  outline?(tab: number): SchemaOutline | undefined;
  /** The documentation the tab's schema texts carry, once read. */
  docs?(tab: number): SchemaDocs | undefined;
  /** Shows the tab's problems, when a key asks to check the text now. */
  onShowProblems?(): void;
  /** Shows what was found, such as the pointers to an id, in the bottom
   * panel's Found tab. */
  onFound?(found: Found): void;
  /** Go to Definition and Find References in a stylesheet tab, across its
   * includes and imports; false where the tab is no stylesheet, so that
   * the keys go to ids and their pointers instead. */
  navigate?(tab: number, view: EditorView, what: "definition" | "references"): boolean;
}

/** The path of elements to the caret in `state`, as the status line shows
 * it; undefined outside the root element, or in a text too large to scan
 * on every move. */
export function caretPath(state: EditorState): string | undefined {
  if (state.doc.length > SCAN_LIMIT) return undefined;
  return pathAt(state.doc.toString(), state.selection.main.head);
}

/** How long after the caret stops the path is worked out again. */
const PATH_DELAY = 150;

/** The element actions of a document or stylesheet tab (issue #666),
 * by the name the keymap presets and menus use. */
export function elementCommands(outline: () => SchemaOutline | undefined) {
  return {
    surroundWithTags: surroundWithTags(outline),
    surroundWithLastTag: surroundWithLastTag(outline),
    deleteElementTags,
    splitElement,
    selectElement,
    goToMatchingTag,
    goToDefinition: goToId,
    joinElements,
    renameElement,
  };
}

/** Character offsets of a problem in `state`. */
export function problemRange(state: EditorState, p: Problem): { from: number; to: number } {
  const doc = state.doc;
  const line = doc.line(Math.min(Math.max(p.line, 1), doc.lines));
  const from = Math.min(line.from + Math.max(p.column, 1) - 1, line.to);
  if (p.length) return { from, to: Math.min(from + p.length, doc.length) };
  // To the end of the word or tag the problem is at.
  const rest = doc.sliceString(from, line.to);
  const word = /^[^\s<>]+/.exec(rest)?.[0].length ?? 1;
  return { from, to: Math.min(from + Math.max(word, 1), doc.length) };
}

/** The text each fix was worked out for. */
const fixedText = new WeakMap<Fix, Text>();

/** Applies a quick fix, if the text is still the one it was made for;
 * false when it changed since, and the problems are checked again. The
 * view shows the fixed text, not the cursor: a fix picked in the hover
 * card is where the pointer is, and the cursor may be far from it. */
export function applyFix(view: EditorView, fix: Fix): boolean {
  if (fixedText.get(fix) !== view.state.doc) {
    recheck(view);
    return false;
  }
  const at = fix.changes.length ? Math.min(...fix.changes.map((c) => c.from)) : view.state.selection.main.head;
  view.dispatch({ changes: fix.changes, userEvent: "input.fix", effects: EditorView.scrollIntoView(at, { y: "nearest" }) });
  view.focus();
  return true;
}

/** Moves the cursor to a problem. */
export function goToProblem(view: EditorView, p: Problem) {
  const { from } = problemRange(view.state, p);
  view.dispatch({ selection: { anchor: from }, scrollIntoView: true });
  view.focus();
}

/** Whether the document can be changed: off when the user may not write
 * it. Permissions arrive after the tab opens, so this is set on the view. */
const editable = new Compartment();

/** Checks the document again now, as after an edit: for when what the
 * check may do changed, such as plain http schemas being allowed. */
export function recheck(view: EditorView) {
  // The linter runs again only when it has something pending, which an
  // unchanged text does not give it: this effect does.
  view.dispatch({ effects: checkAgain.of(null) });
  forceLinting(view);
}

const checkAgain = StateEffect.define<null>();

/** The editable switch alone, for another editor that `setReadOnly` sets,
 * such as a stored query file's. */
export function editableSwitch(): Extension {
  return editable.of(EditorState.readOnly.of(false));
}

export function setReadOnly(view: EditorView, readOnly: boolean) {
  if (view.state.readOnly !== readOnly) view.dispatch({ effects: editable.reconfigure(EditorState.readOnly.of(readOnly)) });
}

/** Documents larger than this are not opened in the editor; Browse
 * offers Download for them instead. */
export const EDIT_LIMIT = 16 * 1024 * 1024;

/** How long after the last key the text is checked again. */
export const CHECK_DELAY = 400;

/** The extensions of the document tab `tab`; its handlers come through a
 * ref, so that the state stays valid while the workbench re-renders. */
export function documentExtensions(handlers: { current: DocumentHandlers }, tab: number): Extension[] {
  let pathTimer: ReturnType<typeof setTimeout> | undefined;
  warmQuickCheck();
  return [
    lineNumbers(),
    foldGutter({ openText: "▾", closedText: "▸" }),
    highlightActiveLineGutter(),
    highlightActiveLine(),
    history(),
    drawSelection(),
    indentOnInput(),
    bracketMatching(),
    // Problem dots, and every problem popup drawn as one card (problemCard.ts).
    problemPopups(),
    // XML, with the XPath in XSLT and Schematron attributes coloured.
    xmlWithXPath(),
    // Overrides the XML support's own source, which knows no names. In a
    // stylesheet, the XPath in its attributes has its own (xslComplete.ts).
    completion([xsltCompletions(), documentCompletions(() => handlers.current.outline?.(tab))]),
    // Pointing at an attribute shows the values it may take.
    attributeHover(
      () => handlers.current.outline?.(tab),
      () => handlers.current.docs?.(tab),
    ),
    syntaxHighlighting(highlighter),
    editorTheme,
    tooltips({ parent: document.body }),
    // A hover card stays open while the pointer heads for it.
    hoverCone(),
    editable.of(EditorState.readOnly.of(false)),
    EditorView.contentAttributes.of({ "aria-label": "Document" }),
    ...editingKeys(),
    ...elementActions(),
    presetKeys({
      ...commonActions,
      ...elementCommands(() => handlers.current.outline?.(tab)),
      goToDefinition: (view) => handlers.current.navigate?.(tab, view, "definition") || goToId(view),
      format: () => (handlers.current.onFormat(), true),
      run: () => (handlers.current.onRun ? (handlers.current.onRun(), true) : false),
      check: (view) => (recheck(view), handlers.current.onShowProblems?.(), true),
      findReferences: (view) => handlers.current.navigate?.(tab, view, "references") || findPointers((found) => handlers.current.onFound?.(found))(view),
    }),
    keymap.of([
      { key: "Mod-s", preventDefault: true, run: () => (handlers.current.onSave(), true) },
      { key: "Shift-Alt-f", run: () => (handlers.current.onFormat(), true) },
      { key: "Mod-Enter", run: () => (handlers.current.onRun ? (handlers.current.onRun(), true) : false) },
      ...foldKeymap,
      ...defaultKeymap,
      ...historyKeymap,
      indentWithTab,
    ]),
    linter(
      async (view): Promise<Diagnostic[]> => {
        const doc = view.state.doc;
        const text = doc.toString();
        // Off the page's thread, so that a large text does not freeze it.
        const quick = await quickCheck(text, !!handlers.current.checkReferences?.(tab));
        // A newer edit has its own check coming.
        if (view.state.doc !== doc) return [];
        let problems = quick.wellFormed;
        if (!problems.length) {
          const references = quick.references;
          let schema: Problem[] = [];
          // The schema languages the server checked in, which may cover
          // some of the reference checks.
          let languages: readonly string[] = [];
          if (handlers.current.validate) {
            try {
              ({ problems: schema, languages } = await handlers.current.validate(tab, text));
            } catch {
              // The check is advisory; a failed request leaves no marks.
              schema = [];
            }
            // A newer edit has its own check coming.
            if (view.state.doc !== doc) return [];
          }
          problems = mergeProblems(schema, references, languages);
          // Quick fixes, from the schema's outline at each schema problem.
          const outline = handlers.current.outline?.(tab);
          if (outline?.found) {
            problems = problems.map((p) => {
              if (p.source !== "schema") return p;
              const fixes = fixesAt(text, problemRange(view.state, p).from, outline, p.message);
              for (const f of fixes) fixedText.set(f, view.state.doc);
              return fixes.length ? { ...p, fixes } : p;
            });
          }
        }
        handlers.current.onProblems(tab, problems);
        return problems.map((p) => ({
          ...problemRange(view.state, p),
          severity: p.severity,
          message: p.message,
          source: p.source,
          actions: p.fixes?.map((f) => ({ name: f.title, apply: (v: EditorView) => void applyFix(v, f) })),
        }));
      },
      { delay: CHECK_DELAY, needsRefresh: (u) => u.transactions.some((tr) => tr.effects.some((e) => e.is(checkAgain))) },
    ),
    EditorView.updateListener.of((u) => {
      if (u.docChanged) handlers.current.onChange(tab, u.state.doc.toString());
      if (u.docChanged || u.selectionSet) {
        const head = u.state.selection.main.head;
        const line = u.state.doc.lineAt(head);
        handlers.current.onCursor(line.number, head - line.from + 1);
        clearTimeout(pathTimer);
        const state = u.state;
        pathTimer = setTimeout(() => {
          // Still this tab's text: the view may show another tab by now.
          // Other changes since (a lint mark, a hint) leave the path.
          if (u.view.state.doc === state.doc) handlers.current.onCaretPath?.(caretPath(u.view.state));
        }, PATH_DELAY);
      }
    }),
  ];
}
