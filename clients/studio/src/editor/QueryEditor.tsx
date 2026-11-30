// The CodeMirror editor of the workbench. One view; each tab keeps its own
// EditorState, swapped in when the tab is opened.
import { useEffect, useRef } from "react";
import { EditorState, type Extension } from "@codemirror/state";
import {
  EditorView,
  drawSelection,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
  tooltips,
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { bracketMatching, indentOnInput, syntaxHighlighting } from "@codemirror/language";
import { lintGutter, setDiagnostics, type Diagnostic } from "@codemirror/lint";
import type { SourceSpan } from "@urdr/client";
import { hoverCone } from "./hoverCone";
import { highlighter, xqueryLanguage } from "./highlight";
import { completion } from "./complete";
import { commonActions, editingKeys } from "./keys";
import { presetKeys } from "./keymaps";
import { xqueryCompletions, type Lister } from "./xqueryComplete";
import { liveCheck, spanRange, type QueryChecker } from "./queryCheck";

export { spanRange };

export const editorTheme = EditorView.theme({
  // The theme's classes also go on the box CodeMirror adds to <body> for
  // tooltips, so the editor's own size and surface are set on `.cm-editor`
  // only: a full-height box after the app made the whole page scroll.
  "&": { fontSize: "13px", color: "var(--text)" },
  "&.cm-editor": { height: "100%", backgroundColor: "var(--surface)" },
  ".cm-scroller": { fontFamily: "var(--font-code)", lineHeight: "21px" },
  ".cm-content": { padding: "6px 0", caretColor: "var(--text)" },
  ".cm-gutters": { backgroundColor: "var(--surface)", border: "0", color: "var(--faint)" },
  ".cm-lineNumbers .cm-gutterElement": { minWidth: "36px", padding: "0 12px 0 8px" },
  ".cm-activeLine": { backgroundColor: "var(--active-line)" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--accent-2)" },
  "&.cm-focused": { outline: "none" },
  "&.cm-focused .cm-cursor": { borderLeftColor: "var(--text)" }, // square: the caret is a line, not a box
  ".cm-selectionBackground, &.cm-focused .cm-selectionBackground, ::selection": {
    backgroundColor: "var(--text-selection) !important",
  },
  // The selection is drawn under the text, so a selected word stays as
  // crisp as the rest; the active line's fill is see-through, so that the
  // selection under it still shows.
  // The tag (or bracket) matching the one at the cursor, and the other
  // places of the selected word, are tinted in their own syntax colour
  // (docs/studio/design.md, "Syntax colours"), by a fill and never an
  // outline: a coloured line never sits on a rounded corner. CodeMirror
  // wraps the token's span, so the tint goes on that span, whose colour is
  // the token's; plain text is tinted in the text colour.
  ".cm-matchingBracket, .cm-selectionMatch": { backgroundColor: "transparent", borderRadius: "3px" },
  ".cm-selectionMatch, .cm-selectionMatch > [class^='t-']": {
    backgroundColor: "color-mix(in srgb, currentColor var(--match-tint), transparent)",
    borderRadius: "3px",
  },
  ".cm-matchingBracket, .cm-matchingBracket > [class^='t-']": {
    backgroundColor: "color-mix(in srgb, currentColor var(--match-strong), transparent)",
    borderRadius: "3px",
  },
  ".cm-matchingBracket:has(> [class^='t-']), .cm-selectionMatch:has(> [class^='t-'])": { backgroundColor: "transparent" },
  // A problem in a tooltip is marked by a tinted fill, not CodeMirror's
  // coloured bar along its edge.
  ".cm-diagnostic, .cm-diagnostic-error, .cm-diagnostic-warning, .cm-diagnostic-info, .cm-diagnostic-hint": { borderLeft: "none" },
  // The kind of problem under its message (well-formedness, references,
  // schema, or a query's error code): CodeMirror draws it at 70 %, under
  // 9 px here, which was too small to read.
  ".cm-diagnosticSource": { marginTop: "2px", fontSize: "var(--xs)", opacity: "1", color: "var(--muted)" },
  ".cm-lintRange-error": {
    backgroundImage: "none",
    textDecoration: "underline wavy var(--danger)",
    textUnderlineOffset: "3px",
  },
  // Tooltips float, so they are glass (docs/studio/design.md); the
  // document editor draws them on the page's body so that the blur works.
  ".cm-tooltip": {
    border: "1px solid var(--border)",
    borderRadius: "8px",
    backgroundColor: "var(--glass)",
    backdropFilter: "blur(24px) saturate(150%)",
    boxShadow: "var(--float)",
    color: "var(--text)",
  },
  ".cm-lintRange-warning": {
    backgroundImage: "none",
    textDecoration: "underline wavy var(--accent-2)",
    textUnderlineOffset: "3px",
  },
  // A problem's line gets a plain dot, centred in a gutter wide enough to
  // hold it whole; the default marker is a 1em circle with a coloured
  // ring, which the narrow gutter cut in half (design.md, "Lint dots").
  ".cm-gutter-lint": { width: "14px" },
  ".cm-gutter-lint .cm-gutterElement": {
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    padding: "0",
  },
  ".cm-lint-marker": {
    width: "7px",
    height: "7px",
    borderRadius: "50%",
    content: "none",
    backgroundColor: "var(--muted)",
  },
  ".cm-lint-marker-error": { content: "none", backgroundColor: "var(--danger)" },
  ".cm-lint-marker-warning": { content: "none", backgroundColor: "var(--accent-2)" },
  ".cm-lint-marker-info": { content: "none" },
});

export interface EditorHandlers {
  onRun(): void;
  onExplain(): void;
  onChange(text: string): void;
  onCursor(line: number, column: number): void;
  /** Names on the server, for completion inside `collection("…")`. */
  lister?: Lister;
  /** Who checks the query as the user types; none without a server. */
  checker?(): QueryChecker | undefined;
  /** The language of the tab being edited. */
  language?(): "xquery" | "xpath";
  /** Go to Definition and Find References in an XQuery tab, across the
   * modules it imports. */
  navigate?(view: EditorView, what: "definition" | "references"): boolean;
}

/** The editor's extensions; handlers come through a ref so states stay valid. */
export function editorExtensions(handlers: { current: EditorHandlers }): Extension[] {
  return [
    lineNumbers(),
    highlightActiveLineGutter(),
    highlightActiveLine(),
    history(),
    drawSelection(),
    indentOnInput(),
    bracketMatching(),
    lintGutter(),
    xqueryLanguage,
    completion([xqueryCompletions(() => handlers.current.lister)]),
    liveCheck({
      get current() {
        return {
          checker: () => handlers.current.checker?.(),
          language: () => handlers.current.language?.() ?? "xquery",
        };
      },
    }),
    syntaxHighlighting(highlighter),
    editorTheme,
    tooltips({ parent: document.body }),
    // A hover card stays open while the pointer heads for it.
    hoverCone(),
    EditorView.contentAttributes.of({ "aria-label": "Query" }),
    ...editingKeys(),
    presetKeys({
      ...commonActions,
      run: () => (handlers.current.onRun(), true),
      goToDefinition: (view) => handlers.current.navigate?.(view, "definition") ?? false,
      findReferences: (view) => handlers.current.navigate?.(view, "references") ?? false,
    }),
    keymap.of([
      { key: "Mod-Enter", run: () => (handlers.current.onRun(), true) },
      { key: "Shift-Mod-Enter", run: () => (handlers.current.onExplain(), true) },
      ...defaultKeymap,
      ...historyKeymap,
      indentWithTab,
    ]),
    EditorView.updateListener.of((u) => {
      if (u.docChanged) {
        // The marks move with the text until the next check replaces them.
        handlers.current.onChange(u.state.doc.toString());
      }
      if (u.docChanged || u.selectionSet) {
        const head = u.state.selection.main.head;
        const line = u.state.doc.lineAt(head);
        handlers.current.onCursor(line.number, head - line.from + 1);
      }
    }),
  ];
}

export function newState(text: string, extensions: Extension[]): EditorState {
  return EditorState.create({ doc: text, extensions });
}

/** Marks the error in the editor and moves the cursor to it. */
export function showError(view: EditorView, span: SourceSpan, message: string) {
  const { from, to } = spanRange(view.state, span);
  const d: Diagnostic = { from, to, severity: "error", message };
  view.dispatch(setDiagnostics(view.state, [d]));
  view.dispatch({ selection: { anchor: from }, scrollIntoView: true });
  view.focus();
}

export function QueryEditor({ state, onView }: { state: EditorState; onView: (v: EditorView | null) => void }) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  useEffect(() => {
    const v = new EditorView({ state, parent: host.current! });
    view.current = v;
    onView(v);
    return () => {
      onView(null);
      v.destroy();
    };
    // The view is made once; tab switches swap its state below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (view.current && view.current.state !== state) view.current.setState(state);
  }, [state]);
  return <div className="code" ref={host} />;
}
